//! A folder whose cluster chain leads to a free cluster, as a stopped save can
//! leave it, still lists what it held; the damage is said and writing to the
//! folder is refused.

use crate::support;

use fs_core::layers::{FileAPI, HealthState, VolumeAPI};
use fs_fat32::mkfs::{format, FormatOptions};
use fs_fat32::write::WriteVolume;
use fs_fat32::{FatKind, Volume};
use support::Disk;

/// A FAT32 volume with a full first cluster in the root and in `/SUB`, and the
/// cluster of `/SUB`.
fn volume() -> (Disk, u32) {
    let disk = Disk::zeroed(34 << 20);
    format(
        &disk,
        &FormatOptions {
            kind: Some(FatKind::Fat32),
            sectors_per_cluster: Some(1),
            serial: Some(1),
            ..FormatOptions::default()
        },
    )
    .unwrap();
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    volume.mkdir("/SUB").unwrap();
    for index in 0..14 {
        volume.create_file(&format!("/SUB/S{index}")).unwrap();
    }
    for index in 0..15 {
        volume.create_file(&format!("/R{index}")).unwrap();
    }
    volume.unmount().unwrap();
    let reader = Volume::open(disk.clone()).unwrap();
    let root = reader.read_dir(&reader.root().unwrap()).unwrap();
    let sub = root.iter().find(|entry| entry.name == "SUB").unwrap();
    let first = sub.node.first_cluster();
    drop(reader);
    (disk, first)
}

/// Sets `cluster`'s entry in both copies of the FAT.
fn set_entry(disk: &Disk, cluster: u32, value: u32) {
    let boot = disk.read(0, 512);
    let reserved = u64::from(u16::from_le_bytes([boot[14], boot[15]]));
    let per_fat = u64::from(u32::from_le_bytes(boot[36..40].try_into().unwrap()));
    for copy in 0..2 {
        let at = (reserved + copy * per_fat) * 512 + u64::from(cluster) * 4;
        disk.patch(at, &value.to_le_bytes());
    }
}

const FREE: u32 = 5000;

#[test]
fn a_damaged_root_lists_what_is_sound_and_health_says_so() {
    let (disk, _) = volume();
    for next in [FREE, 2, 0x0FFF_FFF0, 0x0FFF_FFF7] {
        set_entry(&disk, 2, next);
        let reader = Volume::open(disk.clone()).unwrap();
        let root = reader.root().unwrap();
        assert_eq!(reader.read_dir(&root).unwrap().len(), 16, "{next:#x}");
        let health = reader.health().unwrap();
        assert_eq!(health.state, HealthState::Damaged, "{next:#x}");
        let said = health
            .findings
            .iter()
            .any(|finding| finding.detail.contains("only the first 1 clusters"));
        assert!(said, "{next:#x}: {health:?}");
        assert!(reader.support().unwrap().files);
    }
}

#[test]
fn entries_left_in_a_free_cluster_are_not_listed() {
    let (disk, sub) = volume();
    // The cluster after the root's holds `/SUB`'s old entries.
    set_entry(&disk, 2, sub);
    set_entry(&disk, sub, 0);
    let reader = Volume::open(disk).unwrap();
    assert_eq!(reader.read_dir(&reader.root().unwrap()).unwrap().len(), 16);
}

#[test]
fn a_folder_that_leads_to_a_free_cluster_is_listed_and_says_so() {
    let (disk, sub) = volume();
    set_entry(&disk, sub, FREE);
    let reader = Volume::open(disk.clone()).unwrap();
    let root = reader.read_dir(&reader.root().unwrap()).unwrap();
    let node = &root.iter().find(|entry| entry.name == "SUB").unwrap().node;
    assert_eq!(reader.read_dir(node).unwrap().len(), 14);
    let said = reader.directory_damage(node).unwrap().unwrap();
    assert!(said.contains("free cluster"), "{said}");
    let health = reader.health().unwrap();
    assert_eq!(health.state, HealthState::Damaged);
    let said = health
        .findings
        .iter()
        .any(|finding| finding.detail.contains("cluster 5000, which is free"));
    assert!(said, "{health:?}");
    assert_eq!(
        reader.directory_damage(&reader.root().unwrap()).unwrap(),
        None
    );
    // Any other break may hide entries, so the folder is refused, and no more.
    set_entry(&disk, sub, sub);
    let reader = Volume::open(disk).unwrap();
    assert!(reader.read_dir(node).is_err());
    assert_eq!(reader.read_dir(&reader.root().unwrap()).unwrap().len(), 16);
}

#[test]
fn a_damaged_folder_is_not_written_to() {
    let (disk, _) = volume();
    set_entry(&disk, 2, FREE);
    let before = disk.snapshot();
    assert!(WriteVolume::mount(disk.clone()).is_err());
    disk.assert_same(&before, "a refused mount");
}
