#!/bin/bash
# Builds what is published for Linux into out/: the package for Arch, and an
# archive of the app for other systems. Chromium is in neither, it is ten times
# the size: on Arch it is the package `cef`, elsewhere the script in the archive
# gets it once.
# Needs rust, cmake, ninja, the headers of GTK 4, makepkg, and `npm ci` in ui/.
set -euo pipefail
cd "$(dirname "$0")/.."

export CEF_PATH=${CEF_PATH:-$HOME/.cache/cef}
scripts/chromium.sh
release=target/release
stage=out/sharkord

(cd app && ../ui/node_modules/.bin/tauri build --no-bundle)

rm -rf "$stage"
mkdir -p "$stage"
cp "$release/sharkord" "$stage/"
# the same Chromium as for the build
chromium=$(sed -n 's/^version=//p' scripts/chromium.sh)
archive=$(sed -n 's/^archive=//p' scripts/chromium.sh)
sum=$(sed -n 's/^sha256=//p' scripts/chromium.sh)
sed "s|@VERSION@|$chromium|; s|@ARCHIVE@|$archive|; s|@SHA256@|$sum|" packaging/linux/get-chromium.sh > "$stage/get-chromium.sh"
chmod 755 "$stage/get-chromium.sh"
cp app/icons/128x128.png "$stage/sharkord.png"
cp packaging/linux/sharkord.desktop "$stage/"

archive=Sharkord-linux-portable-x64.tar.gz
tar -C out --owner=0 --group=0 -czf "out/$archive" sharkord
rm -r "$stage"

version=$(sed -n 's/.*"version": "\(.*\)".*/\1/p' app/tauri.conf.json)
sum=$(sha256sum "out/$archive" | cut -d' ' -f1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
home=${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-ventordimi/sharkord-client-desktop}
sed "s|@VERSION@|$version|; s|@SHA256@|$sum|; s|@HOME@|$home|; s|@CHROMIUM@|${chromium%%.*}|" packaging/linux/PKGBUILD > "$work/PKGBUILD"
cp "out/$archive" "$work/"

# makepkg does not work for root, as which containers run. what the package
# depends on is only looked for when it is installed
as_user=()
if [ "$(id -u)" = 0 ]; then
  chown -R nobody "$work"
  as_user=(setpriv --reuid nobody --clear-groups)
fi
(cd "$work" && "${as_user[@]}" env HOME="$work" PKGEXT=.pkg.tar.zst makepkg --nodeps)
cp "$work"/*.pkg.tar.zst out/
ls -l out
