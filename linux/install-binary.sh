#!/bin/sh
set -eu
base=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
prefix=${PREFIX:-"$HOME/.local"}
case "$prefix" in /*) ;; *) echo "PREFIX must be an absolute path." >&2; exit 1 ;; esac
bin="$prefix/bin/wordpad-plus-plus"
entry="$prefix/share/applications/WordpadPlusPlus.desktop"
icons="$prefix/share/icons/hicolor"
case "${1:-}" in
    --uninstall)
        rm -f -- "$bin" "$entry"
        for image in "$base"/icons/hicolor/*/apps/io.github.arcana42.WordpadPlusPlus.png; do
            rm -f -- "$icons/${image#"$base"/icons/hicolor/}"
        done
        echo "Removed Wordpad++. Your settings and drafts are unchanged."
        ;;
    "")
        install -Dm755 "$base/wordpad-plus-plus" "$bin"
        install -Dm644 "$base/WordpadPlusPlus.desktop" "$entry"
        # Quote the executable path for the desktop file, including spaces.
        escaped=$(printf '%s' "$bin" | sed 's/[%]/%%/g; s/[\\"$`]/\\\\&/g')
        while IFS= read -r line || [ -n "$line" ]; do
            case "$line" in
                Exec=*) printf 'Exec="%s" %%f\n' "$escaped" ;;
                *) printf '%s\n' "$line" ;;
            esac
        done < "$base/WordpadPlusPlus.desktop" > "$entry"
        for image in "$base"/icons/hicolor/*/apps/io.github.arcana42.WordpadPlusPlus.png; do
            install -Dm644 "$image" "$icons/${image#"$base"/icons/hicolor/}"
        done
        echo "Installed Wordpad++ at $bin"
        ;;
    *) echo "Usage: sh install.sh [--uninstall]" >&2; exit 2 ;;
esac
if command -v update-desktop-database >/dev/null; then
    update-desktop-database -q "$prefix/share/applications" || true
fi
if [ -f "$icons/index.theme" ] && command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q "$icons" || true
fi
