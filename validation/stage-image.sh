#!/usr/bin/env bash
# Loop mounts need a regular image on the guest disk, outside the share.
stage_image() {
    local source="$1" destination="$2"
    [ -f "$source" ] && [ ! -L "$source" ] || return 1
    cp --reflink=auto --sparse=always -- "$source" "$destination"
}
