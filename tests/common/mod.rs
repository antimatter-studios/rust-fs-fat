//! What the oracle-backed tests share: the images `validation/generate.sh`
//! builds with mkfs.fat, the kernel's vfat driver and mtools, and the records
//! the independent tools left beside them. The oracle runner supplies one
//! fixture set. A test binary run on its own builds a private set in the VM.
#![cfg(feature = "oracle")]
#![allow(dead_code)]

pub(crate) use crate::files;

use fs_core::test_support::FileVolume;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

// ---------------------------------------------------------------- fixtures

pub fn fixtures() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Ok(dir) = std::env::var("FAT_VALIDATION_DIR") {
            return PathBuf::from(dir);
        }
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let share = if in_guest() {
            PathBuf::from("/share")
        } else {
            root.join(".vm-share")
        };
        let run = files::create_run_dir(&share.join("fat-validation"));
        let out = run.join("fixtures");
        let status = if in_guest() {
            Command::new("bash")
                .arg(root.join("validation/generate.sh"))
                .arg(&out)
                .status()
        } else {
            let vm = std::env::var("FLTH_VM")
                .map(PathBuf::from)
                .unwrap_or_else(|_| root.join("../fs-linux-test-harness/scripts/vm.sh"));
            let run = run.file_name().unwrap().to_str().unwrap();
            Command::new(&vm)
                .current_dir(&root)
                .args([
                    "exec",
                    &format!(
                        "bash /repo/validation/generate.sh /share/fat-validation/{run}/fixtures"
                    ),
                ])
                .status()
        };
        match status {
            Ok(status) if status.success() => out,
            other => panic!(
                "cannot build the independent-oracle images ({other:?}). They need mkfs.fat, \
                 fsck.fat, mtools and the kernel's vfat driver, which `chore test:oracle` \
                 provides in the Linux test VM (task vm:up, then this test through \
                 `vm.sh session`)."
            ),
        }
    })
}

/// Whether the tests themselves run inside the Linux test VM, as root, where
/// the tools are run directly.
fn in_guest() -> bool {
    std::env::var("FLTH_GUEST").as_deref() == Ok("1")
}

pub fn image(name: &str) -> PathBuf {
    fixtures().join(format!("{name}.img"))
}

pub fn text(name: &str, extension: &str) -> String {
    let path = fixtures().join(format!("{name}.{extension}"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

pub fn fsck_exit(name: &str) -> i32 {
    text(name, "fsck")
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("exit="))
        .and_then(|n| n.parse().ok())
        .expect("fsck record starts with exit=N")
}

/// `<TAB>`-separated lines of a manifest or recipe, grouped by first field.
pub fn records(name: &str, extension: &str) -> BTreeMap<String, Vec<Vec<String>>> {
    let mut map: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for line in text(name, extension).lines() {
        let mut fields = line.split('\t').map(str::to_string);
        let key = fields.next().unwrap();
        map.entry(key).or_default().push(fields.collect());
    }
    map
}

/// A copy of the whole image on disk, to prove a read left it untouched.
pub fn snapshot(name: &str) -> FileVolume {
    files::copy_of(&image(name))
}

pub fn assert_unwritten(name: &str, before: &FileVolume) {
    assert!(
        files::same_file(&image(name), before.path()),
        "{name}: the image changed while it was only read"
    );
}

/// What `command` prints where the oracles are: in the Linux test VM.
pub fn oracle_output(command: &str) -> String {
    let output = if in_guest() {
        Command::new("bash").args(["-c", command]).output()
    } else {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let vm = std::env::var("FLTH_VM")
            .map(PathBuf::from)
            .unwrap_or_else(|_| root.join("../fs-linux-test-harness/scripts/vm.sh"));
        Command::new(vm)
            .current_dir(&root)
            .args(["exec", command])
            .output()
    };
    match output {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).into(),
        other => panic!("cannot run `{command}` where the oracles are ({other:?})"),
    }
}
