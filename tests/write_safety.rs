//! The write capability: refused unless asked for, bounded, flagged dirty
//! while it changes things and clean when it closes.
// This file still uses the superseded `file`, `primitives` and `volume` traits,
// which stay one release as deprecated wrappers; it moves to `fs_core::layers` then.
#![allow(deprecated)]

use crate::support;

use fs_core::BlockRead;
use fs_fat32::volume::VolumeAPI;
use fs_fat32::write::{open_raw_writable, open_writable, RawWriteVolume, WriteVolume};
use fs_fat32::{Error, FatKind};
use std::panic::{catch_unwind, AssertUnwindSafe};
use support::{image, Disk, Event, Layout};

const KINDS: [FatKind; 3] = [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32];

fn state_offset(kind: FatKind) -> u64 {
    if kind == FatKind::Fat32 {
        65
    } else {
        37
    }
}

fn dirty_flags(disk: &Disk, layout: &Layout) -> (bool, Vec<bool>) {
    // The boot state byte, and FAT entry 1's clean bit in each FAT copy.
    let boot = disk.byte(state_offset(layout.kind)) & 1 != 0;
    let fats = (0..layout.fats)
        .map(|copy| {
            let at = layout.fat_offset(copy) as u64;
            match layout.kind {
                FatKind::Fat12 => false,
                FatKind::Fat16 => disk.byte(at + 3) & 0x80 == 0,
                FatKind::Fat32 => disk.byte(at + 7) & 0x08 == 0,
            }
        })
        .collect();
    (boot, fats)
}

#[test]
fn a_read_only_device_cannot_be_mounted_for_writing() {
    for kind in KINDS {
        let (bytes, _) = image(kind);
        let disk = bytes.snapshot();
        disk.set_writable(false);
        let error = WriteVolume::mount(disk.clone()).err().expect("refused");
        assert!(
            matches!(error, Error::Device(fs_core::Error::ReadOnly)),
            "{kind:?}: {error}"
        );
        assert_eq!(disk.writes(), 0);
        disk.assert_same(&bytes, &format!("{kind:?}"));
    }
}

#[test]
fn mounting_checks_the_geometry_like_the_reader_does() {
    let (disk, _) = image(FatKind::Fat16);
    disk.set_byte(510, 0);
    assert!(matches!(
        WriteVolume::mount(disk.clone()).err().unwrap(),
        Error::Invalid(_)
    ));
    assert_eq!(disk.writes(), 0);

    let (disk, _) = image(FatKind::Fat16);
    disk.patch(11, &0u16.to_le_bytes());
    assert!(WriteVolume::mount(disk).is_err());

    // A volume longer than its device.
    let (bytes, layout) = image(FatKind::Fat16);
    let short = bytes.copy_range(0, ((layout.total_sectors - 1) * 512) as u64);
    assert!(WriteVolume::mount(short).is_err());
}

#[test]
fn a_volume_marked_dirty_is_refused_and_left_alone() {
    for kind in [FatKind::Fat16, FatKind::Fat32] {
        let (clean, layout) = image(kind);
        let cases: [(&str, support::Damage); 4] = [
            (
                "boot dirty",
                Box::new(move |d| {
                    let at = state_offset(kind);
                    d.set_byte(at, d.byte(at) | 1);
                }),
            ),
            (
                "boot error",
                Box::new(move |d| {
                    let at = state_offset(kind);
                    d.set_byte(at, d.byte(at) | 2);
                }),
            ),
            (
                "entry 1 not clean",
                Box::new(move |d| {
                    let at = layout.fat_offset(0) as u64;
                    if kind == FatKind::Fat16 {
                        d.set_byte(at + 3, d.byte(at + 3) & !0x80);
                    } else {
                        d.set_byte(at + 7, d.byte(at + 7) & !0x08);
                    }
                }),
            ),
            (
                "entry 1 hard error",
                Box::new(move |d| {
                    let at = layout.fat_offset(0) as u64;
                    if kind == FatKind::Fat16 {
                        d.set_byte(at + 3, d.byte(at + 3) & !0x40);
                    } else {
                        d.set_byte(at + 7, d.byte(at + 7) & !0x04);
                    }
                }),
            ),
        ];
        for (what, damage) in cases {
            let bytes = clean.snapshot();
            damage(&bytes);
            let disk = bytes.snapshot();
            let error = WriteVolume::mount(disk.clone()).err().expect(what);
            assert!(matches!(error, Error::Dirty(_)), "{kind:?} {what}: {error}");
            assert_eq!(disk.writes(), 0, "{kind:?} {what}");
            disk.assert_same(&bytes, &format!("{kind:?} {what}"));
        }
    }
}

