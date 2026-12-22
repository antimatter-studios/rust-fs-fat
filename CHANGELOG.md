# Changelog

Changes not yet released are fragments in [`changelog.d/`](changelog.d/), one per
pull request; a release gathers them into a section here.

## [Unreleased]

## [0.2.1] — 2026-12-17

### Fixed

- The crate publishes to crates.io: the `publish` job drops the test-only dev-dependencies and `[patch.crates-io]` block that a publish does not carry, as `publish-dry-run` already does, so `cargo publish` no longer resolves the tests' `test-support` requirement against the registry, and passes `--allow-dirty` because that drop and the lockfile it resolves leave the tree it publishes from dirty; the job fetches the published `.crate` from crates.io so its build-provenance attestation is created for it, including on a rerun for an already-published version (#71).

## [0.2.0] — 2026-12-17

### Added

- `fs.fat` ships for Windows as well: a `windows-x86_64.zip` and a
  `windows-arm64.zip` beside the tarball, statically linked, with `fs.fat`
  and `rust-fs-fat` answering `--help` and `--version` from the zip. CI
  builds and tests both zips on Windows before a release is tagged.

## [0.1.0] — 2026-12-10

### Added

- The `rust-fs-fat` command-line tool, behind the `cli` feature, with one tool, `fs.fat`, that only reads: `info`, `ls`, `stat`, `cat`, `export`, `scan`, `chain` and `fat` work on a FAT12, FAT16 or FAT32 image or device without mounting it.
- `fs.fat IMAGE info` reports the boot sector and variant of a volume whose boot sector is damaged, and where a backup copy is; `--boot-sector SECTOR` makes the other verbs read the volume through that copy.
- `fs.fat IMAGE scan` dumps a directory's forensic records, deleted entries and records past the end marker included, with their raw bytes and their place on disk.
- A release tarball with the multi-call binary, `fs.fat`, man pages and shell completions, built by `rust-fs-core`'s package script.

- The walk of a deleted file's entry now guesses its clusters as the next free clusters from its first cluster onward, skipping clusters live files use, so a file written around a live one is recovered byte for byte. The walk is partial (`WalkEnd::OutOfRange`) when the free clusters run out at the end of the volume. `FatAdapter::with_deleted_guess(DeletedGuess::Contiguous)` keeps the plain run from the first cluster for comparison. Known limit: a free cluster that another, also deleted, file used since is taken as this file's.

- `mkfs::format` and `mkfs::format_path` format FAT12, FAT16 and FAT32 volumes of a given size, choosing the variant from the size and the standard cluster-count thresholds, and refusing sizes and parameters that cannot form the requested variant.
- `timestamp::FatTimestamp` converts FAT dates and times.

- A single plausible entry in a cluster that nothing points to, with every other slot empty and no `.` and `..`, is reported as a salvage candidate with `FatDetail::lone_entry` set: the weakest evidence the driver reports (`Integrity::Unchecked`, `FoundBy::Content`). One entry among other non-empty bytes is still not reported. Scans stay resumable over any range.

- A directory cluster that nothing points to and that has no `.` and `..` entries is recognised by its content (a run of plausible directory entries), and its entries are reported as salvage candidates with `FatDetail::found_by` set to `FoundBy::Content` and `Integrity::Unchecked`. File data that merely resembles one entry is not reported. Each cluster is judged on its own bytes, so scans stay resumable over any range.
- `FatDetail::found_by` says how the directory cluster holding a candidate was recognised: `Tree`, `DotEntries` or `Content`.

- `fs_fat32::Volume` implements the three shared API layers of `rust-fs-core` 0.5 (`fs_core::layers`): `VolumeAPI` and `OpenVolume` (`probe`, `open`, `open_for_salvage`, geometry, boot sector and its FAT32 backup, support, health), `PrimitiveAPI` with the salvage verbs (`structures`, and `FatAdapter`: `find_candidates`, `walk_extents`, `rebuild_tree`, `report_damage`, `read_extent`, `cluster_layout`) and `FileAPI` (`root`, `read_dir`, `metadata`, `read_at`, `lookup`, `copy_to`).
- A FAT volume whose primary boot sector is lost opens for salvage through its FAT32 backup boot sector, and an image shorter than its boot sector declares opens as far as it goes.
- `Volume::fat_entry_raw`, `fat_value` and `chain_candidates` are methods of the volume itself.

- `WriteVolume` creates, writes, truncates, renames and removes files and directories on FAT12, FAT16 and FAT32 (`create_file`, `mkdir`, `write`, `truncate`, `rename`, `unlink`, `rmdir`, with `read_dir`, `stat`, `open`, `read` and `len`).
- Short names get the generated `~N` tail where needed, long names carry the checksum and sequence, FAT12 packed entries are updated across sector boundaries, every FAT copy and the FAT32 FSInfo hints are kept current, and a full volume or full fixed root directory is refused with nothing changed.
- `FileHandle` is tied to its volume and to the directory entry it opened, so it cannot reach a recycled slot.

- `write::WriteVolume` mounts a FAT12, FAT16 or FAT32 volume for writing through an explicit constructor that needs a writable `fs_core::BlockDevice`. It refuses a volume marked dirty, marks the volume dirty before its first change, and clears the mark on a clean close. Every write is bounded to the volume.
- `write::RawWriteVolume` is a separate, explicit low-level byte-writing capability that is not a mount.
- The read-only constructors still never write, which a new contract test checks on every read path, including errors and failing reads.

### Deprecated

