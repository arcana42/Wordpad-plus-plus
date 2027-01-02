#!/bin/sh
set -eu
base=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
prefix=${PREFIX:-"$HOME/.local"}
case "$prefix" in /*) ;; *) echo "PREFIX must be an absolute path." >&2; exit 1 ;; esac
bin="$prefix/bin/wordpad-plus-plus"
entries="$prefix/share/applications"
icons="$prefix/share/icons/hicolor"
mime="$prefix/share/mime"
types="$prefix/share/applications/mimeapps.list"
case "${1:-}" in
    --uninstall)
        rm -f -- "$bin" "$entries/WordpadPlusPlus.desktop" "$entries/WordpadPlusPlus-PDF.desktop" "$mime/packages/wordpad-plus-plus.xml"
        for image in "$base"/icons/hicolor/*/*/*.png; do
            rm -f -- "$icons/${image#"$base"/icons/hicolor/}"
        done
        rm -f -- "$prefix"/share/icons/Yaru/*/mimetypes/wordpad-plus-plus-*.png
        "$base/file-types.sh" remove "$types"
        echo "Removed Wordpad++. Your settings and drafts are unchanged."
        ;;
    "")
        if [ -x /lib64/ld-linux-x86-64.so.2 ] && /lib64/ld-linux-x86-64.so.2 --help 2>/dev/null | grep -q 'x86-64-v2' &&
            ! /lib64/ld-linux-x86-64.so.2 --help | grep -q 'x86-64-v3 (supported'; then
            echo "Wordpad++ needs a processor with x86-64-v3 (AVX2), which this computer doesn't have." >&2
            exit 1
        fi
        install -Dm755 "$base/wordpad-plus-plus" "$bin"
        # Quote the executable path for the desktop file, including spaces.
        escaped=$(printf '%s' "$bin" | sed 's/[%]/%%/g; s/[\\"$`]/\\\\&/g')
        for name in WordpadPlusPlus.desktop WordpadPlusPlus-PDF.desktop; do
            install -Dm644 "$base/$name" "$entries/$name"
            while IFS= read -r line || [ -n "$line" ]; do
                case "$line" in
                    Exec=*) printf 'Exec="%s" %%f\n' "$escaped" ;;
                    *) printf '%s\n' "$line" ;;
                esac
            done < "$base/$name" > "$entries/$name"
        done
        for image in "$base"/icons/hicolor/*/*/*.png; do
            install -Dm644 "$image" "$icons/${image#"$base"/icons/hicolor/}"
        done
        # Ubuntu's icon theme has its own pictures for some of these files.
        if [ -e /usr/share/icons/Yaru/index.theme ]; then
            for size in 16 24 32 48 256; do
                for image in "$base/icons/hicolor/${size}x$size"/mimetypes/*.png; do
                    install -Dm644 "$image" "$prefix/share/icons/Yaru/${size}x$size/mimetypes/${image##*/}"
                done
            done
        fi
        install -Dm644 "$base/wordpad-plus-plus.xml" "$mime/packages/wordpad-plus-plus.xml"
        "$base/file-types.sh" add "$types"
        echo "Installed Wordpad++ at $bin"
        ;;
    *) echo "Usage: sh install.sh [--uninstall]" >&2; exit 2 ;;
esac
if command -v update-mime-database >/dev/null && [ -d "$mime/packages" ]; then
    update-mime-database "$mime" || true
fi
if command -v update-desktop-database >/dev/null; then
    update-desktop-database -q "$prefix/share/applications" || true
fi
if [ -f "$icons/index.theme" ] && command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q "$icons" || true
fi
