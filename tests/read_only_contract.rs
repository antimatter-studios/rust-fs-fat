//! A source opened for reading is never changed.
//!
//! Recovery reads disks that must not change. Every read path of the crate
//! runs here over a device that records any attempt to write, flush or
//! resize it, with the device able to fail partway as a cancelled or failing
//! read would, and over the damage that sends the readers down their error
//! paths. The device can write; the point is that the read-only constructors
//! never ask it to.
// This file still uses the superseded `file`, `primitives` and `volume` traits,
// which stay one release as deprecated wrappers; it moves to `fs_core::layers` then.
#![allow(deprecated)]

use crate::support;

use fs_core::FileDevice;
use fs_fat32::directory::{parse_directory, scan_directory};
use fs_fat32::file::FileAPI;
use fs_fat32::volume::{open_device, open_path, open_raw_device, RawVolume, Volume, VolumeAPI};
use fs_fat32::FatKind;
use support::{image, pattern, Disk, Layout};

const KINDS: [FatKind; 3] = [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32];

/// An image with a two-cluster file, a one-cluster file whose chain is cut
/// short of its size, and a deleted entry.
fn populated(kind: FatKind) -> (Disk, Layout) {
    let (disk, layout) = image(kind);
    layout.add_root_file(&disk, 0, b"TWO     BIN", 4, &pattern(700, 1));
    layout.add_root_file(&disk, 1, b"SHORT   BIN", 8, &pattern(100, 2));
    // Claims three clusters but the chain stops after one.
    let root = match kind {
        FatKind::Fat32 => layout.cluster_offset(2),
        _ => layout.root_offset(),
    } as u64;
    let mut cut = [0u8; 32];
    cut[..11].copy_from_slice(b"CUT     BIN");
    cut[11] = 0x20;
    cut[26..28].copy_from_slice(&12u16.to_le_bytes());
    cut[28..32].copy_from_slice(&1500u32.to_le_bytes());
    disk.patch(root + 64, &cut);
    layout.set_entry(&disk, 12, 0xFFF);
    disk.patch(root + 96, b"\xE5ELETED BIN\x20");
    (disk, layout)
}

/// Every read the crate offers, ignoring the errors (they are part of the
/// point), until the device stops answering.
fn read_everything<Device: fs_core::BlockRead>(volume: &Volume<Device>) {
    let boot = volume.boot().clone();
    let mut sector = vec![0u8; 512];
    let _ = volume.read_volume_bytes(0, &mut sector);
    let _ = volume.read_volume_bytes(volume.size_bytes(), &mut sector);
    let _ = volume.read_volume_bytes(u64::MAX, &mut sector);
    let mut cluster = vec![0u8; boot.cluster_size() as usize];
    for number in [0, 1, 2, 3, boot.cluster_count + 1, boot.cluster_count + 2] {
        let _ = volume.read_cluster(number, &mut cluster);
    }
    let mut wrong = vec![0u8; 7];
    let _ = volume.read_cluster(2, &mut wrong);
    for number in 0..40 {
        let _ = volume.fat_entry_raw(number);
        let _ = volume.fat_value(number);
        let _ = volume.chain_candidates(number, 16);
    }
    let _ = volume.fat_entry_raw(boot.cluster_count + 5);
    if let Ok(entries) = volume.root_directory() {
        for entry in &entries {
            if let Ok(file) = volume.open_file(entry) {
                let mut data = vec![0u8; entry.size as usize + 10];
                let _ = file.read_at(0, &mut data);
                let _ = file.read_at(u64::MAX, &mut data);
                let _ = file.read_at(3, &mut data[..5]);
            }
        }
    }
    let mut raw = vec![0u8; 4096];
    let _ = volume.read_volume_bytes(0, &mut raw);
    for kind in KINDS {
        let _ = parse_directory(&raw, kind);
        let _ = scan_directory(&raw, kind);
    }
    let _ = parse_directory(&raw[..33], FatKind::Fat16);
}

fn assert_untouched(disk: &Disk, original: &Disk, what: &str) {
    assert_eq!(disk.writes(), 0, "{what}: write_at was called");
    assert_eq!(disk.flushes(), 0, "{what}: flush was called");
    assert_eq!(disk.set_lens(), 0, "{what}: set_len was called");
    disk.assert_same(original, &format!("{what}: the bytes changed"));
}

#[test]
fn reading_with_every_read_only_constructor_never_touches_the_device() {
    for kind in KINDS {
        let (bytes, _) = populated(kind);
        let disk = bytes.snapshot();

        let volume = open_device(disk.clone(), 0).unwrap();
        read_everything(&volume);
        assert_untouched(&disk, &bytes, "open_device");

        let volume = Volume::open(disk.clone()).unwrap();
        read_everything(&volume);
        assert_untouched(&disk, &bytes, "Volume::open");

        let raw = open_raw_device(disk.clone(), 0).unwrap();
        let mut buffer = vec![0u8; 512];
        raw.read_volume_bytes(0, &mut buffer).unwrap();
        assert!(raw
            .read_volume_bytes(raw.size_bytes(), &mut buffer)
            .is_err());
        assert_untouched(&disk, &bytes, "open_raw_device");

        let raw = RawVolume::open(disk.clone());
        raw.read_volume_bytes(510, &mut buffer[..2]).unwrap();
        assert_untouched(&disk, &bytes, "RawVolume::open");
    }
}

