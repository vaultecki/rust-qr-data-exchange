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

`Cargo.lock` pins the versions that releases are built with; `cargo update` renews them. After adding or updating dependencies, check their licenses. The script fails if a license isn't permissive or its text is missing:

```bash
python3 packaging/collect_licenses.py licenses.txt --filter-platform x86_64-unknown-linux-gnu
python3 packaging/collect_licenses.py licenses.txt --filter-platform x86_64-pc-windows-msvc
python3 packaging/collect_licenses.py licenses.txt --filter-platform aarch64-apple-darwin
```

## Releases

1. Set `version` in `Cargo.toml`, run `cargo build` so that `Cargo.lock` follows, and merge it into `main`.
2. Push a tag with the same version: `git tag -a v1.2.3 -m "Version 1.2.3" && git push origin v1.2.3`

The workflow [release.yml](.github/workflows/release.yml) then builds the programs for Windows, macOS and Linux, tries them out and attaches them to a new GitHub release. To only try out the builds, start it by hand under "Actions"; pull requests that change the packaging do this as well.

`packaging/package.sh` builds the archive for your own system in `dist/`, `packaging/smoke_test.sh` checks it.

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
├── packaging/               # icons, menu entry, license collection, release archives
└── README.md
```
