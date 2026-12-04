//! Shared helpers for the write tests: a block device that counts what is
//! done to it over a volume kept on disk, never in memory, and small FAT
//! images built on it field by field.
#![allow(dead_code)]

pub mod check;

#[path = "../common/files.rs"]
mod files;

use fs_core::test_support::{FileVolume, CHUNK};
use fs_core::{BlockDevice, BlockRead, Error as CoreError, FileDevice, Result as CoreResult};
use fs_fat32::FatKind;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    reads: u64,
    writes: u64,
    flushes: u64,
    set_lens: u64,
    /// Reads still allowed before every read fails, for cancellation tests.
    read_budget: Option<u64>,
    /// Writes still allowed before every write fails.
    write_budget: Option<u64>,
    /// Reads that touch these bytes fail.
    bad_bytes: std::ops::Range<u64>,
    writable: bool,
    events: Vec<Event>,
}

/// What was done to a device, in order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Event {
    Write { offset: u64, length: usize },
    Flush,
}

struct Inner {
    // The device is declared first so it closes the file before the volume
    // removes it.
    device: FileDevice,
    volume: FileVolume,
    state: Mutex<State>,
}

/// A shared device over a sparse image file, removed when the last clone is
/// dropped. Clones see the same bytes and counters. The image is never held
/// in memory: tests read the structures they inspect, and compare whole
/// volumes through on-disk snapshots a mebibyte at a time.
#[derive(Clone)]
pub struct Disk(Arc<Inner>);

impl Disk {
    /// A volume of `len` bytes reading as zeros.
    pub fn zeroed(len: u64) -> Self {
        Self::from_volume(FileVolume::new("fat-disk", len))
    }

    /// A volume of `len` bytes, every one of them `fill`.
    pub fn filled(len: u64, fill: u8) -> Self {
        let disk = Self::zeroed(len);
        if fill != 0 {
            disk.fill(0, len, fill);
        }
        disk
    }

    /// Dirties all the regions a zero-offset format is expected to initialise.
    /// Dirties one free cluster after the FAT32 root to catch reads that
    /// advance one cluster too far. The rest starts sparse.
    pub fn dirty_format_metadata(
        len: u64,
        options: &fs_fat32::mkfs::FormatOptions,
        byte: u8,
    ) -> Self {
        assert_eq!(options.offset, 0);
        let layout = fs_fat32::mkfs::plan(len, options).unwrap();
        let data = u64::from(layout.first_data_sector) * u64::from(layout.bytes_per_sector);
        let root_and_guard = if layout.kind == FatKind::Fat32 {
            2 * layout.cluster_bytes()
        } else {
            0
        };
        let disk = Self::zeroed(len);
        if byte != 0 {
            disk.fill(0, data + root_and_guard, byte);
        }
        disk
    }

    fn from_volume(volume: FileVolume) -> Self {
        let device = FileDevice::open_rw(volume.path())
            .unwrap_or_else(|e| panic!("open {}: {e}", volume.path().display()));
        Self(Arc::new(Inner {
            device,
            volume,
            state: Mutex::new(State {
                writable: true,
                ..State::default()
            }),
        }))
    }

    /// The image file.
    pub fn path(&self) -> &Path {
        self.0.volume.path()
    }

    pub fn len(&self) -> u64 {
        self.0.volume.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.volume.is_empty()
    }

    /// The `len` bytes at `offset`: a structure, never the image.
    pub fn read(&self, offset: u64, len: usize) -> Vec<u8> {
        self.0.volume.read(offset, len)
    }

    /// The byte at `offset`.
    pub fn byte(&self, offset: u64) -> u8 {
        self.read(offset, 1)[0]
    }

    /// Sets the byte at `offset`, outside the device, as [`Disk::patch`].
    pub fn set_byte(&self, offset: u64, value: u8) {
        self.patch(offset, &[value]);
    }

    /// An independent copy on disk with fresh counters: the volume as it is
    /// now, to compare with later or to damage on its own.
    pub fn snapshot(&self) -> Disk {
        Self::from_volume(files::copy_of(self.path()))
    }

