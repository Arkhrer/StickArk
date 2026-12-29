#!/usr/bin/env bash
# Puts StickArk in the menu, only for the current user. No password is needed.
#
#   ./install.sh             installs, or replaces an older version
#   ./install.sh --remove    removes the program; stickers and settings stay
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
program="$HOME/.local/opt/stickark"
command="$HOME/.local/bin/stickark"
entry="$data/applications/stickark.desktop"
icon="$data/icons/hicolor/scalable/apps/stickark.svg"

# KDE only looks for new icons when told that they changed
refresh_icons() {
    dbus-send --session --type=signal /KIconLoader \
        org.kde.KIconLoader.iconChanged int32:0 2>/dev/null || true
}

if [[ "${1:-}" != --remove && ! -x "$here/stickark" ]]; then
    echo "The program is not in this folder. Run the install.sh of a package:" >&2
    echo "download one, or make it with tools/package.sh" >&2
    exit 1
fi
if [[ "$here" == "$program" && "${1:-}" != --remove ]]; then
    echo "This is the installed copy. Run install.sh from the new package." >&2
    exit 1
fi

rm -rf "$program"
rm -f "$entry" "$icon"
[[ -L "$command" ]] && rm "$command"
if [[ "${1:-}" == --remove ]]; then
    refresh_icons
    echo "Removed. The models, up to 1.6 GB, and your stickers are still in $data/stickark"
    exit
fi

mkdir -p "$program" "$(dirname "$entry")" "$(dirname "$icon")" "$(dirname "$command")"
cp -r "$here/." "$program/"
cp "$here/stickark.svg" "$icon"
cat >"$entry" <<END
[Desktop Entry]
Type=Application
Name=StickArk
Comment=Turns images and GIFs into stickers for WhatsApp and Discord
Comment[pt_BR]=Transforma imagens e GIFs em stickers para WhatsApp e Discord
Exec="$program/stickark" --window %F
Icon=stickark
Categories=Graphics;
Keywords=sticker;figurinha;whatsapp;discord;
MimeType=image/png;image/jpeg;image/webp;image/gif;
StartupWMClass=stickark
END
if [[ -e "$command" ]]; then
    echo "$command already exists and was left alone."
else
    ln -s "$program/stickark" "$command"
fi
refresh_icons
echo "Done: StickArk is in the menu, and this folder can be deleted."