#[test]
fn fat12_has_no_dirty_flag_to_check() {
    let (disk, _) = image(FatKind::Fat12);
    assert!(WriteVolume::mount(disk).is_ok());
}

#[test]
fn mounting_and_closing_without_a_change_writes_nothing() {
    for kind in KINDS {
        let (bytes, _) = image(kind);
        let disk = bytes.snapshot();
        let volume = WriteVolume::mount(disk.clone()).unwrap();
        assert!(!volume.is_marked_dirty());
        volume.unmount().unwrap();
        assert_eq!(disk.writes(), 0, "{kind:?}");
        disk.assert_same(&bytes, &format!("{kind:?}"));
    }
}

#[test]
fn the_dirty_flags_are_set_and_flushed_before_the_first_change_and_cleared_last() {
    for kind in [FatKind::Fat16, FatKind::Fat32] {
        let (bytes, layout) = image(kind);
        let disk = bytes.snapshot();
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        volume.write_fat_entry(5, 0).unwrap();
        assert!(volume.is_marked_dirty());
        let (boot, fats) = dirty_flags(&disk, &layout);
        assert!(boot, "{kind:?}: boot state is dirty while mutating");
        assert!(fats.iter().all(|d| *d), "{kind:?}: every FAT copy is dirty");

        // The boot sector, then each FAT copy's entry 1, then a flush, and only
        // then the change itself in each copy.
        let write = |offset: usize| Event::Write {
            offset: offset as u64,
            length: 512,
        };
        assert_eq!(
            disk.events(),
            vec![
                write(0),
                write(layout.fat_offset(0)),
                write(layout.fat_offset(1)),
                Event::Flush,
                write(layout.fat_offset(0)),
                write(layout.fat_offset(1)),
            ],
            "{kind:?}"
        );

        volume.unmount().unwrap();
        assert_eq!(dirty_flags(&disk, &layout), (false, vec![false; 2]));
        // Entry 5 was already free, so the volume is byte for byte as it was.
        disk.assert_same(&bytes, &format!("{kind:?}: closing restores the flags"));
        assert_eq!(disk.events().last(), Some(&Event::Flush));
    }
}

#[test]
fn a_crash_leaves_the_volume_dirty_and_the_next_writer_refuses_it() {
    for kind in [FatKind::Fat16, FatKind::Fat32] {
        let (disk, layout) = image(kind);
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        volume.write_fat_entry(7, 0xFFF).unwrap();
        let crashed = disk.snapshot(); // the disk as a power cut leaves it
        drop(volume);
        let (boot, fats) = dirty_flags(&crashed, &layout);
        assert!(boot && fats.iter().all(|d| *d), "{kind:?}");
        assert!(matches!(
            WriteVolume::mount(crashed).err().unwrap(),
            Error::Dirty(_)
        ));
    }
}

#[test]
fn dropping_a_mount_closes_it_cleanly_and_a_panic_leaves_it_dirty() {
    let (disk, layout) = image(FatKind::Fat16);
    {
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        volume.write_fat_entry(9, 0xFFFF).unwrap();
    }
    assert_eq!(dirty_flags(&disk, &layout), (false, vec![false; 2]));

    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        volume.write_fat_entry(10, 0xFFFF).unwrap();
        panic!("stopped partway");
    }));
    assert!(result.is_err());
    let (boot, fats) = dirty_flags(&disk, &layout);
    assert!(boot && fats.iter().all(|d| *d));
}

#[test]
fn a_write_that_fails_partway_leaves_the_mount_failed_and_the_volume_dirty() {
    let (disk, layout) = image(FatKind::Fat32);
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    volume.write_fat_entry(5, 0).unwrap();
    // The next FAT write reaches the first copy and fails on the second.
    disk.fail_writes_after(1);
    let error = volume.write_fat_entry(6, 0x0FFF_FFFF).unwrap_err();
    assert!(matches!(error, Error::Device(_)), "{error}");
    disk.fail_writes_after(u64::MAX);
    assert!(matches!(volume.write_fat_entry(7, 0), Err(Error::Failed)));
    assert!(matches!(
        volume.write_cluster(3, 0, &[1]),
        Err(Error::Failed)
    ));
    assert!(matches!(volume.flush(), Err(Error::Failed)));
    assert!(matches!(volume.unmount(), Err(Error::Failed)));
    let (boot, fats) = dirty_flags(&disk, &layout);
    assert!(boot && fats.iter().all(|d| *d), "left marked dirty");
}

