//! Image files copied, compared and changed in place a mebibyte at a time, so
//! no test holds a whole image in memory to prove it unchanged.
#![allow(dead_code)]

use fs_core::test_support::{FileVolume, CHUNK};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// A copy of the file at `path` on disk, removed when dropped.
pub fn copy_of(path: &Path) -> FileVolume {
    let len = std::fs::metadata(path)
        .unwrap_or_else(|e| panic!("stat {}: {e}", path.display()))
        .len();
    let copy = FileVolume::new("fat-copy", len);
    let mut from = File::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let mut to = OpenOptions::new()
        .write(true)
        .open(copy.path())
        .expect("open the copy");
    std::io::copy(&mut from, &mut to).unwrap_or_else(|e| panic!("copy {}: {e}", path.display()));
    copy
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