    /// A new volume holding the `len` bytes of this one from `offset`,
    /// copied a mebibyte at a time.
    pub fn copy_range(&self, offset: u64, len: u64) -> Disk {
        let copy = Disk::zeroed(len);
        copy.place(0, self, offset, len);
        copy
    }

    /// Copies `len` bytes of `from`, starting at `from_offset`, to `at` in
    /// this volume, a mebibyte at a time.
    pub fn place(&self, at: u64, from: &Disk, from_offset: u64, len: u64) {
        let mut done = 0u64;
        while done < len {
            let want = (CHUNK as u64).min(len - done);
            let chunk = from.read(from_offset + done, want as usize);
            self.patch(at + done, &chunk);
            done += want;
        }
    }

    /// Sets `len` bytes from `offset` to `byte`, a mebibyte at a time.
    pub fn fill(&self, offset: u64, len: u64, byte: u8) {
        let chunk = vec![byte; CHUNK.min(len as usize)];
        let mut done = 0u64;
        while done < len {
            let want = (CHUNK as u64).min(len - done) as usize;
            self.patch(offset + done, &chunk[..want]);
            done += want as u64;
        }
    }

    /// Whether every one of the `len` bytes from `offset` is `byte`, read a
    /// mebibyte at a time.
    pub fn all(&self, offset: u64, len: u64, byte: u8) -> bool {
        let mut done = 0u64;
        while done < len {
            let want = (CHUNK as u64).min(len - done) as usize;
            if self.read(offset + done, want).iter().any(|b| *b != byte) {
                return false;
            }
            done += want as u64;
        }
        true
    }

    /// Every `unit`-sized piece, by index, in which the two volumes differ.
    pub fn differences(&self, other: &Disk, unit: usize) -> Vec<u64> {
        self.0.volume.differences(&other.0.volume, unit)
    }

    /// Whether the two volumes hold exactly the same bytes.
    pub fn same_as(&self, other: &Disk) -> bool {
        self.len() == other.len() && self.0.volume.same_as(&other.0.volume)
    }

    /// Panics, naming the first sectors that differ, unless the two volumes
    /// hold exactly the same bytes.
    #[track_caller]
    pub fn assert_same(&self, other: &Disk, what: &str) {
        assert_eq!(self.len(), other.len(), "{what}: the lengths differ");
        let sectors = self.differences(other, 512);
        assert!(
            sectors.is_empty(),
            "{what}: {} sector(s) differ, first {:?}",
            sectors.len(),
            &sectors[..sectors.len().min(16)]
        );
    }

    pub fn reads(&self) -> u64 {
        self.state().reads
    }

    pub fn writes(&self) -> u64 {
        self.state().writes
    }

    pub fn flushes(&self) -> u64 {
        self.state().flushes
    }

    pub fn set_lens(&self) -> u64 {
        self.state().set_lens
    }

    /// Every attempt to change the device, counted whether or not it worked.
    pub fn mutations(&self) -> u64 {
        let state = self.state();
        state.writes + state.flushes + state.set_lens
    }

    pub fn events(&self) -> Vec<Event> {
        self.state().events.clone()
    }

    pub fn clear_events(&self) {
        self.state().events.clear();
    }

    pub fn fail_writes_after(&self, writes: u64) {
        self.state().write_budget = Some(writes);
    }

    pub fn fail_reads_after(&self, reads: u64) {
        self.state().read_budget = Some(reads);
    }

    /// Makes every read that touches `bytes` fail.
    pub fn fail_reads_of(&self, bytes: std::ops::Range<u64>) {
        self.state().bad_bytes = bytes;
    }

    pub fn set_writable(&self, writable: bool) {
        self.state().writable = writable;
    }

    /// Writes `data` at `offset` outside the device: damage, a planted
    /// record. Counted as nothing.
    pub fn patch(&self, offset: u64, data: &[u8]) {
        self.0.volume.write(offset, data);
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.state.lock().unwrap()
    }

    fn bounds(&self, offset: u64, len: usize) -> CoreResult<()> {
        let size = self.len();
        offset
            .checked_add(len as u64)
            .filter(|end| *end <= size)
            .map(|_| ())
            .ok_or(CoreError::OutOfBounds {
                offset,
                len: len as u64,
                size,
            })
    }
}

