//! A change that is refused leaves the volume byte for byte as it was, and no
//! change harms another file. The whole image is compared, on disk.

use crate::support;

use fs_core::BlockRead;
use fs_fat32::mkfs::{format, format_path, FormatOptions};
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

/// The cluster the loop went back to is used once when its link is gone.
#[test]
fn a_loop_that_was_cut_takes_changes_before_the_volume_is_closed() {
    for kind in KINDS {
        // Cut in the loop, and just before the cluster it went back to.
        for length in [1000, 500] {
            let (disk, _, first) = looped(kind);
            let mut volume = mount(&disk);
            let free = volume.free_clusters();
            let file = volume.open("/LONG").unwrap();
            volume.truncate(&file, length).unwrap();
            volume.write(&file, 0, b"new").unwrap();
            volume.truncate(&file, 1500).unwrap();
            assert_eq!(volume.stat("/LONG").unwrap().first_cluster, first);
            volume.unlink("/LONG").unwrap();
            assert_eq!(volume.free_clusters(), free + 3, "{kind:?}");
            volume.unmount().unwrap();
        }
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

#[test]
fn a_file_that_shares_clusters_with_another_is_not_changed() {
    type Damage = fn(&Disk, &Layout, u32, u32);
    let damages: [(&str, Damage); 3] = [
        ("two names, one start", |d, l, kept, _| {
            set_first(d, l, 1, kept)
        }),
        ("a start inside the other", |d, l, _, long| {
            set_first(d, l, 0, long + 1)
        }),
        ("two chains that meet", |d, l, kept, long| {
            l.set_entry(d, kept as usize, long + 1)
        }),
    ];
    for kind in KINDS {
        for (what, damage) in damages {
            let (disk, layout) = sample(kind);
            let volume = mount(&disk);
            let kept = volume.stat("/KEPT").unwrap().first_cluster;
            let long = volume.stat("/LONG").unwrap().first_cluster;
            drop(volume);
            damage(&disk, &layout, kept, long);
            disk.patch(root_slot(&layout, 1) + 28, &500u32.to_le_bytes());
            for path in ["/KEPT", "/LONG"] {
                refused(&disk, &format!("{what}: unlink"), |v| v.unlink(path));
                refused(&disk, &format!("{what}: shorten"), |v| {
                    let file = v.open(path)?;
                    v.truncate(&file, 0)
                });
                refused(&disk, &format!("{what}: write"), |v| {
                    let file = v.open(path)?;
                    v.write(&file, 0, b"x").map(drop)
                });
                refused(&disk, &format!("{what}: grow"), |v| {
                    let file = v.open(path)?;
                    v.truncate(&file, 5000)
                });
            }
            // Everything that shares nothing still takes changes.
            let mut volume = mount(&disk);
            volume.rename("/KEPT", "/MOVED").unwrap();
            let file = volume.create_file("/SUB/OTHER").unwrap();
            volume.write(&file, 0, &[7; 2000]).unwrap();
            volume.truncate(&file, 100).unwrap();
            volume.unlink("/SUB/OTHER").unwrap();
            volume.rmdir("/SUB").unwrap();
            volume.unmount().unwrap();
        }
    }
}

#[test]
fn a_folder_that_shares_clusters_is_not_changed() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let volume = mount(&disk);
        let sub = volume.stat("/SUB").unwrap().first_cluster;
        drop(volume);
        // A file over the folder's cluster.
        set_first(&disk, &layout, 0, sub);
        refused(&disk, "create in it", |v| v.create_file("/SUB/X").map(drop));
        refused(&disk, "mkdir in it", |v| v.mkdir("/SUB/X"));
        refused(&disk, "move into it", |v| v.rename("/LONG", "/SUB/X"));
        refused(&disk, "remove it", |v| v.rmdir("/SUB"));
        refused(&disk, "write the file over it", |v| {
            let file = v.open("/KEPT")?;
            v.write(&file, 0, b"x").map(drop)
        });
        refused(&disk, "remove the file over it", |v| v.unlink("/KEPT"));
    }
}

