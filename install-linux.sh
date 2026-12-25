#!/bin/sh
# Installs for the current user only. Run next to the program or after "cargo build --release".
set -e
cd "$(dirname "$0")"
bin=runescape-cache-studio
[ -f "$bin" ] || bin=target/release/runescape-cache-studio
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 "$bin" "$HOME/.local/bin/runescape-cache-studio"
install -Dm644 assets/icon.png "$data/icons/hicolor/256x256/apps/runescape-cache-studio.png"
mkdir -p "$data/applications"
sed "s|^Exec=.*|Exec=\"$HOME/.local/bin/runescape-cache-studio\"|" assets/runescape-cache-studio.desktop > "$data/applications/runescape-cache-studio.desktop"
echo "Installed. It is now in the application menu."