impl BlockRead for Disk {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> CoreResult<()> {
        let mut state = self.state();
        state.reads += 1;
        if let Some(budget) = state.read_budget.as_mut() {
            if *budget == 0 {
                return Err(CoreError::Custom("read refused".into()));
            }
            *budget -= 1;
        }
        let bad = &state.bad_bytes;
        if offset < bad.end && bad.start < offset + buf.len() as u64 {
            return Err(CoreError::Custom("read refused".into()));
        }
        self.bounds(offset, buf.len())?;
        self.0.device.read_at(offset, buf)
    }

    fn size_bytes(&self) -> u64 {
        self.len()
    }
}

impl BlockDevice for Disk {
    fn write_at(&self, offset: u64, buf: &[u8]) -> CoreResult<()> {
        let mut state = self.state();
        state.writes += 1;
        if !state.writable {
            return Err(CoreError::ReadOnly);
        }
        if let Some(budget) = state.write_budget.as_mut() {
            if *budget == 0 {
                return Err(CoreError::Custom("write refused".into()));
            }
            *budget -= 1;
        }
        state.events.push(Event::Write {
            offset,
            length: buf.len(),
        });
        self.bounds(offset, buf.len())?;
        self.0.device.write_at(offset, buf)
    }

    fn flush(&self) -> CoreResult<()> {
        // The bytes are already in the file; every reader of it sees them.
        let mut state = self.state();
        state.flushes += 1;
        state.events.push(Event::Flush);
        Ok(())
    }

    fn is_writable(&self) -> bool {
        self.state().writable
    }

    fn set_len(&self, _new_len: u64) -> CoreResult<()> {
        self.state().set_lens += 1;
        Err(CoreError::ReadOnly)
    }
}

/// Where the parts of a built image are.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub kind: FatKind,
    pub sector: usize,
    pub reserved: usize,
    pub fat_sectors: usize,
    pub fats: usize,
    pub root_sectors: usize,
    pub total_sectors: usize,
    pub clusters: usize,
}

impl Layout {
    pub fn fat_offset(&self, copy: usize) -> usize {
        (self.reserved + copy * self.fat_sectors) * self.sector
    }

    pub fn root_offset(&self) -> usize {
        (self.reserved + self.fats * self.fat_sectors) * self.sector
    }

    pub fn data_offset(&self) -> usize {
        self.root_offset() + self.root_sectors * self.sector
    }

    pub fn cluster_offset(&self, cluster: usize) -> usize {
        self.data_offset() + (cluster - 2) * self.sector
    }
}