- `volume::VolumeAPI`, `primitives::PrimitiveAPI` and `file::FileAPI` are superseded by the shared traits. They keep working for one release and are removed in the next.

### Fixed

- FAT validation keeps a bounded diagnostic excerpt from fsck.fat, even for heavily damaged images.

- A FAT32 volume whose root directory has a damaged cluster chain is read as far as the chain goes, and its health says what is damaged. A folder whose chain leads to a free cluster, as a stopped save can leave it, is listed too, without entries from the free cluster; `Volume::directory_damage` says so, and so does the volume's health. Nothing is written to such a volume.
- `fs.fat` warns on stderr when a directory it lists has a broken cluster chain.

- A save that stops while a file or folder grows or shrinks no longer leaves its cluster chain leading to a free cluster. New clusters are complete in every copy of the table before anything links to them, and clusters are unlinked before they are freed.

- A volume's health says why nothing may be written to it: a file or folder starts at a free cluster, a folder cannot be read, or the boot sector marks the volume dirty or records an error. It said the volume was clean.

- **`mkfs::format_path` refuses a target that is in use** before anything is written or the file is grown: mounted under any name, attached to a loop device over the same bytes, held by the kernel (swap, LVM, RAID), or locked. A disk nothing can be found out about is refused too.
- On Windows, and on a Unix that is not Linux or macOS, whether a disk or a volume is in use is not checked: it is formatted as before.
- A new image file is given its size only after it is claimed.
- A new image file that cannot be claimed is removed only if its name still belongs to the file that was made; if the name was swapped for another file, that file is left alone and the error says so. Where that cannot be told (not Unix) the empty file is left, and the error says so.
- A new image is no longer made through a symbolic link that leads nowhere: `format_path` stops with "PATH is a symbolic link to a file that is not there, and a new image is not made through a link: remove the link, or name the file itself", and leaves the link and the name it points to as they were. Before, it made the file the link named.
- When a disk or a volume could not be checked, `format_path` says so on stderr (`mkfs.fat: PATH: note: this system cannot say whether a disk is in use, so it was not checked`), once, before it formats. An image that took no lock gets no such line.

- **A write no longer destroys another file on a volume where a file or folder starts at or leads to a free cluster.** The free cluster could be given to a new file, and a later change to the damaged file or folder then overwrote it. Such a volume, or one with a folder that cannot be read, is refused for writing (`Error::Dirty`) until it is repaired, and can still be read.

- A change that is refused (no room, a bad name, a name that exists) no longer marks the volume dirty. The mark is written just before the first real write.
- A new name no longer brings back old entries after the end marker of a folder, and is no longer written after the marker, where no reader looks.
- Moving a folder whose start cluster is not valid no longer stops halfway with the folder under both names.
- Moving a folder that has lost its `..` entry is refused. It changed the start cluster of the file in that place.
- Removing or shortening a file whose cluster chain loops frees each cluster once. The free count was far too high after it, and a shortened file lost a cluster it still used.
- Shortening a damaged file to more than its clusters hold is refused.
- Removing a file that leads to a cluster marked bad no longer makes that cluster free.
- **A change to a file or folder no longer harms another one that uses the same clusters.** Writing, shortening or removing such a file or folder is refused, as is any change inside such a folder; the file can still be renamed, and everything else on the volume still takes changes.
- `format_path` that refuses its options no longer makes a new file or grows an old one first.
- A device whose blocks are larger than the sectors asked for keeps its old volume: the format is refused before it writes. With sectors as large as the blocks, the format now works.
- A cluster that one copy of the table calls free and another copy does not is no longer given to a new file, so a file the damaged copy has lost can still be recovered.
- A file or folder with a cluster that the copies of the table do not agree on is not changed, because the end of its chain may belong to another file. It can still be read and renamed. On a volume where one whole copy is blank or very old, this stops changes to every file and folder that copy does not know, until the volume is repaired.
- A copy of the table that cannot be read does not stop a volume from being opened for writing. At most three copies are compared with the first.
- Opening or checking a volume whose folders share one long cluster chain no longer reads that chain once for each folder.
- After `write_fat_entry`, what is refused and the free count follow the entries as they now are.
- A new long name that crosses two clusters of a folder shows no old entries if the write stops halfway.
- A file that another copy of the table leads into is not changed either: it may hold the rest of the file that leads to it.
- Removing a file whose first cluster was already freed on its own gives that cluster back to the free count at once.

- A short 8.3 name with accented or other non-ASCII letters is shown with its characters (code page 437, as Windows and the Linux `codepage=437` mount option read it) instead of replacement characters.

- A FAT volume whose boot sector has lost its `0x55 0xAA` signature but whose BPB is intact opens for reading, as it does for `fsck.fat` and the Linux kernel, instead of being refused; `BootSector::signature_ok`, `BootSector::warnings()` and `Volume::warnings()` report the missing signature, and `fs.fat info` shows it while the read verbs print a warning on stderr and exit 0.
- Mounting such a volume for writing is refused with an error that names the signature and how to repair it, and the formatter writes the signature in every boot sector, the FAT32 backup included.

- A short name stored with the Windows NT lower-case flags is listed in lower case, as Windows, Linux and mtools show it, instead of in upper case.

- Independent reader validation now includes formatter-built FAT12, FAT16 and FAT32 volumes inside an MBR partition at a 1 MiB source offset.

- A short name stored with the Windows NT lower-case flags is listed in lower case, as Windows, Linux and mtools show it, instead of in upper case.