/// Entries already in a folder that shares its cluster with a file, and a
/// folder moved elsewhere, change that cluster too.
#[test]
fn what_is_in_a_folder_that_shares_clusters_is_not_changed() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let mut volume = mount(&disk);
        volume.mkdir("/DEST").unwrap();
        volume.mkdir("/SUB/DIR").unwrap();
        volume.create_file("/SUB/IN").unwrap();
        let sub = volume.stat("/SUB").unwrap().first_cluster;
        volume.unmount().unwrap();
        set_first(&disk, &layout, 0, sub);
        refused(&disk, "remove", |v| v.unlink("/SUB/IN"));
        refused(&disk, "rename", |v| v.rename("/SUB/IN", "/SUB/OUT"));
        refused(&disk, "move out", |v| v.rename("/SUB/IN", "/OUT"));
        refused(&disk, "rmdir", |v| v.rmdir("/SUB/DIR"));
        refused(&disk, "move the folder", |v| v.rename("/SUB", "/DEST/SUB"));
        refused(&disk, "write", |v| {
            let file = v.open("/SUB/IN")?;
            v.write(&file, 0, b"x").map(drop)
        });
        refused(&disk, "grow", |v| {
            let file = v.open("/SUB/IN")?;
            v.truncate(&file, 10)
        });
    }
}

#[test]
fn a_file_that_starts_at_the_root_directory_does_not_free_it() {
    let (disk, layout) = sample(FatKind::Fat32);
    set_first(&disk, &layout, 0, 2);
    refused(&disk, "remove", |v| v.unlink("/KEPT"));
}

fn format_options(size: Option<u64>, offset: u64) -> FormatOptions {
    FormatOptions {
        kind: Some(FatKind::Fat32),
        sectors_per_cluster: Some(1),
        size,
        offset,
        ..FormatOptions::default()
    }
}

#[test]
fn a_format_that_is_refused_does_not_make_or_grow_the_file() {
    // Far too small for FAT32, and then an offset inside a sector.
    for (size, offset) in [(4 << 20, 0), (64 << 20, 100)] {
        let options = format_options(Some(size), offset);
        let (disk, _) = sample(FatKind::Fat12);
        let before = disk.snapshot();
        format_path(disk.path(), &options).expect_err("refused");
        let now = std::fs::metadata(disk.path()).unwrap().len();
        assert_eq!(now, before.len(), "the old image has grown");
        disk.assert_same(&before, "a refused format");
        let new = disk.path().with_extension("new");
        format_path(&new, &options).expect_err("refused");
        let made = new.exists();
        let _ = std::fs::remove_file(&new);
        assert!(!made, "a file was made");
    }
}

/// A device that only takes transfers of whole 4096-byte blocks.
struct BigBlocks(Disk);

impl BigBlocks {
    fn takes(&self, offset: u64, length: usize) -> fs_core::Result<()> {
        if !offset.is_multiple_of(4096) || !length.is_multiple_of(4096) {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput).into());
        }
        Ok(())
    }
}

impl BlockRead for BigBlocks {
    fn read_at(&self, offset: u64, output: &mut [u8]) -> fs_core::Result<()> {
        self.takes(offset, output.len())?;
        self.0.read_at(offset, output)
    }

    fn size_bytes(&self) -> u64 {
        self.0.len()
    }
}

impl fs_core::BlockDevice for BigBlocks {
    fn write_at(&self, offset: u64, data: &[u8]) -> fs_core::Result<()> {
        self.takes(offset, data.len())?;
        self.0.write_at(offset, data)
    }

    fn flush(&self) -> fs_core::Result<()> {
        Ok(())
    }

    fn is_writable(&self) -> bool {
        true
    }
}

#[test]
fn a_format_the_blocks_of_the_device_cannot_take_keeps_the_old_volume() {
    let disk = Disk::zeroed(64 << 20);
    format(&disk, &format_options(None, 0)).unwrap();
    let before = disk.snapshot();
    let device = BigBlocks(disk.clone());
    format(&device, &format_options(None, 0)).expect_err("refused");
    disk.assert_same(&before, "a refused format");
    // Sectors as large as the blocks are taken.
    let big = FormatOptions {
        kind: None,
        bytes_per_sector: 4096,
        label: Some("BIG".into()),
        ..format_options(None, 0)
    };
    format(&device, &big).unwrap();
}

