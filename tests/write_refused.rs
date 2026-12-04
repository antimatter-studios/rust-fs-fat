//! A change that is refused leaves the volume byte for byte as it was, and no
//! change harms another file. The whole image is compared, on disk.

mod support;

use fs_fat32::write::WriteVolume;
use fs_fat32::{Error, FatKind};
use support::{image, Disk, Layout};

const KINDS: [FatKind; 3] = [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32];

fn mount(disk: &Disk) -> WriteVolume<Disk> {
    WriteVolume::mount(disk.clone()).unwrap()
}

/// Runs `change` on a fresh mount. It must be refused, and the image must be
/// the same while the volume is open and after it is closed.
#[track_caller]
fn refused(
    disk: &Disk,
    what: &str,
    change: impl FnOnce(&mut WriteVolume<Disk>) -> fs_fat32::Result<()>,
) -> Error {
    let before = disk.snapshot();
    let mut volume = mount(disk);
    let free = volume.free_clusters();
    let error = change(&mut volume).expect_err(what);
    disk.assert_same(&before, what);
    assert_eq!(volume.free_clusters(), free, "{what}: the free count");
    volume.unmount().unwrap();
    disk.assert_same(&before, &format!("{what}, after closing"));
    error
}

/// A small volume holding `/KEPT`, `/LONG` (three clusters) and `/SUB`.
fn sample(kind: FatKind) -> (Disk, Layout) {
    let (disk, layout) = image(kind);
    let mut volume = mount(&disk);
    let kept = volume.create_file("/KEPT").unwrap();
    volume.write(&kept, 0, &[5; 300]).unwrap();
    let long = volume.create_file("/LONG").unwrap();
    volume.write(&long, 0, &[6; 1500]).unwrap();
    volume.mkdir("/SUB").unwrap();
    volume.unmount().unwrap();
    (disk, layout)
}

#[test]
fn a_refused_change_does_not_mark_the_volume_dirty() {
    for kind in KINDS {
        let (disk, _) = sample(kind);
        refused(&disk, "create over a file", |v| {
            v.create_file("/kept").map(drop)
        });
        refused(&disk, "mkdir over a file", |v| v.mkdir("/KEPT"));
        refused(&disk, "a bad name", |v| v.create_file("/a?b").map(drop));
        refused(&disk, "no such folder", |v| v.mkdir("/NONE/X"));
        refused(&disk, "unlink of nothing", |v| v.unlink("/NONE"));
        refused(&disk, "unlink of a folder", |v| v.unlink("/SUB"));
        refused(&disk, "rmdir of a file", |v| v.rmdir("/KEPT"));
        refused(&disk, "rename over a file", |v| v.rename("/LONG", "/KEPT"));
        refused(&disk, "rename over a folder", |v| v.rename("/KEPT", "/SUB"));
        refused(&disk, "a folder into itself", |v| {
            v.rename("/SUB", "/SUB/X")
        });
        refused(&disk, "a write past 4 GiB", |v| {
            let file = v.open("/KEPT")?;
            v.write(&file, u64::from(u32::MAX), b"xx").map(drop)
        });
        refused(&disk, "a write that does not fit", |v| {
            let file = v.open("/KEPT")?;
            v.write(&file, u64::from(v.free_clusters() + 1) * 512, b"x")
                .map(drop)
        });
        refused(&disk, "a truncate that does not fit", |v| {
            let file = v.open("/KEPT")?;
            v.truncate(&file, u64::from(v.free_clusters() + 1) * 512 + 1)
        });
    }
}

