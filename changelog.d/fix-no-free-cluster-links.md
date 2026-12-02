### Fixed
- **A write no longer destroys another file on a volume where a cluster chain leads to a free cluster.** The free cluster could be given to a new file, and a later change to the damaged file or folder then overwrote it. Such a volume is refused for writing (`Error::Dirty`) until it is repaired, and can still be read.
