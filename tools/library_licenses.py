#!/usr/bin/env python3
"""Writes the licenses of the Rust libraries that are inside the program:
python3 tools/library_licenses.py linux|windows > FILE

Cargo keeps the source of each library, and almost all of them bring their
license. Each different text appears once, after the libraries that use it.
"""

import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

TARGETS = {"linux": "x86_64-unknown-linux-gnu", "windows": "x86_64-pc-windows-msvc"}
LICENSE_FILE = re.compile(r"(?i)^(licen[cs]e|copying|notice|copyright|unlicense)")
CODE = {".rs", ".py", ".toml", ".json", ".html"}
# Slint offers three licenses; this program uses the royalty-free one
NOT_USED = {"LicenseRef-Slint-Software-3.0.md"}


def cargo(*arguments: str) -> str:
    command = ["cargo", *arguments, "--locked"]
    return subprocess.run(command, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout


def inside_the_program(target: str) -> list[dict]:
    """The packages that become part of the program, without the ones that only
    help to compile it."""
    tree = cargo("tree", "--target", target, "--edges", "normal,no-proc-macro",
                 "--prefix", "none", "--format", "{p}")  # fmt: skip
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    packages = json.loads(cargo("metadata", "--format-version", "1"))["packages"]
    return [
        package
        for package in packages
        if (package["name"], "v" + package["version"]) in used and package["source"]
    ]


def license_texts(package: dict) -> list[str]:
    folder = Path(package["manifest_path"]).parent
    return [
        file.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
        for file in sorted(folder.rglob("*"))
        if file.is_file()
        and LICENSE_FILE.match(file.name)
        and file.suffix.lower() not in CODE
        and file.name not in NOT_USED
    ]


def main():
    packages = inside_the_program(TARGETS[sys.argv[1]])
    assert len(packages) > 100, "libraries are missing"
    users = defaultdict(list)
    print("StickArk uses these libraries. Their license texts come after the list.\n")
    for package in packages:
        name = f"{package['name']} {package['version']}"
        texts = license_texts(package)
        for text in texts:
            users[text].append(name)
        note = "" if texts else f" (by {', '.join(package['authors']) or 'its authors'})"
        print(f"- {name}: {package['license']}{note}, {package['repository']}")
    for text, names in users.items():
        print("\n" + "=" * 80 + "\n" + ", ".join(names) + "\n" + "-" * 80 + "\n\n" + text)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    main()