/// Room runs out in the middle: the name, the folder's own cluster, the growth
/// of the folder it goes in. None of it may be half done.
#[test]
fn a_name_or_a_folder_that_does_not_fit_changes_nothing() {
    let long = "n".repeat(255);
    for kind in KINDS {
        let (disk, _) = sample(kind);
        let mut volume = mount(&disk);
        // `/SUB` has one free slot and one free cluster is left.
        for index in 0..13 {
            volume.create_file(&format!("/SUB/S{index}")).unwrap();
        }
        let fill = volume.create_file("/FILL").unwrap();
        let size = u64::from(volume.free_clusters() - 1) * 512;
        volume.truncate(&fill, size).unwrap();
        assert_eq!(volume.free_clusters(), 1);
        volume.unmount().unwrap();
        refused(&disk, "a long name in a folder", |v| {
            v.create_file(&format!("/SUB/{long}")).map(drop)
        });
        refused(&disk, "mkdir that also grows the folder", |v| {
            v.mkdir("/SUB/needs two entries")
        });
        refused(&disk, "a rename that grows the folder", |v| {
            v.rename("/KEPT", &format!("/SUB/{long}"))
        });
    }
    for (kind, slots) in [(FatKind::Fat12, 224), (FatKind::Fat16, 512)] {
        let (disk, _) = sample(kind);
        let mut volume = mount(&disk);
        for index in 3..slots - 2 {
            volume.create_file(&format!("/F{index}")).unwrap();
        }
        volume.unmount().unwrap();
        refused(&disk, "a long name in the root", |v| {
            v.create_file("/a name of three entries").map(drop)
        });
        refused(&disk, "a long folder name in the root", |v| {
            v.mkdir("/a name of three entries")
        });
        refused(&disk, "a longer name in the root", |v| {
            v.rename("/KEPT", "/a name of three entries")
        });
        refused(&disk, "a move to the root", |v| {
            v.mkdir("/NONE/X").expect_err("not there");
            v.rename("/SUB", "/a name of three entries")
        });
    }
}

fn root_at(layout: &Layout) -> u64 {
    match layout.kind {
        FatKind::Fat32 => layout.cluster_offset(2) as u64,
        _ => layout.root_offset() as u64,
    }
}

fn names(volume: &WriteVolume<Disk>, path: &str) -> Vec<String> {
    let list = volume.read_dir(path).unwrap();
    list.into_iter().map(|entry| entry.name).collect()
}

/// Every slot after the end marker is free, whatever is left in it.
#[test]
fn a_new_name_does_not_bring_back_what_is_after_the_end_marker() {
    for kind in KINDS {
        for (name, what) in [("NEW", "one entry"), ("a name of three entries", "three")] {
            // The marker is in slot 3, and an old entry in slot 4 to 8.
            for ghost in 4..9 {
                let (disk, layout) = sample(kind);
                let root = root_at(&layout);
                let mut old = disk.read(root, 32);
                old[..5].copy_from_slice(b"GHOST");
                disk.patch(root + ghost * 32, &old);
                let mut volume = mount(&disk);
                volume.create_file(&format!("/{name}")).unwrap();
                assert_eq!(
                    names(&volume, "/"),
                    ["KEPT", "LONG", "SUB", name],
                    "{kind:?}: {what}, an old entry in slot {ghost}"
                );
                volume.rename("/SUB", "/another long name").unwrap();
                assert_eq!(
                    names(&volume, "/"),
                    ["KEPT", "LONG", name, "another long name"],
                    "{kind:?}: {what}, a rename, an old entry in slot {ghost}"
                );
                volume.unmount().unwrap();
            }
        }
    }
}

/// A folder whose old entries reach its last slot grows past them.
#[test]
fn a_folder_grows_over_what_is_after_its_end_marker() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let mut volume = mount(&disk);
        for index in 0..12 {
            volume.create_file(&format!("/SUB/S{index}")).unwrap();
        }
        let sub = volume.stat("/SUB").unwrap().first_cluster as usize;
        volume.unmount().unwrap();
        let at = layout.cluster_offset(sub) as u64;
        let old = disk.read(root_at(&layout), 32);
        disk.patch(at + 15 * 32, &old);
        let mut volume = mount(&disk);
        let name = "a name of three entries";
        volume.create_file(&format!("/SUB/{name}")).unwrap();
        let listed = names(&volume, "/SUB");
        assert_eq!(listed.len(), 13, "{kind:?}: {listed:?}");
        assert_eq!(listed[12], name, "{kind:?}");
    }
}

/// Where the short entry of root slot `slot` is.
fn root_slot(layout: &Layout, slot: u64) -> u64 {
    root_at(layout) + slot * 32
}

/// Makes the root entry in `slot` start at `cluster`.
fn set_first(disk: &Disk, layout: &Layout, slot: u64, cluster: u32) {
    let at = root_slot(layout, slot);
    disk.patch(at + 26, &(cluster as u16).to_le_bytes());
    if layout.kind == FatKind::Fat32 {
        disk.patch(at + 20, &((cluster >> 16) as u16).to_le_bytes());
    }
}

