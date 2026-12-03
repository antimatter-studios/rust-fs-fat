//! Running the independent tools from a test.
//!
//! The tools (dosfstools, mtools, the kernel's vfat driver) live in the Linux
//! test VM, on a developer machine and in CI alike. A test writes its images
//! into [`work_dir`] and asks [`exec`] to run something where the tools are. A
//! test that cannot reach them FAILS and names the task that provides them; it
//! does not skip.
#![allow(dead_code)]

pub mod scenario;
pub mod sha256;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Inside the VM (`FLTH_GUEST=1`): run directly.
    Guest,
    /// On the host, with the tools in the VM (`chore test:oracle`).
    Vm,
}

pub fn mode() -> Mode {
    if std::env::var("FLTH_GUEST").as_deref() == Ok("1") {
        Mode::Guest
    } else {
        Mode::Vm
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn share_dir() -> PathBuf {
    match mode() {
        Mode::Guest => PathBuf::from("/share"),
        Mode::Vm => root().join(".vm-share"),
    }
}

/// A fresh directory for a suite's images and oracle records.
pub fn work_dir(name: &str) -> PathBuf {
    crate::files::create_run_dir(&share_dir().join(name))
}

/// The path of a file under this run's work directory as the tools see it.
pub fn tool_path(work: &Path, file: &Path) -> String {
    assert!(file.starts_with(work), "the file is outside the oracle run");
    let relative = file
        .strip_prefix(share_dir())
        .expect("the oracle run is under the VM share");
    let components: Vec<_> = relative.iter().map(|name| name.to_str().unwrap()).collect();
    format!("/share/{}", components.join("/"))
}

static SERIAL: Mutex<()> = Mutex::new(());

/// Runs a shell command where the tools are and returns its output. The
/// command's working directory is the repository root.
pub fn exec(command: &str) -> Output {
    let _turn = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let result = match mode() {
        Mode::Guest => Command::new("bash")
            .args(["-c", command])
            .current_dir("/repo")
            .output(),
        Mode::Vm => {
            let vm = std::env::var("FLTH_VM")
                .map(PathBuf::from)
                .unwrap_or_else(|_| root().join("../fs-linux-test-harness/scripts/vm.sh"));
            Command::new(vm)
                .current_dir(root())
                .args(["exec", &format!("cd /repo && {command}")])
                .output()
        }
    };
    match result {
        Ok(output) => output,
        Err(error) => panic!("{}", unavailable(&format!("{error}"))),
    }
}

/// [`exec`], requiring success.
pub fn exec_ok(command: &str) -> String {
    let output = exec(command);
    if !output.status.success() {
        panic!(
            "`{command}` failed ({}):\n{}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
            unavailable("the command failed")
        );
    }
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn unavailable(why: &str) -> String {
    format!(
        "the independent oracles cannot run ({why}). They need dosfstools, mtools and the \
         kernel's vfat driver, which `chore test:oracle` provides in the Linux test VM \
         (task vm:up, then the tests through `vm.sh session`)."
    )
}

/// What `validation/check-image.sh` recorded about one image.
#[derive(Debug)]
pub struct Check {
    pub fsck_exit: i32,
    pub fsck_output: String,
    pub mounted: bool,
    pub mount_error: String,
    /// Cluster size, total clusters and free clusters the kernel reports.
    pub statfs: Option<(u64, u64, u64)>,
    pub fs_type: String,
    pub entries: Option<u64>,
    pub label: String,
}

/// Runs the independent checks over `images` (files under `work`) in one call
/// and returns each image's record, in order, with the tool versions.
pub fn check_images(work: &Path, images: &[PathBuf]) -> (Vec<Check>, String) {
    let paths: Vec<String> = images.iter().map(|p| tool_path(work, p)).collect();
    exec_ok(&format!(
        "bash validation/check-image.sh {}",
        paths
            .iter()
            .map(|p| format!("'{p}'"))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    let tools = std::fs::read_to_string(images[0].parent().unwrap().join("tools.txt"))
        .expect("tools.txt is written beside the images");
    let checks = images
        .iter()
        .map(|image| {
            let record = std::fs::read(format!("{}.check", image.display()))
                .unwrap_or_else(|e| panic!("no check record for {}: {e}", image.display()));
            // The retained head or tail can end inside a UTF-8 character.
            parse_check(&String::from_utf8_lossy(&record))
        })
        .collect();
    (checks, tools)
}

fn parse_check(record: &str) -> Check {
    let mut check = Check {
        fsck_exit: -1,
        fsck_output: String::new(),
        mounted: false,
        mount_error: String::new(),
        statfs: None,
        fs_type: String::new(),
        entries: None,
        label: String::new(),
    };
    for line in record.lines() {
        let (key, value) = line.split_once('\t').unwrap_or((line, ""));
        match key {
            "fsck_exit" => check.fsck_exit = value.parse().unwrap(),
            "fsck_output" => {
                check.fsck_output.push_str(value);
                check.fsck_output.push('\n');
            }
            "mount" => check.mounted = value == "ok",
            "mount_error" => check.mount_error.push_str(value),
            "statfs" => {
                let f: Vec<&str> = value.split(' ').collect();
                check.statfs = Some((
                    f[0].parse().unwrap(),
                    f[1].parse().unwrap(),
                    f[2].parse().unwrap(),
                ));
                check.fs_type = f[3].to_string();
            }
            "entries" => check.entries = value.parse().ok(),
            "label" => check.label = value.to_string(),
            _ => {}
        }
    }
    check
}

/// One entry as the kernel's vfat driver shows it.
#[derive(Clone, Debug)]
pub struct KernelEntry {
    pub dir: bool,
    pub size: u64,
    pub mtime: f64,
    pub ctime: f64,
    pub atime: i64,
    pub sha: String,
}

/// One entry as mtools copied it out.
#[derive(Clone, Debug)]
pub struct ToolsEntry {
    pub dir: bool,
    pub size: u64,
    pub mtime: i64,
    pub sha: String,
}

/// What `validation/inspect-image.sh` recorded about one image.
#[derive(Debug, Default)]
pub struct Inspect {
    pub fsck_exit: i32,
    pub fsck_output: String,
    pub kernel_mounted: bool,
    pub mount_error: String,
    pub kernel: BTreeMap<String, KernelEntry>,
    pub mtools_exit: i32,
    pub mtools_error: String,
    pub mtools: BTreeMap<String, ToolsEntry>,
    pub mdir_exit: i32,
}

/// Runs the three independent tools over `images` (under `work`) in one call.
/// Returns each image's record and the tool versions.
pub fn inspect_images(work: &Path, images: &[PathBuf]) -> (Vec<Inspect>, String) {
    let paths: Vec<String> = images.iter().map(|p| tool_path(work, p)).collect();
    exec_ok(&format!(
        "bash validation/inspect-image.sh {}",
        paths
            .iter()
            .map(|p| format!("'{p}'"))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    let tools = std::fs::read_to_string(images[0].parent().unwrap().join("tools.txt"))
        .expect("tools.txt is written beside the images");
    let records = images
        .iter()
        .map(|image| {
            let bytes = std::fs::read(format!("{}.inspect", image.display()))
                .unwrap_or_else(|e| panic!("no inspect record for {}: {e}", image.display()));
            parse_inspect(&String::from_utf8_lossy(&bytes))
        })
        .collect();
    (records, tools)
}

fn parse_inspect(record: &str) -> Inspect {
    let mut inspect = Inspect::default();
    for line in record.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "fsck_exit" => inspect.fsck_exit = fields[1].parse().unwrap(),
            "fsck_output" => {
                inspect
                    .fsck_output
                    .push_str(fields.get(1).copied().unwrap_or(""));
                inspect.fsck_output.push('\n');
            }
            "kernel_mount" => inspect.kernel_mounted = fields[1] == "ok",
            "mount_error" => inspect
                .mount_error
                .push_str(fields.get(1).copied().unwrap_or("")),
            "kernel" => {
                inspect.kernel.insert(
                    fields[7].to_string(),
                    KernelEntry {
                        dir: fields[1] == "d",
                        size: fields[2].parse().unwrap(),
                        mtime: fields[3].parse().unwrap(),
                        ctime: fields[4].parse().unwrap(),
                        atime: fields[5].parse().unwrap(),
                        sha: fields[6].to_string(),
                    },
                );
            }
            "mtools_exit" => inspect.mtools_exit = fields[1].parse().unwrap(),
            "mtools_error" => inspect
                .mtools_error
                .push_str(fields.get(1).copied().unwrap_or("")),
            "mtools" => {
                inspect.mtools.insert(
                    fields[5].to_string(),
                    ToolsEntry {
                        dir: fields[1] == "d",
                        size: fields[2].parse().unwrap(),
                        mtime: fields[3].parse().unwrap(),
                        sha: fields[4].to_string(),
                    },
                );
            }
            "mdir_exit" => inspect.mdir_exit = fields[1].parse().unwrap(),
            _ => {}
        }
    }
    inspect
}
