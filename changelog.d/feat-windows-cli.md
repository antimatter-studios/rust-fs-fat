### Added

- `fs.fat` ships for Windows as well: a `windows-x86_64.zip` and a
  `windows-arm64.zip` beside the tarball, statically linked, with `fs.fat`
  and `rust-fs-fat` answering `--help` and `--version` from the zip. CI
  builds and tests both zips on Windows before a release is tagged.
