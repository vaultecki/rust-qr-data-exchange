# Copyright 2025 ecki
# SPDX-License-Identifier: Apache-2.0

"""
Collects the license texts of everything that is compiled into the program.

Usage: python packaging/collect_licenses.py OUTPUT [CARGO OPTION]...

Example: python packaging/collect_licenses.py licenses.txt --filter-platform x86_64-pc-windows-msvc

Uses the versions in Cargo.lock, so run it together with the build that is passed on. Fails if
a license text is missing or a license isn't in ALLOWED.
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).parent.parent
SEPARATOR = "=" * 80
LICENSE_FILE = re.compile(r"(un)?licen[sc]e|copying|notice|copyright", re.IGNORECASE)

# Permissive licenses that only require passing on their text, if anything.
ALLOWED = {
    "0BSD", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0", "ISC", "MIT",
    "Unicode-3.0", "Unlicense", "Zlib",
}

# Software by others that is part of a package, in addition to its own license.
BUNDLED = {
    # Only liblzma is used; the GPL and LGPL files are about other parts of the XZ Utils.
    "liblzma-sys": "xz/COPYING.0BSD",
    "tracing-core": "src/spin/LICENSE",
    # The package is under the MIT license, but its code is generated from protocol
    # descriptions by KDE. The one used on Linux, blur.xml, is LGPL-2.1-or-later.
    "wayland-protocols-plasma": "plasma-wayland-protocols/LICENSES/*.txt",
}
# Published without their license text, which was copied from their repository.
COPIED = {
    name: ROOT / "packaging/licenses" / f"{file}.txt"
    for name, file in {
        "clipboard-win": "clipboard-win",
        "fax": "fax",
        "hexf-parse": "hexf-parse",
        "kamadak-exif": "kamadak-exif",
        "malloc_buf": "malloc_buf",
        # Their repositories have no license text either, so this is the one of their author's
        # malloc_buf. They are under the same license.
        "block": "malloc_buf",
        "dispatch": "malloc_buf",
        "objc-sys": "objc2",
        "block2": "objc2",
    }.items()
}


def is_allowed(expression: str) -> bool:
    """Evaluates an SPDX expression; "/" is an outdated way to write "OR"."""
    expression = re.sub(r" WITH LLVM-exception", "", expression.replace("/", " OR "))
    words = []
    for word in re.findall(r"[()]|[^\s()]+", expression):
        if word in ("(", ")"):
            words.append(word)
        elif word in ("AND", "OR"):
            words.append(word.lower())
        else:
            words.append(str(word in ALLOWED))
    return bool(words) and eval(" ".join(words))  # only consists of True, False, and, or, ()


def find_packages(options: list[str]) -> dict[str, dict]:
    """All packages that the program depends on, without those only needed to build or test it."""
    command = ["cargo", "metadata", "--format-version=1", *options]
    metadata = json.loads(subprocess.check_output(command, cwd=ROOT))
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}

    found: dict[str, dict] = {}
    root = metadata["resolve"]["root"]
    queue = [root]
    while queue:
        package_id = queue.pop()
        if package_id in found:
            continue
        found[package_id] = packages[package_id]
        for dependency in nodes[package_id]["deps"]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                queue.append(dependency["pkg"])
    del found[root]
    return dict(sorted(found.items(), key=lambda item: title(item[1]).lower()))


def title(package: dict) -> str:
    return f"{package['name']} {package['version']}"


def directory_of(package: dict) -> Path:
    return Path(package["manifest_path"]).parent


def license_texts(package: dict, directories: dict[str, Path]) -> list[str]:
    name = package["name"]
    directory = directory_of(package)
    files = [file for file in sorted(directory.iterdir()) if LICENSE_FILE.match(file.name)]
    files = [file for file in files if file.is_file()]
    if not files:
        # All iced_* packages come from the repository of iced.
        if name.startswith("iced_"):
            files = [directories["iced"] / "LICENSE"]
        elif name == "objc2" or name.startswith("objc2-"):
            files = [ROOT / "packaging/licenses/objc2.txt"]
        elif name in COPIED:
            files = [COPIED[name]]
        elif "Apache-2.0" in package["license"] and is_allowed(package["license"]):
            files = [ROOT / "LICENSE"]  # this text is the same for everyone
    if name in BUNDLED:
        bundled = sorted(directory.glob(BUNDLED[name]))
        files = files + bundled if bundled else []
    return [file.read_text(encoding="utf-8", errors="replace").strip() for file in files]


def main() -> int:
    if len(sys.argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    output, *options = sys.argv[1:]
    packages = find_packages(options).values()
    directories = {package["name"]: directory_of(package) for package in packages}

    refused = [
        f"{title(package)} ({package['license']})"
        for package in packages
        if not is_allowed(package["license"] or "")
    ]
    if refused:
        print("Error: license not allowed:", ", ".join(refused), file=sys.stderr)
        return 1

    components = [(title(p), p["license"], license_texts(p, directories)) for p in packages]
    components.append(
        ("Rust standard library", "MIT OR Apache-2.0", [(ROOT / "LICENSE").read_text("utf-8").strip()])
    )
    if "iced" in directories:
        font = (ROOT / "packaging/licenses/FiraSans-OFL.txt").read_text("utf-8").strip()
        components.append(("Fira Sans (font)", "OFL-1.1", [font]))

    missing = [name for name, _, texts in components if not texts]
    if missing:
        print("Error: no license text found for", ", ".join(missing), file=sys.stderr)
        return 1

    # Many packages contain the very same text, so each one is only listed once.
    users: dict[str, list[str]] = {}
    for name, _, texts in components:
        for text in dict.fromkeys(texts):
            users.setdefault(text, []).append(name)

    lines = ["This program contains the following software. The license texts follow.", ""]
    lines += [f"- {name}: {expression}" for name, expression, _ in components]
    for text, names in users.items():
        lines += ["", SEPARATOR, ", ".join(names), SEPARATOR, "", text]
    Path(output).write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{output}: {len(components)} components, {len(users)} different license texts")
    return 0


if __name__ == "__main__":
    sys.exit(main())
