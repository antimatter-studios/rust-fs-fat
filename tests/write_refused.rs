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
