### Fixed
- A change that is refused (no room, a bad name, a name that exists) no longer marks the volume dirty. The mark is written just before the first real write.
- A new name no longer brings back old entries after the end marker of a folder, and is no longer written after the marker, where no reader looks.
- Moving a folder whose start cluster is not valid no longer stops halfway with the folder under both names.
- Moving a folder that has lost its `..` entry is refused. It changed the start cluster of the file in that place.
- Removing or shortening a file whose cluster chain loops frees each cluster once. The free count was far too high after it, and a shortened file lost a cluster it still used.
- Shortening a damaged file to more than its clusters hold is refused.
- Removing a file that leads to a cluster marked bad no longer makes that cluster free.
