//! Where a change to a FAT chain stops, no FAT copy links to a free cluster.

use crate::support;

use fs_fat32::mkfs::{format, FormatOptions};
use fs_fat32::write::WriteVolume;
use fs_fat32::FatKind;
use support::Disk;

/// Small, yet FAT32 with one sector in a cluster.
const VOLUME: u64 = 34 << 20;

fn fat32() -> Disk {
    let disk = Disk::zeroed(VOLUME);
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
    disk
}

/// Every link, in either FAT copy, that leads to a cluster that copy calls
/// free. Looks at the first 4096 entries, where these tests allocate.
fn links_to_free(disk: &Disk) -> Vec<(u64, usize, u32)> {
    let boot = disk.read(0, 512);
    let reserved = u64::from(u16::from_le_bytes([boot[14], boot[15]]));
    let per_fat = u64::from(u32::from_le_bytes(boot[36..40].try_into().unwrap()));
    let mut found = Vec::new();
    for copy in 0..2 {
        let table = disk.read((reserved + copy * per_fat) * 512, 4096 * 4);
        let entry = |cluster: usize| {
            u32::from_le_bytes(table[cluster * 4..cluster * 4 + 4].try_into().unwrap())
                & 0x0FFF_FFFF
        };
        for cluster in 2..4096 {
            let next = entry(cluster);
            if (2..4096).contains(&next) && entry(next as usize) == 0 {
                found.push((copy, cluster, next));
            }
        }
    }
    found
}

/// Runs `change` on copies of `base`, stopped after every number of writes
/// until it completes, and checks each result. Says how many were stopped.
fn stop_everywhere(
    base: &Disk,
    change: impl Fn(&mut WriteVolume<Disk>) -> fs_fat32::Result<()>,
) -> u64 {
    for cut in 0..500 {
        let disk = base.snapshot();
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        disk.fail_writes_after(cut);
        let done = change(&mut volume).is_ok();
        drop(volume);
        assert_eq!(links_to_free(&disk), [], "stopped after {cut} writes");
        if done {
            return cut;
        }
    }
    panic!("the change never completed");
}

#[test]
fn a_folder_that_grows_never_links_to_a_free_cluster() {
    for folder in ["", "/SUB"] {
        let disk = fat32();
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        if !folder.is_empty() {
            volume.mkdir(folder).unwrap();
        }
        // The folder's next cluster is in another sector of the FAT.
        let big = volume.create_file("/BIG").unwrap();
        volume.write(&big, 0, &[1; 200_000]).unwrap();
        // Fill the folder's one cluster, whatever it holds already.
        let used = volume
            .read_dir(if folder.is_empty() { "/" } else { folder })
            .unwrap()
            .len();
        let room = if folder.is_empty() {
            16 - used
        } else {
            14 - used
        };
        for index in 0..room {
            volume.create_file(&format!("{folder}/F{index}")).unwrap();
        }
        volume.unmount().unwrap();
        let cuts = stop_everywhere(&disk, |volume| {
            volume.create_file(&format!("{folder}/LASTONE")).map(drop)
        });
        assert!(cuts > 4, "{folder}: only {cuts} writes");
    }
}

#[test]
fn a_file_that_grows_or_shrinks_never_links_to_a_free_cluster() {
    let disk = fat32();
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    for name in ["/A", "/B"] {
        let file = volume.create_file(name).unwrap();
        volume.write(&file, 0, &[1; 100_000]).unwrap();
    }
    volume.unmount().unwrap();
    stop_everywhere(&disk, |volume| {
        let file = volume.open("/A")?;
        volume.write(&file, 100_000, &[2; 100_000]).map(drop)
    });
    stop_everywhere(&disk, |volume| {
        let file = volume.open("/A")?;
        volume.truncate(&file, 600)
    });
}

/// A long name over the end marker that crosses into the folder's next
/// cluster, where old entries are left after the marker. They never show.
#[test]
fn a_long_name_across_clusters_never_shows_what_is_after_the_end_marker() {
    let base = fat32();
    let mut volume = WriteVolume::mount(base.clone()).unwrap();
    volume.mkdir("/SUB").unwrap();
    // Two clusters: the dots and 30 names, then all but 12 are removed.
    for index in 0..30 {
        volume.create_file(&format!("/SUB/F{index}")).unwrap();
    }
    let sub = volume.stat("/SUB").unwrap().first_cluster;
    let chain = volume.chain_candidates(sub, 3).unwrap();
    assert_eq!(chain.len(), 2);
    let first = volume.cluster_offset(chain[0]).unwrap();
    volume.unmount().unwrap();
    // The end marker is in slot 14 of 16, and the old names after it are whole.
    base.patch(first + 14 * 32, &[0]);
    let mut cuts = 0;
    for cut in 0..100 {
        let disk = base.snapshot();
        let mut volume = WriteVolume::mount(disk.clone()).unwrap();
        disk.fail_writes_after(cut);
        let name = "a name that takes more than three entries";
        let done = volume.create_file(&format!("/SUB/{name}")).is_ok();
        let listed = volume.read_dir("/SUB").unwrap();
        let old = listed.iter().skip(12).find(|entry| entry.name != name);
        assert!(old.is_none(), "stopped after {cut} writes: {old:?}");
        if done {
            assert_eq!(listed.len(), 13);
            cuts = cut;
            break;
        }
    }
    assert!(cuts > 4, "only {cuts} writes");
}
