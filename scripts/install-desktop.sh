#!/usr/bin/env bash
# Installs the Dashcam Player desktop entry and icons for the current user so GNOME
# (Wayland/X11) shows the app's name and icon in the dock, panel and app switcher.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="$ROOT/target/release/dashcam-player"

if [[ ! -x "$BIN" ]]; then
  echo "Release binary not found at $BIN" >&2
  echo "Build it first with: cargo build --release" >&2
  exit 1
fi

DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
APPS="$DATA/applications"
ICONS="$DATA/icons/hicolor"

mkdir -p "$APPS"
for size in 16 24 32 48 64 128 256 512; do
  src="$ROOT/assets/icon-$size.png"
  if [[ -f "$src" ]]; then
    mkdir -p "$ICONS/${size}x${size}/apps"
    install -m 644 "$src" "$ICONS/${size}x${size}/apps/dashcam-player.png"
  fi
done

cat > "$APPS/dashcam-player.desktop" <<DESKTOP
[Desktop Entry]
Version=1.0
Type=Application
Name=Dashcam Player
GenericName=Dashcam Viewer
Comment=Review footage from Pelsee dashcams
Exec=$BIN %F
Icon=dashcam-player
Terminal=false
Categories=AudioVideo;Player;Video;
StartupNotify=true
StartupWMClass=dashcam-player
DESKTOP
chmod 644 "$APPS/dashcam-player.desktop"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$ICONS" >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPS" >/dev/null 2>&1 || true
fi

echo "Installed $APPS/dashcam-player.desktop"
echo "Installed icons under $ICONS/*/apps/dashcam-player.png"
