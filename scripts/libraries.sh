#!/bin/bash
# Tells the name of the cache for the compiled libraries: `libraries.sh name`.
# A new version of the app alone needs no other libraries. There is one set for
# each system, LIBRARIES names it.
set -euo pipefail
cd "$(dirname "$0")/.."

sum=$(sed '/^name = "sharkord/{n;d}' Cargo.lock | cat - Cargo.toml .cargo/config.toml scripts/libraries.sh | sha256sum | cut -c1-16)
echo "name=libraries-${LIBRARIES:-windows}-$sum" >> "$GITHUB_OUTPUT"
