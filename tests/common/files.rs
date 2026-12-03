//! Image files copied, compared and changed in place a mebibyte at a time, so
//! no test holds a whole image in memory to prove it unchanged.
#![allow(dead_code)]

use fs_core::test_support::{FileVolume, CHUNK};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Reserves a fresh directory, even when separate invocations share a checkout.
pub fn create_run_dir(parent: &Path) -> PathBuf {
    std::fs::create_dir_all(parent).unwrap();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let pid = std::process::id();
    for suffix in 0u32.. {
        let path = parent.join(format!("run-{pid}-{stamp}-{suffix}"));
        match std::fs::create_dir(&path) {
            Ok(()) => return path,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("create {}: {error}", path.display()),
        }
    }
    unreachable!()
}

/// A copy of the file at `path` on disk, removed when dropped.
pub fn copy_of(path: &Path) -> FileVolume {
    let len = std::fs::metadata(path).unwrap().len();
    let copy = FileVolume::new("fat-copy", len);
    let to = OpenOptions::new().write(true).open(copy.path()).unwrap();
    copy_to_file(path, to);
    copy
}

/// Copies a test image into its own file, sharing extents when possible.
pub fn copy_image(source: &Path, destination: &Path) -> u64 {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        // clonefile creates the destination itself. An existing destination
        // (including one owned by FileVolume) takes the streaming path.
        let from = CString::new(source.as_os_str().as_bytes()).unwrap();
        let to = CString::new(destination.as_os_str().as_bytes()).unwrap();
        // SAFETY: Both NUL-terminated paths live through the call.
        if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            return std::fs::metadata(destination).unwrap().len();
        }
    }

    copy_to_file(source, File::create(destination).unwrap())
}

fn copy_to_file(source: &Path, to: File) -> u64 {
    let from = File::open(source).unwrap();
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: Both file descriptors are live, and FICLONE takes the
        // source descriptor by value.
        if unsafe { libc::ioctl(to.as_raw_fd(), libc::FICLONE, from.as_raw_fd()) } == 0 {
            return from.metadata().unwrap().len();
        }
    }

    write_sparse(from, to).unwrap_or_else(|e| panic!("copy {}: {e}", source.display()))
}

/// Writes a stream into a new or truncated file, leaving zero blocks as holes.
pub fn write_sparse(mut from: impl Read, mut to: File) -> io::Result<u64> {
    let mut buffer = vec![0; CHUNK];
    let mut offset = 0;
    loop {
        let mut count = 0;
        while count < buffer.len() {
            match from.read(&mut buffer[count..]) {
                Ok(0) => break,
                Ok(read) => count += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        for block in buffer[..count].chunks(4096) {
            if block.iter().any(|&byte| byte != 0) {
                to.seek(SeekFrom::Start(offset))?;
                to.write_all(block)?;
            }
            offset += block.len() as u64;
        }
        if count < buffer.len() {
            to.set_len(offset)?;
            return Ok(offset);
        }
    }
}

/// Whether the two files hold exactly the same bytes, read a mebibyte of each
/// at a time.
pub fn same_file(a: &Path, b: &Path) -> bool {
    let open =
        |path: &Path| File::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let (mut left, mut right) = (open(a), open(b));
    let len = left.metadata().unwrap().len();
    if len != right.metadata().unwrap().len() {
        return false;
    }
    let (mut x, mut y) = (vec![0u8; CHUNK], vec![0u8; CHUNK]);
    let mut at = 0u64;
    while at < len {
        let want = CHUNK.min((len - at) as usize);
        left.read_exact(&mut x[..want]).unwrap();
        right.read_exact(&mut y[..want]).unwrap();
        if x[..want] != y[..want] {
            return false;
        }
        at += want as u64;
    }
    true
}

/// The `len` bytes at `offset` of the file at `path`: a structure, never an
/// image.
pub fn read_at(path: &Path, offset: u64, len: usize) -> Vec<u8> {
    let mut file = File::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    file.seek(SeekFrom::Start(offset)).unwrap();
    let mut bytes = vec![0u8; len];
    file.read_exact(&mut bytes)
        .unwrap_or_else(|e| panic!("read {len} bytes at {offset} of {}: {e}", path.display()));
    bytes
}

/// Writes `bytes` at `offset` of the file at `path`, in place.
pub fn patch_at(path: &Path, offset: u64, bytes: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    file.seek(SeekFrom::Start(offset)).unwrap();
    file.write_all(bytes).unwrap_or_else(|e| {
        panic!(
            "write {} bytes at {offset} of {}: {e}",
            bytes.len(),
            path.display()
        )
    });
}