#[test]
fn a_folder_without_a_cluster_is_not_half_moved() {
    for kind in KINDS {
        for first in [1u32, 0xFFF0] {
            let (disk, layout) = sample(kind);
            mount(&disk).mkdir("/DEST").unwrap();
            set_first(&disk, &layout, 2, first);
            if u64::from(first) < layout.clusters as u64 {
                // A real cluster on this volume: use one past the end.
                set_first(&disk, &layout, 2, layout.clusters as u32 + 2);
            }
            refused(&disk, "a move of a folder with no cluster", |v| {
                v.rename("/SUB", "/DEST/SUB")
            });
        }
    }
}

/// The second slot of a folder that lost its `..` is another file's entry.
#[test]
fn a_move_does_not_write_over_an_entry_that_is_not_dotdot() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let mut volume = mount(&disk);
        volume.mkdir("/DEST").unwrap();
        let sub = volume.stat("/SUB").unwrap().first_cluster as usize;
        volume.unmount().unwrap();
        let mut entry = disk.read(root_at(&layout), 32);
        entry[..5].copy_from_slice(b"INSUB");
        // No cluster and no bytes: an empty file.
        entry[20..22].fill(0);
        entry[26..32].fill(0);
        disk.patch(layout.cluster_offset(sub) as u64 + 32, &entry);
        refused(&disk, "a move of a folder without ..", |v| {
            v.rename("/SUB", "/DEST/SUB")
        });
    }
}

/// `/LONG` runs a, b, c and back to b.
fn looped(kind: FatKind) -> (Disk, Layout, u32) {
    let (disk, layout) = sample(kind);
    let first = mount(&disk).stat("/LONG").unwrap().first_cluster;
    layout.set_entry(&disk, first as usize + 2, first + 1);
    (disk, layout, first)
}

#[test]
fn a_loop_is_freed_once() {
    for kind in KINDS {
        for shorten in [false, true] {
            let (disk, _, _) = looped(kind);
            let mut volume = mount(&disk);
            let free = volume.free_clusters();
            if shorten {
                let file = volume.open("/LONG").unwrap();
                volume.truncate(&file, 0).unwrap();
            } else {
                volume.unlink("/LONG").unwrap();
            }
            let now = volume.free_clusters();
            assert_eq!(now, free + 3, "{kind:?}, shorten {shorten}");
            volume.unmount().unwrap();
            assert_eq!(mount(&disk).free_clusters(), free + 3, "{kind:?}");
        }
    }
}

#[test]
fn shortening_a_loop_keeps_the_clusters_the_file_still_has() {
    for kind in KINDS {
        let (disk, _, _) = looped(kind);
        let mut volume = mount(&disk);
        let file = volume.open("/LONG").unwrap();
        volume.truncate(&file, 1000).unwrap();
        volume.unmount().unwrap();
        let mut volume = mount(&disk);
        let file = volume.open("/LONG").unwrap();
        let mut read = [0; 1000];
        volume.read(&file, 0, &mut read).unwrap();
        assert!(read == [6; 1000], "{kind:?}");
    }
}

/// What is read back as the file's new length is not there.
#[test]
fn shortening_to_more_than_the_chain_holds_is_refused() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let first = mount(&disk).stat("/LONG").unwrap().first_cluster;
        layout.set_entry(&disk, first as usize, 1);
        refused(&disk, "a chain shorter than the new length", |v| {
            let file = v.open("/LONG")?;
            v.truncate(&file, 1000)
        });
        // As much as there is, or nothing, is still possible.
        for length in [512, 0] {
            let mut volume = mount(&disk);
            let file = volume.open("/LONG").unwrap();
            volume.truncate(&file, length).unwrap();
            volume.unmount().unwrap();
        }
    }
}

#[test]
fn a_bad_cluster_is_not_freed_with_the_file_that_leads_to_it() {
    for kind in KINDS {
        let bad = 0x0FFF_FFF7u32;
        let bad = match kind {
            FatKind::Fat12 => bad & 0xFFF,
            FatKind::Fat16 => bad & 0xFFFF,
            FatKind::Fat32 => bad,
        };
        let (disk, layout) = sample(kind);
        let volume = mount(&disk);
        let first = volume.stat("/LONG").unwrap().first_cluster;
        let free = volume.free_clusters();
        drop(volume);
        layout.set_entry(&disk, first as usize + 2, bad);
        let mut volume = mount(&disk);
        volume.unlink("/LONG").unwrap();
        assert_eq!(volume.free_clusters(), free + 2, "{kind:?}");
        let mark = volume.fat_value(first + 2).unwrap();
        assert!(
            matches!(mark, fs_fat32::primitives::FatValue::Bad),
            "{kind:?}"
        );
    }
}
