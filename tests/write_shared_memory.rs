//! A damaged table that shares half its clusters does not fill the memory.

// support/mod.rs reaches its file helpers as `crate::files`, as in tests/main.rs.
#[path = "common/files.rs"]
mod files;
mod support;

use fs_fat32::mkfs::{format, FormatOptions};
use fs_fat32::write::WriteVolume;
use fs_fat32::{FatKind, Volume};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use support::Disk;

/// The bytes that are allocated, and the most there were.
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counted;

// SAFETY: the system allocator does the work; this only counts.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        PEAK.fetch_max(now, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static COUNTED: Counted = Counted;

/// The most memory `work` held at once.
fn peak<Value>(work: impl FnOnce() -> Value) -> usize {
    let before = NOW.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    drop(work());
    PEAK.load(Ordering::Relaxed) - before
}

#[test]
fn many_shared_clusters_take_little_memory() {
    // A table of 4 MiB: every entry leads to a cluster, two to each.
    const ENTRIES: u32 = 1 << 20;
    const HALF: u32 = ENTRIES / 2;
    let disk = Disk::zeroed(u64::from(ENTRIES) * 512 + (16 << 20));
    let options = FormatOptions {
        kind: Some(FatKind::Fat32),
        sectors_per_cluster: Some(1),
        ..FormatOptions::default()
    };
    format(&disk, &options).unwrap();
    let boot = disk.read(0, 48);
    let reserved = u64::from(u16::from_le_bytes([boot[14], boot[15]])) * 512;
    let sectors = u32::from_le_bytes(boot[36..40].try_into().unwrap());
    for from in (4..ENTRIES).step_by(4096) {
        let end = ENTRIES.min(from + 4096);
        let piece: Vec<u8> = (from..end)
            .flat_map(|cluster| (4 + cluster % (HALF - 4)).to_le_bytes())
            .collect();
        for copy in 0..2 {
            let table = reserved + copy * u64::from(sectors) * 512;
            disk.patch(table + u64::from(from) * 4, &piece);
        }
    }
    let mount = peak(|| WriteVolume::mount(disk.clone()).unwrap());
    let health = peak(|| {
        let volume = Volume::open(disk.clone()).unwrap();
        fs_core::layers::VolumeAPI::health(&volume).unwrap()
    });
    for (what, bytes) in [("mount", mount), ("health", health)] {
        assert!(bytes < 6 << 20, "{what} held {bytes} bytes at once");
    }
}
