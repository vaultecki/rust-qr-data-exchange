# Contributing

Contributions are welcome. Please keep the code style consistent, make sure tests pass, and document any security-relevant changes.

The data format, limits and checks must match [PyQrDataExchange](https://github.com/vaultecki/py-qr-data-exchange): what one tool generates, the other must be able to read.

## Running tests

```bash
cargo test
cargo clippy --all-targets
```

`tests/data` contains QR codes from past releases of PyQrDataExchange. Never regenerate them: they check that existing QR codes stay readable.

## Dependencies

After adding or updating dependencies, check their licenses. The script fails if a license isn't permissive or its text is missing:

```bash
python3 packaging/collect_licenses.py licenses.txt --filter-platform x86_64-unknown-linux-gnu
python3 packaging/collect_licenses.py licenses.txt --filter-platform x86_64-pc-windows-msvc
```

## Project structure

```
rust-qr-data-exchange/
├── src/
│   ├── bin/gui.rs           # GUI application (tabs and QR result window)
│   ├── bin/cli.rs           # command-line interface
│   ├── service.rs           # QR code images: generating, saving, reading
│   ├── multi_part.rs        # data format: splitting, per-part encryption, reassembly
│   ├── archive.rs           # tar bundling and safe extraction
│   ├── crypto.rs            # Argon2i + NaCl SecretBox
│   └── collector.rs         # collects the loaded parts of a transfer in the GUI
├── tests/                   # compatibility tests with QR codes from the Python tool
├── docs/                    # documentation
├── packaging/               # icons, menu entry, license collection
└── README.md
```
