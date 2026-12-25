<p align="center">
  <img src="packaging/icon-256.png" width="160" alt="QR Data Exchange logo: a QR code with a padlock in one corner">
</p>

# QR Data Exchange

[![Rust](https://github.com/vaultecki/rust-qr-data-exchange/actions/workflows/rust.yml/badge.svg?branch=main)](https://github.com/vaultecki/rust-qr-data-exchange/actions/workflows/rust.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)

**Turn files into encrypted QR codes and back again. No network, no cloud, no account.**

Useful for:

- moving small files to or from an offline computer
- printing encrypted backups of keys, configs or notes
- sharing small files as password-protected images

Best for files up to a few dozen KB: each QR code holds about 2 KB of compressed data.
QR codes are read from image files; there is no built-in camera scanner.

This is the Rust version of [PyQrDataExchange](https://github.com/vaultecki/py-qr-data-exchange).
**Both are compatible:** QR codes created by one can be read by the other.

## What it looks like

**1. Choose files or a folder and a password**

<img src="docs/images/generate.png" width="560" alt="Generate QR tab with a password and a selected folder">

**2. Save the QR codes, then print or transfer them**

<img src="docs/images/qr-codes.png" width="420" alt="Result window showing the first of three QR codes">

**3. Load the images on the other side and restore the files**

<img src="docs/images/read.png" width="560" alt="Read QR tab with 3 of 3 parts loaded">

## Installation

### Downloads

The [latest release](https://github.com/vaultecki/rust-qr-data-exchange/releases/latest) contains the
graphical app and the command line tool, no Rust needed. Download the archive for your system and
unpack it:

- **Windows** (`windows-x86_64.zip`): start `qr-data-exchange-gui.exe`. If Windows warns about an unknown publisher, choose "More info", then "Run anyway".
- **macOS 11 or newer** (`macos.zip`, for Apple Silicon and Intel): open "QR Data Exchange". The app isn't notarized by Apple, so macOS blocks it the first time. Allow it in System Settings under "Privacy & Security" with "Open Anyway".
- **Linux** (`linux-x86_64.tar.gz`, needs glibc 2.36 as in Debian 12, Ubuntu 24.04 or newer): start `qr-data-exchange-gui`, or install both programs for the current user from the unpacked folder:

  ```bash
  install -Dm755 -t ~/.local/bin qr-data-exchange qr-data-exchange-gui
  ```

### With Rust

You need [Rust](https://rustup.rs) 1.88 or newer and a C compiler. This installs the graphical app
and the command line tool:

```bash
git clone https://github.com/vaultecki/rust-qr-data-exchange
cd rust-qr-data-exchange
cargo install --locked --path .
```

Only the command line tool, with far fewer dependencies:

```bash
cargo install --locked --path . --no-default-features
```

### Menu entry on Linux

Adds the app and its icon to the menu of the current user. Under Wayland, the window only has an
icon with this entry. Run this in the unpacked download or in the source folder:

```bash
install -Dm644 -t ~/.local/share/applications packaging/*.desktop
install -Dm644 -t ~/.local/share/icons/hicolor/512x512/apps packaging/io.github.*.png
```

## Quick start

Graphical app:

```bash
qr-data-exchange-gui
```

Command line, asks for the password:

```bash
qr-data-exchange generate -i secret.txt -o qrcode.png
qr-data-exchange read -i qrcode.png -o restored/
```

Larger content is split into several QR codes. Pass all of them when reading, in any order:

```bash
qr-data-exchange generate -i notes.txt photo.jpg documents/ -o backup.png
qr-data-exchange read -i backup_part*.png -o restored/
```

More in the [usage guide](docs/usage.md).

## Good to know

- **There is no password recovery.** Without the password, the data is lost.
- **Test printed codes** by reading them back before you rely on them. Full-size codes are dense; see [Printing](docs/usage.md#printing).
- **Size adds up quickly.** 10 KB of already compressed content need 5 QR codes, 1 MB more than 450. See [Size limits](docs/usage.md#size-limits).

## Security

- Encrypted with NaCl SecretBox (XSalsa20-Poly1305); the key is derived from your password with Argon2i.
- File names and contents inside the QR codes are only visible with the password. Changed codes are detected.
- Not hidden: that the data is encrypted, and roughly how large it is.
- Decrypted content is checked before anything is written. Links and paths outside the output folder are refused.

Use a long passphrase and keep it separate from the QR codes. **This project has not been
independently audited.** Details are in [How it works](docs/how-it-works.md).

## FAQ

**Do I need an internet connection?** No; everything runs locally.

**Which versions of PyQrDataExchange are compatible?** All from v0.3.1 on. The exception are codes that contain symbolic or hard links, which are refused for security reasons. Limits and checks are the same as in v0.4.9.

**Can I read QR codes from version 0.1.0 of this tool?** No, it used a different format.

**Can I change the password later?** No. Restore the files with the old password, then generate new QR codes.

## Documentation

- [Usage guide](docs/usage.md): graphical app, command line, size limits, printing
- [How it works](docs/how-it-works.md): data format, design decisions, encryption
- [Troubleshooting](docs/troubleshooting.md): error messages and what to do
- [Contributing](CONTRIBUTING.md): tests, project structure

## License

Copyright 2025 ecki
SPDX-License-Identifier: Apache-2.0

### Third-party software

The finished programs contain other software under its own licenses, mostly MIT, Apache-2.0, BSD and similar ones. Two are worth mentioning:

- The graphical app contains the font [Fira Sans](https://github.com/bBoxType/FiraSans) under the SIL Open Font License 1.1.
- The graphical app for Linux contains code generated from a [KDE protocol description](https://invent.kde.org/libraries/plasma-wayland-protocols) (`blur.xml`) under the LGPL 2.1 or later, through the window library [winit](https://github.com/rust-windowing/winit).

The downloads include all license texts in `THIRD-PARTY-LICENSES.txt`. If you pass on a program you compiled yourself, include them too. This collects them for Linux:

```bash
python3 packaging/collect_licenses.py licenses.txt --filter-platform x86_64-unknown-linux-gnu
```

For Windows, use `x86_64-pc-windows-msvc`, for macOS `aarch64-apple-darwin`; for the command line tool alone, add `--no-default-features`.
