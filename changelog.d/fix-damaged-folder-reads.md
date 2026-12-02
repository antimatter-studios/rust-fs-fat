### Fixed
- A FAT32 volume whose root directory has a damaged cluster chain is read as far as the chain goes, and its health says what is damaged. A folder whose chain leads to a free cluster, as a stopped save can leave it, is listed too, without entries from the free cluster; `Volume::directory_damage` says so, and so does the volume's health. Nothing is written to such a volume.
- `fs.fat` warns on stderr when a directory it lists has a broken cluster chain.