#[test]
fn a_refused_change_that_wrote_nothing_does_not_fail_the_mount() {
    let (disk, layout) = image(FatKind::Fat16);
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    let past_end = layout.clusters as u32 + 2;
    assert!(matches!(
        volume.write_fat_entry(past_end, 0),
        Err(Error::Bounds)
    ));
    assert!(matches!(
        volume.write_fat_entry(5, 0x1_0000),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        volume.write_cluster(2, 510, &[0; 3]),
        Err(Error::Bounds)
    ));
    assert!(matches!(
        volume.write_cluster(1, 0, &[0]),
        Err(Error::Bounds)
    ));
    assert!(matches!(
        volume.write_cluster(past_end, 0, &[0]),
        Err(Error::Bounds)
    ));
    assert_eq!(
        disk.writes(),
        0,
        "validation fails before anything is written"
    );
    volume.write_fat_entry(5, 0).unwrap();
    volume.unmount().unwrap();
}

#[test]
fn writes_stay_inside_the_volume_inside_a_bigger_device() {
    let (volume_bytes, layout) = image(FatKind::Fat16);
    let offset = 2048u64;
    let guard = 4096u64;
    let disk = Disk::filled(offset + volume_bytes.len() + guard, 0xEE);
    disk.place(offset, &volume_bytes, 0, volume_bytes.len());
    let mut volume = open_writable(disk.clone(), offset).unwrap();
    assert_eq!(volume.size_bytes(), volume_bytes.len());
    let last = layout.clusters as u32 + 1;
    volume.write_cluster(last, 0, &[0xAB; 512]).unwrap();
    assert!(matches!(
        volume.write_cluster(last + 1, 0, &[1]),
        Err(Error::Bounds)
    ));
    volume.write_fat_entry(last, 0xFFFF).unwrap();
    volume.unmount().unwrap();
    assert!(disk.all(0, offset, 0xEE), "before the volume");
    assert!(
        disk.all(offset + volume_bytes.len(), guard, 0xEE),
        "after the volume"
    );
    let at = offset + layout.cluster_offset(last as usize) as u64;
    assert_eq!(&disk.read(at, 512)[..], &[0xAB; 512]);

    assert!(open_writable(disk.clone(), 100).is_err(), "misaligned");
    assert!(open_writable(disk.clone(), disk.len()).is_err());
}

#[test]
fn a_fat12_entry_across_a_sector_boundary_keeps_its_neighbours() {
    let (disk, layout) = image(FatKind::Fat12);
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    // Cluster 341 starts at FAT byte 511: its 12 bits straddle two sectors.
    for (cluster, value) in [(340u32, 0xABC), (341, 0x123), (342, 0xFED), (343, 0x456)] {
        volume.write_fat_entry(cluster, value).unwrap();
    }
    for (cluster, value) in [(340u32, 0xABC), (341, 0x123), (342, 0xFED), (343, 0x456)] {
        assert_eq!(volume.fat_entry_raw(cluster).unwrap(), value, "{cluster}");
    }
    // Overwriting one leaves the entry that shares its byte alone.
    volume.write_fat_entry(341, 0xFFF).unwrap();
    assert_eq!(volume.fat_entry_raw(340).unwrap(), 0xABC);
    assert_eq!(volume.fat_entry_raw(342).unwrap(), 0xFED);
    volume.unmount().unwrap();
    for copy in 0..2 {
        let fat = disk.read(layout.fat_offset(copy) as u64, 12 * 512);
        assert_eq!(&fat[510..513], &[0xBC, 0xFA, 0xFF], "copy {copy}");
    }
}

#[test]
fn every_fat_copy_is_kept_in_step_and_fat32_keeps_its_reserved_bits() {
    for kind in KINDS {
        let (disk, layout) = image(kind);
        if kind == FatKind::Fat32 {
            // Reserved top nibble of entry 9, in both copies.
            for copy in 0..2 {
                let at = layout.fat_offset(copy) + 9 * 4 + 3;
                disk.set_byte(at as u64, 0xA0);
            }
        }
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        volume.write_fat_entry(9, 0x123).unwrap();
        volume.write_fat_entry(10, 0x456).unwrap();
        volume.unmount().unwrap();
        let fat_bytes = layout.fat_sectors * 512;
        assert_eq!(
            disk.read(layout.fat_offset(0) as u64, fat_bytes),
            disk.read(layout.fat_offset(1) as u64, fat_bytes),
            "{kind:?}: copies agree"
        );
        if kind == FatKind::Fat32 {
            let at = (layout.fat_offset(1) + 9 * 4) as u64;
            assert_eq!(disk.byte(at + 3), 0xA0, "reserved bits kept");
            assert_eq!(disk.byte(at), 0x23);
        }
    }
}

