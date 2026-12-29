#!/bin/bash
# Builds what is published into out/: the installer and the portable version.
# Needs rust with x86_64-pc-windows-gnu, mingw-w64, lld, nsis, zip, and `npm ci` in ui/.
set -euo pipefail
cd "$(dirname "$0")/.."

target=x86_64-pc-windows-gnu
release=target/$target/release

# this gcc takes another linker without a word if it does not find lld next to its own
linker=$(x86_64-w64-mingw32-gcc -fuse-ld=lld -Wl,--version 2>&1 || true)
if [[ $linker != *LLD* ]]; then
  echo 'gcc does not use lld: ln -s "$(command -v ld.lld)" /usr/bin/x86_64-w64-mingw32-ld.lld' >&2
  exit 1
fi

rm -rf out "$release/bundle"
(cd app && ../ui/node_modules/.bin/tauri build --target $target --bundles nsis)

# a 64-bit program has no use for these, they are the thread locals that a broken linker
# moves, see .cargo/config.toml
x86_64-w64-mingw32-objdump -p "$release/sharkord.exe" > "$release/headers.txt"
if grep -q HIGHLOW "$release/headers.txt"; then
  echo "sharkord.exe would crash at the start: its thread locals are relocated" >&2
  exit 1
fi

mkdir -p out/Sharkord
scripts/keep-installed.sh "$release"
cp "$release/nsis/x64/nsis-output.exe" out/Sharkord-setup-x64.exe
cp "$release/sharkord.exe" "$release/WebView2Loader.dll" out/Sharkord/
# with this file next to it the app keeps everything in data/, see app/src/paths.rs
printf 'Пока этот файл лежит рядом с sharkord.exe, все данные хранятся в папке data.\r\n' > out/Sharkord/portable
(cd out && zip -qr Sharkord-portable-x64.zip Sharkord && rm -r Sharkord)
ls -l out
