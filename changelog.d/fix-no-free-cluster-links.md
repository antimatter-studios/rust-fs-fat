### Fixed
- **A write no longer destroys another file on a volume where a file or folder starts at or leads to a free cluster.** The free cluster could be given to a new file, and a later change to the damaged file or folder then overwrote it. Such a volume, or one with a folder that cannot be read, is refused for writing (`Error::Dirty`) until it is repaired, and can still be read.
