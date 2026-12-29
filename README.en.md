# Sharkord client desktop

[Русский](README.md) · English

A [Sharkord](https://github.com/Sharkord/sharkord) client for Windows 10, 11 and Linux: all your servers
in one window. Rust and Tauri 3, no Electron. The Android version is
[sharkord-client-mobile](https://github.com/ventordimi/sharkord-client-mobile).

## Features

- **Screen sharing on Windows** without the yellow border, with the sound of the chosen program or of
  everything except Sharkord itself.
- **Direct messages** of all servers in one list. Accounts of one person can be linked.
- **Global hotkeys**, push-to-talk included.
- **Notifications** in the theme of the app, with a reply field right in the card.
- **Noise suppression** that removes other voices too (DPDFNet).
- **Signs in again by itself** after a restart of the server. The password is not stored.
- **A SOCKS5 proxy for each server**, voice included.
- **Plugins** and themes of Sharkord work on all servers at once.
- **Transfer** of servers and settings to a phone and back: by QR code or an encrypted file.

## Installation

The files are in the [releases](https://github.com/ventordimi/sharkord-client-desktop/releases).

- **Windows:** `Sharkord-setup-x64.exe`, or `Sharkord-portable-x64.zip`, which keeps its data next to itself.
- **Arch Linux:** `sudo pacman -U sharkord-client-bin-*.pkg.tar.zst`
- **Other Linux:** unpack `Sharkord-linux-portable-x64.tar.gz` and run `./get-chromium.sh` once.

## Building

GitHub Actions builds every commit to `main`, a `v*` tag publishes a release. By hand on Ubuntu 24.04 with
Rust and Node 22, the tools to install are listed in `.github/workflows/build.yml`:

```bash
(cd ui && npm ci)
scripts/package.sh          # Windows
scripts/package-linux.sh    # Linux
```

Tests: `npm --prefix ui test`, then `cargo test --workspace`.

## License

[MIT](LICENSE). The parts taken from Sharkord are listed in [ui/vendor/README.md](ui/vendor/README.md).