/// A small valid image of the given variant with one sector per cluster and an
/// empty root directory, on disk.
pub fn image(kind: FatKind) -> (Disk, Layout) {
    let (total, fat_sectors, root_entries, reserved) = match kind {
        FatKind::Fat12 => (4000usize, 12usize, 224usize, 1usize),
        FatKind::Fat16 => (20_000, 80, 512, 1),
        FatKind::Fat32 => (70_000, 560, 0, 32),
    };
    let sector = 512;
    let fats = 2;
    let root_sectors = root_entries * 32 / sector;
    let clusters = total - reserved - fats * fat_sectors - root_sectors;
    let layout = Layout {
        kind,
        sector,
        reserved,
        fat_sectors,
        fats,
        root_sectors,
        total_sectors: total,
        clusters,
    };
    let disk = Disk::zeroed((total * sector) as u64);
    let mut boot = vec![0u8; sector];
    boot[0..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    boot[3..11].copy_from_slice(b"TESTFAT ");
    boot[11..13].copy_from_slice(&(sector as u16).to_le_bytes());
    boot[13] = 1;
    boot[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
    boot[16] = fats as u8;
    boot[17..19].copy_from_slice(&(root_entries as u16).to_le_bytes());
    boot[21] = 0xF8;
    match kind {
        FatKind::Fat32 => {
            boot[32..36].copy_from_slice(&(total as u32).to_le_bytes());
            boot[36..40].copy_from_slice(&(fat_sectors as u32).to_le_bytes());
            boot[44..48].copy_from_slice(&2u32.to_le_bytes());
            boot[48..50].copy_from_slice(&1u16.to_le_bytes());
            boot[50..52].copy_from_slice(&6u16.to_le_bytes());
            boot[66] = 0x29;
            boot[67..71].copy_from_slice(&0x1234_5678u32.to_le_bytes());
            boot[71..82].copy_from_slice(b"NO NAME    ");
            boot[82..90].copy_from_slice(b"FAT32   ");
        }
        _ => {
            boot[19..21].copy_from_slice(&(total as u16).to_le_bytes());
            boot[22..24].copy_from_slice(&(fat_sectors as u16).to_le_bytes());
            boot[38] = 0x29;
            boot[39..43].copy_from_slice(&0x1234_5678u32.to_le_bytes());
            boot[43..54].copy_from_slice(b"NO NAME    ");
            boot[54..62].copy_from_slice(if kind == FatKind::Fat12 {
                b"FAT12   "
            } else {
                b"FAT16   "
            });
        }
    }
    boot[510..512].copy_from_slice(&[0x55, 0xAA]);
    disk.patch(0, &boot);
    let head: &[u8] = match kind {
        FatKind::Fat12 => &[0xF8, 0xFF, 0xFF],
        FatKind::Fat16 => &[0xF8, 0xFF, 0xFF, 0xFF],
        FatKind::Fat32 => &[
            0xF8, 0xFF, 0xFF, 0x0F, 0xFF, 0xFF, 0xFF, 0x0F, 0xFF, 0xFF, 0xFF, 0x0F,
        ],
    };
    for copy in 0..fats {
        disk.patch(layout.fat_offset(copy) as u64, head);
    }
    (disk, layout)
}

impl Layout {
    /// Sets one FAT entry in every copy of an image.
    pub fn set_entry(&self, disk: &Disk, cluster: usize, value: u32) {
        for copy in 0..self.fats {
            let base = self.fat_offset(copy);
            match self.kind {
                FatKind::Fat12 => {
                    let at = (base + cluster * 3 / 2) as u64;
                    let old = disk.read(at, 2);
                    let word = u16::from_le_bytes([old[0], old[1]]);
                    let word = if cluster.is_multiple_of(2) {
                        (word & 0xF000) | value as u16
                    } else {
                        (word & 0x000F) | ((value as u16) << 4)
                    };
                    disk.patch(at, &word.to_le_bytes());
                }
                FatKind::Fat16 => {
                    let at = base + cluster * 2;
                    disk.patch(at as u64, &(value as u16).to_le_bytes());
                }
                FatKind::Fat32 => {
                    let at = base + cluster * 4;
                    disk.patch(at as u64, &value.to_le_bytes());
                }
            }
        }
    }

    /// Writes a file of contiguous clusters into root directory slot `slot`.
    pub fn add_root_file(
        &self,
        disk: &Disk,
        slot: usize,
        name: &[u8; 11],
        first_cluster: usize,
        content: &[u8],
    ) {
        let root = match self.kind {
            FatKind::Fat32 => self.cluster_offset(2),
            _ => self.root_offset(),
        };
        let mut entry = [0u8; 32];
        entry[..11].copy_from_slice(name);
        entry[11] = 0x20;
        entry[20..22].copy_from_slice(&((first_cluster >> 16) as u16).to_le_bytes());
        entry[26..28].copy_from_slice(&(first_cluster as u16).to_le_bytes());
        entry[28..32].copy_from_slice(&(content.len() as u32).to_le_bytes());
        disk.patch((root + slot * 32) as u64, &entry);
        let clusters = content.len().div_ceil(self.sector).max(1);
        let end = match self.kind {
            FatKind::Fat12 => 0xFFF,
            FatKind::Fat16 => 0xFFFF,
            FatKind::Fat32 => 0x0FFF_FFFF,
        };
        for index in 0..clusters {
            let cluster = first_cluster + index;
            let next = if index + 1 == clusters {
                end
            } else {
                cluster as u32 + 1
            };
            self.set_entry(disk, cluster, next);
        }
        disk.patch(self.cluster_offset(first_cluster) as u64, content);
    }
}

/// A deterministic byte pattern.
pub fn pattern(length: usize, seed: u8) -> Vec<u8> {
    (0..length)
        .map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// A named way of damaging an image.
pub type Damage = Box<dyn Fn(&Disk)>;