/// The first copy of the table lost the end of `/LONG`; the second still has
/// it, so its data is not written over.
#[test]
fn a_cluster_one_copy_of_the_table_calls_used_is_not_taken() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let first = mount(&disk).stat("/LONG").unwrap().first_cluster as usize;
        let second_copy = layout.fat_offset(1) as u64;
        let length = layout.fat_sectors * layout.sector;
        let saved = disk.read(second_copy, length);
        layout.set_entry(&disk, first, 0x0FFF_FFFF >> (28 - bits(kind)));
        layout.set_entry(&disk, first + 1, 0);
        layout.set_entry(&disk, first + 2, 0);
        let free_in_both = mount(&disk).free_clusters();
        disk.patch(second_copy, &saved);
        let before = disk.read(layout.cluster_offset(first + 1) as u64, 1024);
        let mut volume = mount(&disk);
        assert_eq!(volume.free_clusters(), free_in_both - 2, "{kind:?}");
        let fill = volume.create_file("/FILL").unwrap();
        let free = u64::from(volume.free_clusters());
        volume.truncate(&fill, free * 512).unwrap();
        assert_eq!(volume.free_clusters(), 0);
        let after = disk.read(layout.cluster_offset(first + 1) as u64, 1024);
        assert!(before == after, "{kind:?}: the data is gone");
        volume.unmount().unwrap();
        refused(&disk, "a write to a full volume", |v| {
            let fill = v.open("/FILL")?;
            v.write(&fill, free * 512, b"x").map(drop)
        });
    }
}

fn end_mark(kind: FatKind) -> u32 {
    0x0FFF_FFFF >> (28 - bits(kind))
}

/// Keeps the second copy of the table as it is while `damage` changes both.
fn in_the_first_copy(disk: &Disk, layout: &Layout, damage: impl FnOnce()) {
    let at = layout.fat_offset(1) as u64;
    let saved = disk.read(at, layout.fat_sectors * layout.sector);
    damage();
    disk.patch(at, &saved);
}

/// Two wrong entries in the first copy give the end of `/VIC` to `/LONG`:
/// nothing is used twice, and only the second copy knows.
#[test]
fn a_chain_the_copies_of_the_table_disagree_about_is_not_changed() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let mut volume = mount(&disk);
        let file = volume.create_file("/VIC").unwrap();
        volume.write(&file, 0, &[8; 1500]).unwrap();
        let long = volume.stat("/LONG").unwrap().first_cluster;
        let vic = volume.stat("/VIC").unwrap().first_cluster;
        volume.unmount().unwrap();
        in_the_first_copy(&disk, &layout, || {
            layout.set_entry(&disk, long as usize + 1, vic + 1);
            layout.set_entry(&disk, vic as usize, end_mark(kind));
            // What `/LONG` loses is not free either.
            layout.set_entry(&disk, long as usize + 2, end_mark(kind));
        });
        for path in ["/LONG", "/VIC"] {
            refused(&disk, "unlink", |v| v.unlink(path));
            for length in [0, 600, 1600] {
                refused(&disk, "set the length", |v| {
                    let file = v.open(path)?;
                    v.truncate(&file, length)
                });
            }
            refused(&disk, "write", |v| {
                let file = v.open(path)?;
                v.write(&file, 0, b"x").map(drop)
            });
        }
        // Everything else still takes changes.
        let mut volume = mount(&disk);
        let file = volume.open("/KEPT").unwrap();
        volume.write(&file, 0, &[9; 2000]).unwrap();
        volume.rename("/LONG", "/MOVED").unwrap();
        volume.unlink("/KEPT").unwrap();
        volume.rmdir("/SUB").unwrap();
        volume.unmount().unwrap();
        let data = disk.read(layout.cluster_offset(vic as usize) as u64, 1500);
        assert!(data == [8; 1500], "{kind:?}");
    }
}