#[test]
fn a_partition_offset_reads_without_writing() {
    let (volume, _) = populated(FatKind::Fat16);
    let bytes = Disk::filled(4096 + volume.len(), 0xAA);
    bytes.place(4096, &volume, 0, volume.len());
    let disk = bytes.snapshot();
    let opened = open_device(disk.clone(), 4096).unwrap();
    read_everything(&opened);
    assert!(open_device(disk.clone(), 100).is_err());
    assert!(open_raw_device(disk.clone(), bytes.len()).is_err());
    assert_untouched(&disk, &bytes, "offset");
}

#[test]
fn damage_sends_the_readers_down_their_error_paths_without_writing() {
    for kind in KINDS {
        let (clean, layout) = populated(kind);
        let damages: [(&str, support::Damage); 8] = [
            ("no boot signature", Box::new(|d| d.patch(510, &[0]))),
            ("zeroed boot sector", Box::new(|d| d.patch(0, &[0; 512]))),
            ("zero bytes per sector", Box::new(|d| d.patch(11, &[0; 2]))),
            ("zero sectors per cluster", Box::new(|d| d.patch(13, &[0]))),
            ("zero FAT size", Box::new(|d| d.patch(16, &[0]))),
            ("FAT loop", Box::new(move |d| layout.set_entry(d, 4, 4))),
            (
                "FAT points outside",
                Box::new(move |d| layout.set_entry(d, 4, 0xFF0)),
            ),
            (
                "directory garbage",
                Box::new(move |d| {
                    let root = match layout.kind {
                        FatKind::Fat32 => layout.cluster_offset(2),
                        _ => layout.root_offset(),
                    };
                    d.patch(root as u64, &[0xFF; 512]);
                }),
            ),
        ];
        for (what, damage) in damages {
            let bytes = clean.snapshot();
            damage(&bytes);
            let disk = bytes.snapshot();
            if let Ok(volume) = open_device(disk.clone(), 0) {
                read_everything(&volume);
            }
            if let Ok(raw) = open_raw_device(disk.clone(), 0) {
                let mut sector = vec![0u8; 512];
                let _ = raw.read_volume_bytes(0, &mut sector);
            }
            assert_untouched(&disk, &bytes, &format!("{kind:?} {what}"));
        }
    }
}

#[test]
fn a_read_that_stops_answering_leaves_the_source_unchanged() {
    // The device stops answering after N reads, for every N: a cancelled or
    // failing read at each point of opening and reading.
    for kind in KINDS {
        let (bytes, _) = populated(kind);
        for budget in 0..64 {
            let disk = bytes.snapshot();
            disk.fail_reads_after(budget);
            if let Ok(volume) = open_device(disk.clone(), 0) {
                read_everything(&volume);
            }
            assert_untouched(&disk, &bytes, &format!("{kind:?} after {budget} reads"));
        }
    }
}

#[test]
fn a_file_opened_by_path_hashes_the_same_after_reading() {
    for kind in KINDS {
        let (bytes, _) = populated(kind);
        let file = bytes.snapshot();
        let path = file.path();
        let volume = open_path(path, 0).unwrap();
        read_everything(&volume);
        drop(volume);
        let _ = open_path(path, 512);
        let device = FileDevice::open(path).unwrap();
        let raw = open_raw_device(device, 0).unwrap();
        let mut sector = vec![0u8; 512];
        raw.read_volume_bytes(0, &mut sector).unwrap();
        drop(raw);
        file.assert_same(&bytes, &format!("{kind:?}: the image changed"));
    }
}

#[test]
fn a_device_that_can_write_is_not_written_through_a_reader() {
    // Writability of the supplied device does not leak through the reader: the
    // device is a BlockDevice that would accept a write, and `open_device`
    // wraps it so the volume it returns can only read.
    let (bytes, _) = populated(FatKind::Fat32);
    let disk = bytes.snapshot();

    let writable = fs_core::BlockDevice::is_writable(&disk);
    assert!(writable);
    let volume = open_device(disk.clone(), 0).unwrap();
    let device = volume.device();
    // `OwnedSlice` is the reader's device type; its BlockDevice side refuses.
    assert!(!fs_core::BlockDevice::is_writable(device));
    assert!(matches!(
        fs_core::BlockDevice::write_at(device, 0, &[1]),
        Err(fs_core::Error::ReadOnly)
    ));
    assert_untouched(&disk, &bytes, "write through the reader's device");
}
