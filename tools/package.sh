#!/usr/bin/env bash
# Builds StickArk and puts everything it needs in one file, ready to be used on
# another computer. Works on Linux and, with Git Bash, on Windows.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release --locked
target="${CARGO_TARGET_DIR:-target}"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
case "$(uname -s)" in
Linux) system=linux ;;
MINGW* | MSYS*) system=windows ;;
*) echo "no package for this system yet" >&2 && exit 1 ;;
esac
name="stickark-$version-$system-x64"
folder="$target/package/$name"
rm -rf "$folder"
mkdir -p "$folder"
cp -r LICENSE licenses "$folder/"
python=$(command -v python3 || command -v python)
"$python" tools/library_licenses.py $system >"$folder/licenses/libraries/rust.txt"

# the libraries beside the program are links to a folder of whoever built it, so
# -L copies what they point to
if [[ $system == linux ]]; then
    cp -L "$target/release/stickark" "$target/release/libwebgpu_dawn.so" "$folder/"
    cp tools/install.sh assets/stickark.desktop "$folder/"
    cp assets/icon.svg "$folder/stickark.svg"
    strip "$folder/stickark"
    tar -C "$target/package" -czf "$target/package/$name.tar.gz" "$name"
else
    cp -L "$target/release/stickark.exe" "$target/release/"{webgpu_dawn,dxcompiler}.dll "$folder/"
    # not every Windows has the libraries of Visual C++
    studio=$("/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe" \
        -latest -products '*' -property installationPath)
    runtimes=("$(cygpath "$studio")"/VC/Redist/MSVC/*/x64/Microsoft.VC*.CRT)
    cp "${runtimes[-1]}"/{msvcp140,vcruntime140,vcruntime140_1}.dll "$folder/"
    (cd "$target/package" && rm -f "$name.zip" && 7z a "$name.zip" "$name" >/dev/null)
fi
ls -l "$folder" "$target/package"
