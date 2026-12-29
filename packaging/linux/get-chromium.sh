#!/bin/bash
# Gets the Chromium that Sharkord runs on, once: a new version of the app needs
# it again only when it says so. Not for Arch, the package `cef` is there.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

version=@VERSION@
archive=@ARCHIVE@
sum=@SHA256@
marker=chromium-$version

if [ -f "$marker" ]; then
  echo "Chromium $version is here"
  exit 0
fi

work=$(mktemp -d -p .)
trap 'rm -rf "$work"' EXIT

echo "Downloading Chromium $version, about 320 MB"
curl --fail --location --retry 5 --progress-bar -o "$work/archive" \
  "https://cef-builds.spotifycdn.com/${archive//+/%2B}.tar.bz2"
echo "$sum  $work/archive" | sha256sum --check --status || { echo "the download is broken" >&2; exit 1; }
tar -xjf "$work/archive" -C "$work"

files=$work/$archive
# most of its gigabyte is only for looking for errors in it
strip --strip-unneeded "$files"/Release/*.so* 2>/dev/null || true
cp -r "$files"/Resources/* "$files"/Release/{libcef.so,libvk_swiftshader.so,libvulkan.so.1,v8_context_snapshot.bin,vk_swiftshader_icd.json,chrome-sandbox} .
touch "$marker"
echo "Done, start ./sharkord"
