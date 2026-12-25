# Usage

[Back to the README](../README.md)

- [GUI](#gui)
- [Command line](#command-line)
- [Size limits](#size-limits)
- [Printing](#printing)

## GUI

The main window has two tabs, "Generate QR" and "Read QR", each with its own password field. The
finished QR codes open in a separate window.

### Encrypting files/folders to QR codes

1. Start the app: `qr-data-exchange-gui`, "Generate QR" tab.
2. Enter a password twice (required; no length limit).
3. Select input:
   - "Browse Files": one or more files (multi-select supported)
   - "Browse Folder": a whole directory, added recursively
   - or drag & drop files/folders onto the window (see [below](#drag--drop-under-wayland) for Wayland)
4. Click "Generate QR". Each QR code involves its own key derivation, so payloads needing many QR codes take correspondingly longer than a single one.
5. A window with the QR codes opens:
   - "< Previous" / "Next >" to browse parts
   - "Save Current": save the currently displayed QR code as PNG or SVG
   - "Save All": save all QR codes to a folder, including `.txt` files with the QR text (these can be re-imported directly when decrypting)

### Decrypting QR codes

1. Switch to the "Read QR" tab and enter the password used for encryption.
2. Add parts in any order:
   - "Add QR Code File(s)": select QR code images and/or `.txt` files from "Save All"; multi-select supported.
   - Or drag & drop QR code image/text files onto the window.
   - Or paste a QR code's text into the text field and click "Add". Several texts pasted at once are split automatically.
   - The status shows "X/Y parts loaded" once at least one part has decrypted (Y is only known at that point, since it's encrypted).
3. "Decrypt and Extract to Folder" is enabled once all parts 1..Y are loaded.
4. Click it and choose an output folder; all recovered files and folder structure are extracted there.

A part that fails to decrypt (wrong password, corrupted, or from a different transfer) is rejected with an explanation when added, rather than only failing at the final decrypt step.

### Drag & drop under Wayland

The GUI library doesn't support drag & drop in native Wayland windows. Use the buttons instead, or
run the app through XWayland:

```bash
WAYLAND_DISPLAY= qr-data-exchange-gui
```

## Command line

The password is asked for without being shown, twice when generating. For scripts, use `--password-file` with a UTF-8 text
file that contains only the password, or `-` to read it from standard input:

```bash
qr-data-exchange generate -i input_file.txt --password-file password.txt
some-password-manager get backup | qr-data-exchange generate -i input_file.txt --password-file -
```

Make sure that only you can read the file (`chmod 600 password.txt`).

`-p`/`--password` also works, but isn't recommended: the password ends up in the shell history and
is visible in the process list. The program prints a warning when it is used.

`-v`/`--verbose` shows more details.

### Generate

```bash
# single file
qr-data-exchange generate -i input_file.txt

# multiple files and/or a folder, bundled together
qr-data-exchange generate -i file_a.txt file_b.pdf some_folder/

# custom output prefix; the extension selects the format (PNG, SVG, JPEG, ...)
qr-data-exchange generate -i input_file.txt -o my_qr.png

# also write the QR text(s) to a .txt file
qr-data-exchange generate -i large_file.pdf --save-texts

# custom max size per QR code
qr-data-exchange generate -i file.txt --max-size 2000
```

When the content is split into multiple parts, output looks like:

```
input_file_part1_of_3.png
input_file_part2_of_3.png
input_file_part3_of_3.png
input_file_qr_texts.txt  (if --save-texts was used)
```

### Read

`-o`/`--output` is a directory; if given, the QR code(s) are decrypted and extracted into it.

```bash
# only check that the QR code can be read, no decryption
qr-data-exchange read -i qrcode.png

# decrypt and extract
qr-data-exchange read -i qrcode.png -o restored/

# multiple parts
qr-data-exchange read -i qr_part*.png -o restored/

# show the beginning of the QR text
qr-data-exchange read -i qrcode.png --show-text
```

### Decrypt from text

`-o`/`--output` is required and is a directory.

```bash
qr-data-exchange decrypt -t "BASE64STRING..." -o restored/
qr-data-exchange decrypt --text-file qr_texts.txt -o restored/
```

## Size limits

- Default limit per QR code: 2953 bytes, can be lowered with `--max-size`. After encryption/msgpack/base64 overhead, about 2100 bytes of that are compressed payload.
- 10 KB of already compressed content need 5 QR codes at the default size, 1 MB more than 450.
- Hard limits, enforced when generating and when reading: 2953 characters per QR code, 10,000 parts, 256 MiB uncompressed content, 100,000 files and folders.
- From 50 QR codes on, the GUI asks before generating them and the CLI prints a warning.

## Printing

Full-size codes are very dense. Print them large, or use a smaller `--max-size` to get more but
coarser codes:

```bash
qr-data-exchange generate -i notes.txt --max-size 1000
```

Always read a printed backup back in once before relying on it: photograph or scan the codes, then
restore them into an empty folder. Keep the password somewhere else. Without it, the data is lost.