#[test]
fn a_folder_the_copies_of_the_table_disagree_about_is_not_changed() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        mount(&disk).create_file("/SUB/IN").unwrap();
        let sub = mount(&disk).stat("/SUB").unwrap().first_cluster;
        in_the_first_copy(&disk, &layout, || {
            layout.set_entry(&disk, sub as usize, sub + 1);
            layout.set_entry(&disk, sub as usize + 1, end_mark(kind));
        });
        refused(&disk, "create", |v| v.create_file("/SUB/X").map(drop));
        refused(&disk, "remove", |v| v.unlink("/SUB/IN"));
        refused(&disk, "write", |v| {
            let file = v.open("/SUB/IN")?;
            v.write(&file, 0, b"x").map(drop)
        });
        refused(&disk, "move into it", |v| v.rename("/KEPT", "/SUB/X"));
    }
}

/// Changes `damage` makes to every copy stay in the second copy alone.
fn in_the_second_copy(disk: &Disk, layout: &Layout, damage: impl FnOnce()) {
    let at = layout.fat_offset(0) as u64;
    let saved = disk.read(at, layout.fat_sectors * layout.sector);
    damage();
    disk.patch(at, &saved);
}

/// Only the second copy says `/A` goes on into `/B`: what it leads to may be
/// `/A`'s, so `/B` is not changed either.
#[test]
fn a_chain_another_copy_of_the_table_leads_into_is_not_changed() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let mut volume = mount(&disk);
        for name in ["/A", "/B"] {
            let file = volume.create_file(name).unwrap();
            volume.write(&file, 0, &[3; 1500]).unwrap();
        }
        let a = volume.stat("/A").unwrap().first_cluster;
        let b = volume.stat("/B").unwrap().first_cluster;
        volume.unmount().unwrap();
        in_the_second_copy(&disk, &layout, || {
            layout.set_entry(&disk, a as usize, b + 1);
        });
        for path in ["/A", "/B"] {
            refused(&disk, "unlink", |v| v.unlink(path));
            refused(&disk, "shorten", |v| {
                let file = v.open(path)?;
                v.truncate(&file, 0)
            });
            refused(&disk, "write", |v| {
                let file = v.open(path)?;
                v.write(&file, 0, b"x").map(drop)
            });
        }
    }
}

/// What a file gives back is taken again in the same mount.
#[test]
fn clusters_that_were_freed_are_taken_again() {
    for kind in KINDS {
        let (disk, _) = sample(kind);
        let mut volume = mount(&disk);
        let fill = volume.create_file("/FILL").unwrap();
        let free = u64::from(volume.free_clusters());
        volume.truncate(&fill, free * 512).unwrap();
        volume.truncate(&fill, 512).unwrap();
        let more = volume.create_file("/MORE").unwrap();
        volume.truncate(&more, (free - 1) * 512).unwrap();
        assert_eq!(volume.free_clusters(), 0, "{kind:?}");
        volume.unmount().unwrap();
    }
}

/// Files made in this mount and then joined are used twice like any others.
#[test]
fn files_made_and_joined_in_one_mount_are_refused() {
    for kind in KINDS {
        let (disk, _) = image(kind);
        let mut volume = mount(&disk);
        for name in ["/ONE", "/TWO"] {
            let file = volume.create_file(name).unwrap();
            volume.write(&file, 0, &[1; 1500]).unwrap();
        }
        let one = volume.stat("/ONE").unwrap().first_cluster;
        let two = volume.stat("/TWO").unwrap().first_cluster;
        volume.write_fat_entry(one + 2, two + 1).unwrap();
        for path in ["/ONE", "/TWO"] {
            assert!(volume.unlink(path).is_err(), "{kind:?}: {path}");
        }
        volume.unmount().unwrap();
    }
}

/// A file whose first cluster was freed on its own gives it back when removed.
#[test]
fn a_file_whose_first_cluster_was_freed_gives_it_back() {
    for kind in KINDS {
        let (disk, _) = sample(kind);
        let mut volume = mount(&disk);
        let kept = volume.stat("/KEPT").unwrap().first_cluster;
        volume.write_fat_entry(kept, 0).unwrap();
        volume.unlink("/KEPT").unwrap();
        let free = volume.free_clusters();
        volume.unmount().unwrap();
        assert_eq!(mount(&disk).free_clusters(), free, "{kind:?}");
    }
}