#[test]
fn a_fat32_volume_with_mirroring_off_writes_only_its_active_copy() {
    let (disk, layout) = image(FatKind::Fat32);
    disk.set_byte(40, 0x80 | 1); // mirroring disabled, FAT 1 active
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    volume.write_fat_entry(20, 0x0FFF_FFFF).unwrap();
    volume.unmount().unwrap();
    let entry = |copy: usize| {
        let at = layout.fat_offset(copy) + 20 * 4;
        u32::from_le_bytes(disk.read(at as u64, 4).try_into().unwrap())
    };
    assert_eq!(entry(1), 0x0FFF_FFFF);
    assert_eq!(entry(0), 0, "the inactive copy is not touched");
}

#[test]
fn data_clusters_are_written_where_the_fat_geometry_says() {
    for kind in KINDS {
        let (disk, layout) = image(kind);
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        volume.write_cluster(3, 100, b"hello").unwrap();
        volume.write_cluster(2, 0, &[7u8; 512]).unwrap();
        volume.unmount().unwrap();
        let at = layout.cluster_offset(3) as u64 + 100;
        assert_eq!(&disk.read(at, 5)[..], b"hello", "{kind:?}");
        let at = layout.cluster_offset(2) as u64;
        assert_eq!(&disk.read(at, 512)[..], &[7u8; 512], "{kind:?}");
    }
}

#[test]
fn raw_writing_is_a_separate_explicit_capability_and_bounded() {
    let (bytes, _) = image(FatKind::Fat16);
    let disk = bytes.snapshot();
    let raw = RawWriteVolume::open(disk.clone()).unwrap();
    raw.write_volume_bytes(3, &[1, 2, 3]).unwrap();
    raw.flush().unwrap();
    let mut back = [0u8; 3];
    raw.read_volume_bytes(3, &mut back).unwrap();
    assert_eq!(back, [1, 2, 3]);
    // No dirty flags, no validation: the boot sector is not even read.
    assert_eq!(disk.writes(), 1);
    let end = disk.size_bytes();
    assert!(matches!(
        raw.write_volume_bytes(end - 1, &[0, 0]),
        Err(Error::Bounds)
    ));
    assert!(matches!(
        raw.write_volume_bytes(u64::MAX, &[0, 0]),
        Err(Error::Bounds)
    ));

    disk.set_writable(false);
    assert!(matches!(
        RawWriteVolume::open(disk.clone()).err().unwrap(),
        Error::Device(fs_core::Error::ReadOnly)
    ));

    disk.set_writable(true);
    let disk = Disk::filled(1024 + bytes.len(), 0xCC);
    disk.place(1024, &bytes, 0, bytes.len());
    let raw = open_raw_writable(disk.clone(), 1024).unwrap();
    raw.write_volume_bytes(0, &[9]).unwrap();
    assert_eq!(disk.byte(1024), 9);
    assert_eq!(disk.byte(1023), 0xCC);
    assert!(open_raw_writable(disk, 7).is_err());
}

#[test]
fn flush_asks_the_device_to_flush() {
    let (disk, _) = image(FatKind::Fat32);
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    let before = disk.flushes();

    volume.flush().unwrap();
    assert_eq!(disk.flushes(), before + 1);
}

/// What a second writer's own reading of the volume tells it. Somebody who
/// mounted it to write and changed nothing leaves no mark; the first change
/// does, except on FAT12, which has nowhere to put one.
#[test]
fn an_idle_mount_of_ours_leaves_no_mark_and_a_changed_one_does() {
    for kind in KINDS {
        let (disk, layout) = image(kind);
        let mut first = WriteVolume::mount(disk.clone()).unwrap();
        assert!(!dirty_flags(&disk, &layout).0, "{kind:?}");
        // NOT COVERED: an idle mount does not refuse another writer.
        drop(WriteVolume::mount(disk.clone()).unwrap());
        first.mkdir("/made").unwrap();
        match WriteVolume::mount(disk.clone()) {
            Err(Error::Dirty(_)) => assert_ne!(kind, FatKind::Fat12),
            Ok(_) => assert_eq!(kind, FatKind::Fat12, "only FAT12 has no flag"),
            Err(other) => panic!("{kind:?}: {other}"),
        }
    }
}
