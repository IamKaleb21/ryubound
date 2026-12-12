#!/usr/bin/env bash
# Install ryu for the current user on Linux: the app binary + the bundled melonDS DS core in
# ~/.local/share/ryu, a `ryu` launcher in ~/.local/bin, the app-menu entry and its icon.
# Re-run to update.
# Usage (from the repository root): rust/packaging/linux/install.sh [path/to/melondsds_libretro.so]
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
core="${1:-$repo/tools/native/linux-x64/melondsds_libretro.so}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
app_dir="$data/ryu"
bin_dir="$HOME/.local/bin"

if [[ ! -f "$core" ]]; then
  echo "install: melonDS DS core not found at $core" >&2
  exit 1
fi

# The Tauri app (`rust/ryu-desktop`) is ryu now: one window with the launcher, the game and the room.
(cd "$repo/rust/ryu-desktop" && cargo build --release)

mkdir -p "$app_dir" "$bin_dir" "$data/applications" "$data/icons/hicolor/scalable/apps"
install -m 755 "$repo/rust/ryu-desktop/target/release/ryu-desktop" "$app_dir/ryu"
install -m 644 "$core" "$app_dir/melondsds_libretro.so"
ln -sf "$app_dir/ryu" "$bin_dir/ryu"
# The menu entry runs the installed binary by its full path, so it works even when ~/.local/bin is not on PATH.
sed "s|^Exec=ryu$|Exec=$app_dir/ryu|" "$repo/rust/packaging/linux/ryu.desktop" > "$data/applications/ryu.desktop"
install -m 644 "$repo/rust/packaging/linux/ryu.svg" "$data/icons/hicolor/scalable/apps/ryu.svg"
command -v update-desktop-database >/dev/null && update-desktop-database "$data/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$data/icons/hicolor" || true

echo "ryu installed: $app_dir (menu entry: $data/applications/ryu.desktop)"
