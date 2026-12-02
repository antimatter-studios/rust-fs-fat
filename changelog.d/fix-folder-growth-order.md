### Fixed
- A save that stops while a file or folder grows or shrinks no longer leaves its cluster chain leading to a free cluster. New clusters are complete in every copy of the table before anything links to them, and clusters are unlinked before they are freed.
