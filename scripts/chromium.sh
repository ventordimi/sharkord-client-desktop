#!/bin/bash
# Puts the Chromium for Linux where the build looks for it. The build would
# also download it, but in one go and without a time limit, so a connection
# that stalls hangs it.
set -euo pipefail
cd "$(dirname "$0")/.."

# both belong to the version of `cef-dll-sys` in Cargo.lock
version=156.0.30
archive=cef_binary_156.0.30+g6028375+chromium-156.0.8078.96_linux64_minimal
sha1=0b4c2189e3b93033bbef13add1a86f66849c1e62
sha256=356db99d653698aa9ba78b22965032b4fa5b23ba079ffdbaa5d28a8530f04011

folder=${CEF_PATH:-$HOME/.cache/cef}/$version
target=$folder/cef_linux_x86_64

if ! grep -q "^version = \"[0-9.]*+$version\"" Cargo.lock; then
  echo "Cargo.lock wants another Chromium than $version, the build gets it itself"
  exit 0
fi

if [ -f "$target/archive.json" ]; then
  echo "Chromium $version is here"
  exit 0
fi

file=$(mktemp)
work=$(mktemp -d)
trap 'rm -rf "$file" "$work"' EXIT

# goes on where it stopped, and does not wait on a connection that is dead
get() {
  for try in 1 2 3 4 5; do
    curl -sS --fail --location --connect-timeout 20 --speed-limit 10000 --speed-time 60 \
      --continue-at - "$@" && return
    sleep 5
  done

  return 1
}

is_whole() {
  echo "$sha256  $file" | sha256sum --check --status
}

from_origin() {
  : > "$file"
  get -o "$file" "https://cef-builds.spotifycdn.com/${archive//+/%2B}.tar.bz2" && is_whole
}

if from_origin; then
  echo "Chromium $version from its origin"
else
  echo "no Chromium $version" >&2
  exit 1
fi

# laid out as `download-cef` does it, archive.json tells the build that it is whole
tar -xjf "$file" -C "$work"
source=$work/$archive
mv "$source"/Resources/* "$source"/{CMakeLists.txt,CREDITS.html,cmake,include,libcef_dll} "$source/Release/"
printf '{\n  "type": "minimal",\n  "name": "%s.tar.bz2",\n  "sha1": "%s"\n}' "$archive" "$sha1" > "$source/Release/archive.json"
# as old as can be, or the kept libraries are built anew because of it
find "$source/Release" -exec touch -h -d 2020-01-01 {} +
mkdir -p "$folder"
rm -rf "$target"
mv "$source/Release" "$target"