/// Two marks for the end of a chain say the same.
#[test]
fn another_mark_for_the_end_is_no_disagreement() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let first = mount(&disk).stat("/LONG").unwrap().first_cluster;
        in_the_first_copy(&disk, &layout, || {
            layout.set_entry(&disk, first as usize + 2, end_mark(kind) - 7);
        });
        let mut volume = mount(&disk);
        let file = volume.open("/LONG").unwrap();
        volume.write(&file, 0, b"x").unwrap();
        volume.unlink("/LONG").unwrap();
        volume.unmount().unwrap();
    }
}

/// Writing entries of the table one by one is what a repair does: the volume
/// takes changes to what the repair made sound, and refuses what it broke.
#[test]
fn entries_written_one_by_one_change_what_is_refused() {
    for kind in KINDS {
        let (disk, _) = sample(kind);
        let mut volume = mount(&disk);
        let kept = volume.stat("/KEPT").unwrap().first_cluster;
        let long = volume.stat("/LONG").unwrap().first_cluster;
        let whole = volume.free_clusters();
        // Now two chains meet.
        volume.write_fat_entry(kept, long + 1).unwrap();
        for path in ["/KEPT", "/LONG"] {
            assert!(volume.unlink(path).is_err(), "{kind:?}: {path}");
        }
        // And now they do not.
        volume.write_fat_entry(kept, end_mark(kind)).unwrap();
        // A cluster that is free but led to is not given away.
        volume.write_fat_entry(long + 2, 0).unwrap();
        assert_eq!(volume.free_clusters(), whole, "{kind:?}");
        let fill = volume.create_file("/FILL").unwrap();
        volume.truncate(&fill, u64::from(whole) * 512).unwrap();
        let free = volume.fat_value(long + 2).unwrap();
        assert!(
            matches!(free, fs_fat32::primitives::FatValue::Free),
            "{kind:?}: {free:?}"
        );
        volume.unlink("/FILL").unwrap();
        // Repaired: the end of the chain is one cluster earlier.
        volume.write_fat_entry(long + 1, end_mark(kind)).unwrap();
        assert_eq!(volume.free_clusters(), whole + 1, "{kind:?}");
        let file = volume.open("/LONG").unwrap();
        volume.truncate(&file, 0).unwrap();
        volume.unlink("/KEPT").unwrap();
        let free = volume.free_clusters();
        volume.unmount().unwrap();
        assert_eq!(mount(&disk).free_clusters(), free, "{kind:?}");
    }
}

/// A cluster that is free but led to can be used once the file is gone.
#[test]
fn a_freed_entry_is_free_when_the_file_that_leads_to_it_is_removed() {
    for kind in KINDS {
        let (disk, _) = sample(kind);
        let mut volume = mount(&disk);
        let long = volume.stat("/LONG").unwrap().first_cluster;
        let before = volume.free_clusters();
        volume.write_fat_entry(long + 2, 0).unwrap();
        volume.unlink("/LONG").unwrap();
        assert_eq!(volume.free_clusters(), before + 3, "{kind:?}");
        volume.unmount().unwrap();
        assert_eq!(mount(&disk).free_clusters(), before + 3, "{kind:?}");
    }
}

/// An entry that was written is the same in every copy.
#[test]
fn an_entry_written_on_its_own_is_agreed_on() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let long = mount(&disk).stat("/LONG").unwrap().first_cluster;
        in_the_first_copy(&disk, &layout, || {
            layout.set_entry(&disk, long as usize, end_mark(kind));
            layout.set_entry(&disk, long as usize + 1, 0);
            layout.set_entry(&disk, long as usize + 2, 0);
        });
        let mut volume = mount(&disk);
        let free = volume.free_clusters();
        for (cluster, value) in [(long + 2, end_mark(kind)), (long + 1, long + 2)] {
            volume.write_fat_entry(cluster, value).unwrap();
            assert_eq!(volume.free_clusters(), free, "{kind:?}");
        }
        volume.write_fat_entry(long, long + 1).unwrap();
        let file = volume.open("/LONG").unwrap();
        volume.truncate(&file, 500).unwrap();
        assert_eq!(volume.free_clusters(), free + 2, "{kind:?}");
    }
}

