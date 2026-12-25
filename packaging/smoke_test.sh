#!/usr/bin/env bash
# Copyright 2025 ecki
# SPDX-License-Identifier: Apache-2.0

# Unpacks the archive in dist/ that package.sh created and checks that its programs work.

set -euo pipefail
cd "$(dirname "$0")/.."

work=$(mktemp -d)
gui=
cleanup() {
    if [ -n "$gui" ]; then kill "$gui" 2> /dev/null || true; fi
    rm -rf "$work" || true
}
trap cleanup EXIT

case "$(uname -s)" in
    Linux) tar -xzf dist/*-linux-*.tar.gz -C "$work" ;;
    Darwin) ditto -x -k dist/*-macos.zip "$work" ;;
    *) 7z x -bso0 "-o$(cygpath -w "$work")" dist/*-windows-*.zip ;;
esac
cd "$work"/QRDataExchange-*
test -s LICENSE.txt
test -s THIRD-PARTY-LICENSES.txt

echo "Command line tool"
head -c 5000 /dev/urandom > input.bin
echo test > password.txt
./qr-data-exchange generate -i input.bin -o qr.png --password-file password.txt
./qr-data-exchange read -i qr_part*.png -o output --password-file password.txt
cmp input.bin output/input.bin

echo "Graphical app"
# No grep -q: it stops early, and pipefail would report the other program's broken pipe.
window_is_open() {
    case "$(uname -s)" in
        Linux) xwininfo -root -tree | grep '"QR Data Exchange"' ;;
        # Other programs may only see the title with a permission, but always the owner.
        Darwin) ./list-windows | grep '^QR Data Exchange$\|^qr-data-exchange-gui$' ;;
        *) MSYS_NO_PATHCONV=1 tasklist /FI "WINDOWTITLE eq QR Data Exchange" | grep qr-data ;;
    esac
}
program=./qr-data-exchange-gui
if [ "$(uname -s)" = Darwin ]; then
    program="./QR Data Exchange.app/Contents/MacOS/qr-data-exchange-gui"
    codesign --verify --strict "QR Data Exchange.app"
    cat > list-windows.swift <<'SWIFT'
import CoreGraphics
let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[String: Any]] ?? []
for window in windows where window[kCGWindowLayer as String] as? Int == 0 {
    print(window[kCGWindowOwnerName as String] as? String ?? "")
}
SWIFT
    swiftc -o list-windows list-windows.swift
fi
"$program" &
gui=$!
for second in $(seq 60); do
    sleep 1
    if ! kill -0 "$gui" 2> /dev/null; then
        echo "The app stopped by itself" >&2
        exit 1
    fi
    if window_is_open > /dev/null; then
        echo "The window opened after $second s"
        # It must also survive drawing its content.
        sleep 3
        kill -0 "$gui"
        exit 0
    fi
done
echo "No window opened" >&2
exit 1
