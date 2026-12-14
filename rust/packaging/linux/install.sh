#!/usr/bin/env bash
# Install Ryubound for the current user on Linux: the app binary + the bundled melonDS DS core in
# ~/.local/share/ryubound, a `ryubound` launcher in ~/.local/bin, the app-menu entry and its icon.
# Re-run to update. Files of an old `ryu` install are removed only when they belong to it; its
# backups in ~/.local/share/ryu/backups are never touched.
# Usage (from the repository root): rust/packaging/linux/install.sh [path/to/melondsds_libretro.so]
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
core="${1:-$repo/tools/native/linux-x64/melondsds_libretro.so}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
app_dir="$data/ryubound"
bin_dir="$HOME/.local/bin"
legacy_dir="$data/ryu"

if [[ ! -f "$core" ]]; then
  echo "install: melonDS DS core not found at $core" >&2
  exit 1
fi

# Legacy cleanup: only what the old `ryu` installer created is removed.
legacy_link="$bin_dir/ryu"
if [[ -L "$legacy_link" ]]; then
  target="$(readlink "$legacy_link" || true)"
  if [[ "$target" == "$legacy_dir/"* ]]; then
    rm -f "$legacy_link"
    echo "removed legacy launcher $legacy_link (was $target)"
  fi
fi
legacy_desktop="$data/applications/ryu.desktop"
if [[ -f "$legacy_desktop" ]] && grep -qFx "Exec=$legacy_dir/ryu" "$legacy_desktop"; then
  rm -f "$legacy_desktop"
  echo "removed legacy menu entry $legacy_desktop"
fi
legacy_icon="$data/icons/hicolor/scalable/apps/ryu.svg"
if [[ -f "$legacy_icon" ]] && grep -q "ryu app icon" "$legacy_icon"; then
  rm -f "$legacy_icon"
  echo "removed legacy icon $legacy_icon"
fi

# The Tauri app (`rust/ryu-desktop`) is Ryubound: one window with the launcher, the game and the room.
(cd "$repo/rust/ryu-desktop" && cargo build --release)

mkdir -p "$app_dir" "$bin_dir" "$data/applications" "$data/icons/hicolor/scalable/apps"
install -m 755 "$repo/rust/ryu-desktop/target/release/ryu-desktop" "$app_dir/ryubound"
install -m 644 "$core" "$app_dir/melondsds_libretro.so"
ln -sf "$app_dir/ryubound" "$bin_dir/ryubound"
# The menu entry runs the installed binary by its full path, so it works even when ~/.local/bin is not on PATH.
sed "s|^Exec=ryubound$|Exec=$app_dir/ryubound|" "$repo/rust/packaging/linux/ryubound.desktop" > "$data/applications/ryubound.desktop"
install -m 644 "$repo/rust/packaging/linux/ryubound.svg" "$data/icons/hicolor/scalable/apps/ryubound.svg"
command -v update-desktop-database >/dev/null && update-desktop-database "$data/applications" || true
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q -t "$data/icons/hicolor" || true

echo "ryubound installed: $app_dir (menu entry: $data/applications/ryubound.desktop)"