/// A spare copy that cannot be read does not stop the mount, and what was read
/// of it still counts.
#[test]
fn a_spare_copy_of_the_table_that_cannot_be_read_does_not_stop_the_mount() {
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        let free = mount(&disk).free_clusters();
        let at = layout.fat_offset(1) as u64;
        // Past what the operations below change.
        disk.fail_reads_of(at + 4096..at + 4608);
        let mut volume = mount(&disk);
        assert_eq!(volume.free_clusters(), free, "{kind:?}");
        let file = volume.open("/LONG").unwrap();
        volume.write(&file, 0, b"x").unwrap();
        volume.unlink("/KEPT").unwrap();
        volume.unmount().unwrap();
    }
}

/// A boot sector can claim 255 copies of the table: few of them are read.
#[test]
fn not_every_one_of_many_copies_of_the_table_is_compared() {
    let (disk, layout) = image(FatKind::Fat16);
    disk.set_byte(16, 100);
    let table = disk.read(layout.fat_offset(0) as u64, layout.fat_sectors * 512);
    for copy in 1..100 {
        disk.patch(layout.fat_offset(copy) as u64, &table);
    }
    // Whatever is in the copies after the first four is not asked for.
    let from = layout.fat_offset(4) as u64;
    disk.fail_reads_of(from..layout.fat_offset(100) as u64);
    let reads = disk.reads();
    drop(mount(&disk));
    assert!(disk.reads() - reads < 60, "{} reads", disk.reads() - reads);
}

/// Folders that all start in one long chain: each piece of it is read once.
#[test]
fn folders_that_share_a_chain_do_not_multiply_the_work() {
    const CHAIN: usize = 1000;
    for kind in KINDS {
        let (disk, layout) = sample(kind);
        for index in 0..CHAIN {
            let cluster = 100 + index;
            let next = if index + 1 == CHAIN {
                end_mark(kind)
            } else {
                cluster as u32 + 1
            };
            layout.set_entry(&disk, cluster, next);
            // Every slot is a removed entry: no end marker.
            let removed = [[0xE5; 32]; 16].concat();
            disk.patch(layout.cluster_offset(cluster) as u64, &removed);
        }
        // The last cluster holds a file that starts where `/LONG` does.
        let mut entry = disk.read(root_slot(&layout, 1), 32);
        entry[..5].copy_from_slice(b"AGAIN");
        let last = layout.cluster_offset(100 + CHAIN - 1) as u64;
        disk.patch(last, &entry);
        let mut volume = mount(&disk);
        for index in 0..100 {
            volume.mkdir(&format!("/SUB/D{index}")).unwrap();
        }
        let sub = volume.stat("/SUB").unwrap().first_cluster;
        let chain = volume.chain_candidates(sub, 100).unwrap();
        volume.unmount().unwrap();
        for index in 0..100 {
            let (cluster, slot) = ((index + 2) / 16, (index + 2) % 16);
            let at = layout.cluster_offset(chain[cluster] as usize) + slot * 32;
            let first = (100 + index * 2) as u16;
            disk.patch(at as u64 + 26, &first.to_le_bytes());
        }
        let reads = disk.reads();
        let volume = mount(&disk);
        let reads = disk.reads() - reads;
        assert!(reads < 5 * CHAIN as u64, "{kind:?}: {reads} reads");
        drop(volume);
        refused(&disk, "a file another folder has too", |v| {
            v.unlink("/LONG")
        });
        refused(&disk, "a folder in the chain", |v| v.mkdir("/SUB/D99/NEW"));
    }
}

/// A folder whose chain goes round, or that breaks, still stops the mount,
/// also after its end marker.
#[test]
fn a_folder_with_a_damaged_chain_is_not_written_to() {
    for kind in KINDS {
        for next in [0, 1, 2] {
            let (disk, layout) = sample(kind);
            let sub = mount(&disk).stat("/SUB").unwrap().first_cluster;
            let next = [1, sub, sub + 1][next];
            layout.set_entry(&disk, sub as usize, next);
            layout.set_entry(&disk, sub as usize + 1, sub);
            let error = WriteVolume::mount(disk.clone()).err();
            assert!(matches!(error, Some(Error::Dirty(_))), "{kind:?}: {next}");
        }
    }
}

fn bits(kind: FatKind) -> u32 {
    match kind {
        FatKind::Fat12 => 12,
        FatKind::Fat16 => 16,
        FatKind::Fat32 => 28,
    }
}
