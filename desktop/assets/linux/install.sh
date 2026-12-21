#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)"
binary="$repo_root/target/release/exollmai"
template="$repo_root/desktop/assets/linux/io.exollmai.ExoLlmAI.desktop"
icon="$repo_root/desktop/assets/app-icon.png"
applications_dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
icons_dir="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/512x512/apps"
install_dir="${HOME}/.local/bin"
desktop_entry="$applications_dir/io.exollmai.ExoLlmAI.desktop"
temporary_entry=""

if [[ ! -x "$binary" ]]; then
    printf 'Release binary not found: %s\nBuild it first with: cargo build --release -p exollmapi-cli\n' "$binary" >&2
    exit 1
fi

mkdir -p "$applications_dir" "$icons_dir" "$install_dir"
install -m 755 "$binary" "$install_dir/exollmai"
install -m 644 "$icon" "$icons_dir/io.exollmai.ExoLlmAI.png"

temporary_entry="$(mktemp "$applications_dir/.io.exollmai.ExoLlmAI.XXXXXX")"
trap 'if [[ -n "$temporary_entry" ]]; then rm -f "$temporary_entry"; fi' EXIT
sed "s|@EXOLLMAI_EXECUTABLE@|$install_dir/exollmai|" "$template" > "$temporary_entry"
install -m 644 "$temporary_entry" "$desktop_entry"
rm -f "$applications_dir/exollmai.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$applications_dir"
fi

printf 'Installed ExoLlmAI desktop app and icon.\n'
printf 'Restart the app to refresh its Wayland taskbar icon.\n'
