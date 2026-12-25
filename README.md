# QR Data Exchange (Rust)

<img src="packaging/icon-256.png" alt="Logo" width="128">

Transfers files via QR codes: the input is bundled into a tar archive, compressed with LZMA,
encrypted, and encoded as one or more QR codes. Intended for offline transfer where no network
connection is available or desired.

This is the Rust counterpart of
[py-qr-data-exchange](https://github.com/vaultecki/py-qr-data-exchange). Both tools use the same
format, limits and safety checks (as of version 0.4.9): QR codes created by one can be read by the
other. The format has not changed since version 0.3.1.

## Features

- NaCl SecretBox encryption with Argon2i key derivation, independently for every QR code
- Any number of files and whole directories in one transfer
- Large payloads are split across as many QR codes as needed, which can be loaded in any order
- Part number and part count are only visible with the password
- GUI (iced) and CLI on the same core library

## Build

```bash
cargo build --release                        # GUI and CLI
cargo build --release --no-default-features  # CLI only, without the GUI dependencies
```

The binaries are `target/release/qr-data-exchange-gui` and `target/release/qr-data-exchange`.
A C compiler is required for the bundled libsodium.

## GUI

```bash
cargo run --release
```

**Generate QR**: enter a password twice, select files or a folder (or drop them onto the window), then
"Generate QR". The QR codes open in their own window, where they can be browsed and saved; "Save All" also writes the QR texts as `.txt`.

**Read QR**: enter the password, then add QR code images, `.txt` files or pasted QR text in any
order. Once all parts are loaded, "Decrypt and Extract to Folder" restores the files.

Drag & drop is not available in native Wayland windows. Run the GUI through XWayland
(`WAYLAND_DISPLAY= qr-data-exchange-gui`) if you need it.

On Linux, install the menu entry and icon for the current user (needed for the window icon under
Wayland; `qr-data-exchange-gui` must be in the `PATH`, e.g. through `cargo install --path .`):

```bash
install -Dm644 -t ~/.local/share/applications packaging/*.desktop
install -Dm644 -t ~/.local/share/icons/hicolor/512x512/apps packaging/io.github.*.png
```

## CLI

```bash
# one file; several files and folders; custom name and size per QR code
qr-data-exchange generate -i file.txt
qr-data-exchange generate -i a.txt b.pdf folder/ --save-texts
qr-data-exchange generate -i file.txt -o my_qr.png --max-size 2000

# show the text; decrypt and extract
qr-data-exchange read -i qr.png --show-text
qr-data-exchange read -i qr_part*.png -o restored/

# decrypt from text
qr-data-exchange decrypt -t "BASE64STRING..." -o restored/
qr-data-exchange decrypt --text-file qr_texts.txt -o restored/
```

The password is requested interactively, twice when generating. For scripts, `--password-file FILE`
reads it from a UTF-8 text file with a single line, or from standard input for `-`. `-p` also works
but isn't recommended: the password is visible in the shell history and process list. The extension given to `generate -o` selects the image format
(PNG, SVG, JPEG, ...).

## Format

```text
base64(msgpack({
    's': salt,              # 16 bytes, Argon2i salt of this part
    'e': SecretBox(         # nonce + ciphertext, key: Argon2i MODERATE
        msgpack({
            'v': 1,         # format version
            'p': part,      # starting at 1
            't': total,
            'd': chunk,     # slice of the xz-compressed tar archive
        })
    ),
}))
```

QR codes from version 0.1.0 of this tool (zstd, single part) cannot be read anymore.

## Limits and checks

- At most 2953 characters per QR code, 10,000 parts, 256 MiB uncompressed content, and 100,000 files
  and folders. From 50 QR codes on, the GUI asks before generating them and the CLI prints a warning.
- Only regular files and folders are transferred. Folders that contain symbolic links are refused; a
  link that is selected itself is followed.
- Anyone who knows the password can create QR codes, so the content is not trusted either:
  decompression is limited, and the archive is checked completely before anything is written. Links,
  special files, absolute paths and `..` are refused.

## Tests

```bash
cargo test
```

`tests/data` contains QR codes created by past releases of the Python tool.

## License

Apache-2.0
