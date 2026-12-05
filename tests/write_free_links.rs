//! A volume on which a chain leads to a free cluster takes no writes: the
//! free cluster could be given to another file, and then both would use it.

use crate::support;

use fs_core::layers::VolumeAPI;
use fs_fat32::write::WriteVolume;
use fs_fat32::{Error, FatKind};
use support::{image, Disk, Layout};

const KINDS: [FatKind; 3] = [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32];

fn end_mark(kind: FatKind) -> u32 {
    match kind {
        FatKind::Fat12 => 0xFFF,
        FatKind::Fat16 => 0xFFFF,
        FatKind::Fat32 => 0x0FFF_FFFF,
    }
}

/// A volume with `/SUB`, its one cluster full of entries.
fn with_full_folder(kind: FatKind) -> (Disk, Layout, u32) {
    let (disk, layout) = image(kind);
    let mut volume = WriteVolume::mount(disk.clone()).unwrap();
    volume.mkdir("/SUB").unwrap();
    let first = volume.stat("/SUB").unwrap().first_cluster;
    let per_cluster = volume.boot().cluster_size() as usize / 32;
    for index in 0..per_cluster - 2 {
        volume.create_file(&format!("/SUB/S{index}")).unwrap();
    }
    volume.unmount().unwrap();
    (disk, layout, first)
}

#[test]
fn a_write_elsewhere_never_takes_a_cluster_a_folder_leads_to() {
    for kind in KINDS {
        let (disk, layout, first) = with_full_folder(kind);
        // The folder leads to the free cluster that is given out next.
        let next = {
            let mut volume = WriteVolume::mount(disk.snapshot()).unwrap();
            let file = volume.create_file("/NEXT").unwrap();
            volume.write(&file, 0, b"x").unwrap();
            volume.stat("/NEXT").unwrap().first_cluster
        };
        layout.set_entry(&disk, first as usize, next);
        let before = disk.snapshot();
        let Ok(mut volume) = WriteVolume::mount(disk.clone()) else {
            disk.assert_same(&before, "a refused mount");
            continue;
        };
        // What happens if it is mounted all the same.
        let file = volume.create_file("/VICTIM").unwrap();
        volume.write(&file, 0, &[0; 300]).unwrap();
        let _ = volume.create_file("/SUB/INTRUDER");
        let mut read = [1; 300];
        volume.read(&file, 0, &mut read).unwrap();
        assert!(read == [0; 300], "{kind:?}: another file's data changed");
        panic!("{kind:?}: the volume was mounted for writing");
    }
}

#[test]
fn the_refusal_says_why_and_a_sound_volume_is_not_refused() {
    for kind in KINDS {
        let (disk, layout, first) = with_full_folder(kind);
        WriteVolume::mount(disk.clone()).unwrap().unmount().unwrap();
        let last = layout.clusters + 1;
        // Forward to the last cluster, which is free, and from it back.
        layout.set_entry(&disk, first as usize, last as u32);
        let error = WriteVolume::mount(disk.clone()).err().expect("refused");
        assert!(matches!(error, Error::Dirty(_)), "{kind:?}: {error}");
        assert!(error.to_string().contains("free cluster"), "{error}");
        layout.set_entry(&disk, last, end_mark(kind));
        WriteVolume::mount(disk.clone()).unwrap().unmount().unwrap();
        layout.set_entry(&disk, last, first + 40);
        assert!(WriteVolume::mount(disk).is_err(), "{kind:?}: back");
    }
}

#[test]
fn a_write_elsewhere_never_takes_the_first_cluster_of_a_file() {
    for kind in KINDS {
        for path in ["/KEPT", "/SUB/KEPT"] {
            let (disk, layout) = image(kind);
            let mut volume = WriteVolume::mount(disk.clone()).unwrap();
            volume.mkdir("/SUB").unwrap();
            let file = volume.create_file(path).unwrap();
            volume.write(&file, 0, &[5; 300]).unwrap();
            let first = volume.stat(path).unwrap().first_cluster;
            volume.unmount().unwrap();
            layout.set_entry(&disk, first as usize, 0);
            let before = disk.snapshot();
            match WriteVolume::mount(disk.clone()) {
                Err(error) => {
                    assert!(error.to_string().contains("free cluster"), "{error}");
                    disk.assert_same(&before, "a refused mount");
                }
                Ok(mut volume) => {
                    // What happens if it is mounted all the same.
                    let victim = volume.create_file("/VICTIM").unwrap();
                    while volume.free_clusters() > 0 {
                        let end = volume.len(&victim).unwrap();
                        volume.write(&victim, end, &[7; 512]).unwrap();
                    }
                    let kept = volume.open(path).unwrap();
                    let mut read = [0; 300];
                    let _ = volume.read(&kept, 0, &mut read);
                    assert!(read == [5; 300], "{kind:?} {path}: its data is gone");
                    panic!("{kind:?} {path}: mounted for writing");
                }
            }
        }
    }
}

/// What is in a folder that cannot be read is not known to be safe.
#[test]
fn a_folder_that_cannot_be_read_refuses_writing() {
    for kind in KINDS {
        let (disk, layout, first) = with_full_folder(kind);
        // Its chain leads to itself, so it never ends.
        layout.set_entry(&disk, first as usize, first);
        assert!(WriteVolume::mount(disk).is_err(), "{kind:?}");
    }
}

/// Where writing is refused, the volume's health says why.
#[test]
fn health_says_why_writing_is_refused() {
    for kind in KINDS {
        let (sound, layout, first) = with_full_folder(kind);
        let mut volume = WriteVolume::mount(sound.clone()).unwrap();
        let file = volume.create_file("/KEPT").unwrap();
        volume.write(&file, 0, &[5; 300]).unwrap();
        let kept = volume.stat("/KEPT").unwrap().first_cluster;
        volume.unmount().unwrap();
        let state = if kind == FatKind::Fat32 { 65 } else { 37 };
        type Damage = fn(&Disk, &Layout, u32, u32, u64);
        let cases: [(&str, &str, Damage); 5] = [
            ("starts at a free cluster", "free", |d, l, _, kept, _| {
                l.set_entry(d, kept as usize, 0)
            }),
            ("leads to a free cluster", "free", |d, l, sub, _, _| {
                l.set_entry(d, sub as usize, l.clusters as u32 + 1)
            }),
            ("loops", "folder cannot be read", |d, l, sub, _, _| {
                l.set_entry(d, sub as usize, sub)
            }),
            ("marked dirty", "dirty", |d, _, _, _, at| d.patch(at, &[1])),
            ("records an error", "error", |d, _, _, _, at| {
                d.patch(at, &[2])
            }),
        ];
        for (what, says, damage) in cases {
            let disk = sound.snapshot();
            damage(&disk, &layout, first, kept, state);
            let refused = WriteVolume::mount(disk.clone()).is_err();
            let health = fs_fat32::Volume::open(disk).unwrap().health().unwrap();
            let said = health.findings.iter().any(|f| f.detail.contains(says));
            assert_eq!(said, refused, "{kind:?} {what}: {health:?}");
            assert!(refused || kind == FatKind::Fat12, "{kind:?} {what}");
        }
    }
}
