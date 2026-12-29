#!/usr/bin/env python3
"""Checks that a package works: python tools/test_package.py FOLDER

Makes two stickers from a drawing: one that only needs the program, and one that
downloads a model (434 MB). On a computer without a graphics card, the program
has to find that out by itself.
"""

import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

SIDE = 300


def draw(file: Path, background: bytes):
    """A red circle, in PNG."""

    def pixel(x: int, y: int) -> bytes:
        inside = (x - SIDE / 2) ** 2 + (y - SIDE / 2) ** 2 < (SIDE / 3) ** 2
        return b"\xd0\x20\x30\xff" if inside else background

    def chunk(name: bytes, data: bytes) -> bytes:
        check = zlib.crc32(name + data)
        return struct.pack(">I", len(data)) + name + data + struct.pack(">I", check)

    rows = b"".join(b"\0" + b"".join(pixel(x, y) for x in range(SIDE)) for y in range(SIDE))
    header = struct.pack(">IIBBBBB", SIDE, SIDE, 8, 6, 0, 0, 0)
    file.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows))
        + chunk(b"IEND", b"")
    )


def main():
    folder = Path(sys.argv[1]).resolve()
    program = next(file for file in (folder / "stickark.exe", folder / "stickark") if file.exists())

    def run(*arguments):
        print(">", program.name, *arguments, flush=True)
        # on Windows, what a program with windows says is lost unless captured
        result = subprocess.run(
            [program, *arguments],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            encoding="utf-8",
            errors="replace",
            timeout=1200,
        )
        for line in result.stdout.replace("\r", "\n").splitlines():
            if line.strip() and "Downloading" not in line:
                print("  " + line, flush=True)
        result.check_returncode()
        return result.stdout

    with tempfile.TemporaryDirectory() as temporary:
        drawing, sticker = Path(temporary) / "drawing.png", Path(temporary) / "sticker.webp"
        assert "stickark" in run("--version"), "the program says nothing"
        for background in (b"\0\0\0\0", b"\x60\xa0\x60\xff"):
            draw(drawing, background)
            sticker.unlink(missing_ok=True)
            run(drawing, sticker, "--no-enlarge")
            content = sticker.read_bytes()
            assert content[:4] == b"RIFF" and content[8:12] == b"WEBP", "not a sticker"
            print("  made a sticker of", len(content), "bytes")


if __name__ == "__main__":
    main()
