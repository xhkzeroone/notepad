#!/bin/sh
# Install Notepad for the current user only (nothing outside $HOME):
#   ~/.local/bin/w11notepad, its .desktop file and icon, and make it the default app for
#   plain text files (Dolphin, fexplorer and other apps that follow mimeapps.list).
# Usage: ./install.sh            (build + install + set as default)
#        ./install.sh --no-default
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
cargo build --release
bin="${XDG_BIN_HOME:-$HOME/.local/bin}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
mkdir -p "$bin" "$data/applications" "$data/icons/hicolor/scalable/apps" "$data/icons/hicolor/16x16/apps" "$data/icons/hicolor/scalable/mimetypes" "$data/mime/packages"
install -m 755 target/release/notepad "$bin/w11notepad"
# absolute Exec path: works even when ~/.local/bin is not in the PATH of Dolphin/Plasma
sed -e "s|^Exec=w11notepad|Exec=$bin/w11notepad|" -e "s|^X-W11-Tile=w11notepad|X-W11-Tile=$bin/w11notepad|" "$here/assets/w11notepad.desktop" > "$data/applications/w11notepad.desktop"
chmod 644 "$data/applications/w11notepad.desktop"
install -m 644 "$here/assets/w11notepad.svg" "$data/icons/hicolor/scalable/apps/w11notepad.svg"
# the 16 px drawing of the same icon (flat glyph, for the panel and small lists)
install -m 644 "$here/assets/w11notepad-16.svg" "$data/icons/hicolor/16x16/apps/w11notepad.svg"
# icon of plain text files (Dolphin, fexplorer…): a mime package that names our own icon
install -m 644 "$here/assets/w11notepad-text.svg" "$data/icons/hicolor/scalable/mimetypes/w11notepad-text.svg"
install -m 644 "$here/assets/w11notepad-mime.xml" "$data/mime/packages/w11notepad.xml"
command -v update-mime-database >/dev/null && update-mime-database "$data/mime" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$data/icons/hicolor" 2>/dev/null || true
command -v update-desktop-database >/dev/null && update-desktop-database "$data/applications" || true
if [ "${1:-}" != "--no-default" ]; then
    # not CSV/TSV: those usually belong to a spreadsheet app
    for m in text/plain text/x-log text/x-readme; do
        xdg-mime default w11notepad.desktop "$m"
    done
    echo "Default for text/plain: $(xdg-mime query default text/plain)"
fi
# refresh KDE's app cache so Dolphin sees it at once
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
echo "Installed: $bin/w11notepad"
