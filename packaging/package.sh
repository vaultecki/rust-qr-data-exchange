#!/usr/bin/env bash
# Copyright 2025 ecki
# SPDX-License-Identifier: Apache-2.0

# Builds the programs for the current system and packs them into dist/, together with all
# license texts. Used by .github/workflows/release.yml.

set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
python=python3
case "$(uname -s)" in
    Linux) system=linux-x86_64 targets=(x86_64-unknown-linux-gnu) ;;
    Darwin) system=macos targets=(aarch64-apple-darwin x86_64-apple-darwin) ;;
    MINGW* | MSYS*)
        system=windows-x86_64 targets=(x86_64-pc-windows-msvc) python=python
        # Otherwise the programs need the Visual C++ Redistributable.
        export RUSTFLAGS="-C target-feature=+crt-static"
        ;;
    *) echo "Unsupported system: $(uname -s)" >&2; exit 1 ;;
esac
export MACOSX_DEPLOYMENT_TARGET=11.0

name="QRDataExchange-$version-$system"
folder="dist/$name"
rm -rf "$folder" "$folder".*
mkdir -p "$folder"

filters=()
for target in "${targets[@]}"; do
    cargo build --locked --release --target "$target"
    filters+=(--filter-platform "$target")
done
"$python" packaging/collect_licenses.py "$folder/THIRD-PARTY-LICENSES.txt" "${filters[@]}"
cp LICENSE "$folder/LICENSE.txt"

release="target/${targets[0]}/release"
case "$system" in
    linux-*)
        cp "$release/qr-data-exchange" "$release/qr-data-exchange-gui" "$folder/"
        mkdir "$folder/packaging"
        cp packaging/io.github.* "$folder/packaging/"
        tar -czf "$folder.tar.gz" -C dist --owner=0 --group=0 "$name"
        ;;
    windows-*)
        cp "$release/qr-data-exchange.exe" "$release/qr-data-exchange-gui.exe" "$folder/"
        (cd dist && 7z a -bso0 "$name.zip" "$name")
        ;;
    macos)
        # One program for both Apple Silicon and Intel.
        app="$folder/QR Data Exchange.app"
        mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
        for program in qr-data-exchange qr-data-exchange-gui; do
            lipo -create -output "$folder/$program" \
                "target/${targets[0]}/release/$program" "target/${targets[1]}/release/$program"
        done
        mv "$folder/qr-data-exchange-gui" "$app/Contents/MacOS/"
        sed "s/@VERSION@/$version/" packaging/macos/Info.plist > "$app/Contents/Info.plist"

        iconset=target/icon.iconset
        rm -rf "$iconset"
        mkdir -p "$iconset"
        for size in 16 32 128 256; do
            for scale in 1 2; do
                suffix=$([ "$scale" = 2 ] && echo "@2x" || true)
                sips -z $((size * scale)) $((size * scale)) \
                    packaging/io.github.vaultecki.RustQRDataExchange.png \
                    --out "$iconset/icon_${size}x$size$suffix.png" > /dev/null
            done
        done
        iconutil --convert icns --output "$app/Contents/Resources/icon.icns" "$iconset"

        # Not a real signature, but Apple Silicon refuses to run programs without any.
        codesign --force --sign - "$folder/qr-data-exchange"
        codesign --force --sign - "$app"
        ditto -c -k --keepParent "$folder" "$folder.zip"
        ;;
esac
rm -rf "$folder"
ls -l dist
