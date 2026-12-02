### Fixed

- **`mkfs::format_path` refuses a target that is in use** before anything is written or the file is grown: mounted under any name, attached to a loop device over the same bytes, held by the kernel (swap, LVM, RAID), or locked. A disk nothing can be found out about is refused too.
