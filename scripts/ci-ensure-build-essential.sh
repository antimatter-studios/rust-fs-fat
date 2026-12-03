#!/usr/bin/env bash
# Install the compiler package on Debian-based Linux runners that lack it.
set -euo pipefail

# Query the local dpkg database before contacting apt so a ready runner
# never downloads package indexes.
package_installed() {
    local status
    status="$(dpkg-query -W -f='${db:Status-Status}' "$1" 2>/dev/null)" &&
        [[ "$status" == installed ]]
}

if package_installed build-essential ||
    { package_installed gcc && package_installed g++ && package_installed make &&
      package_installed libc6-dev; }; then
    exit 0
fi

sudo apt-get update
sudo apt-get install -y build-essential
