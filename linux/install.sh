#!/bin/sh
# Build Wordpad++ for Linux and install it for the current user, or under
# PREFIX (for example PREFIX=/usr/local with sudo). Run from any folder.
#   ./linux/install.sh            build and install
#   ./linux/install.sh --uninstall
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
prefix=${PREFIX:-"$HOME/.local"}
# The icon keeps the application ID; the menu entry is WordpadPlusPlus.desktop.
id=io.github.arcana42.WordpadPlusPlus
entry="$prefix/share/applications/WordpadPlusPlus.desktop"
# The one for PDF files has an icon of its own.
pdf="$prefix/share/applications/WordpadPlusPlus-PDF.desktop"
# Wordpad++ 0.3 installed the menu entry under the application ID.
old_entry="$prefix/share/applications/$id.desktop"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$prefix/bin/wordpad-plus-plus" "$entry" "$pdf" "$old_entry" "$prefix/share/mime/packages/wordpad-plus-plus.xml"
    find "$prefix/share/icons/hicolor" \( -name "$id.png" -o -name 'wordpad-plus-plus-*.png' \) -delete 2>/dev/null || true
    "$root/linux/file-types.sh" remove "$prefix/share/applications/mimeapps.list"
    command -v update-mime-database >/dev/null && [ -d "$prefix/share/mime/packages" ] && update-mime-database "$prefix/share/mime" || true
    echo "Removed Wordpad++ from $prefix. Drafts and settings remain in ${XDG_DATA_HOME:-$HOME/.local/share}/Wordpad++."
    exit 0
fi

cd "$root"
cargo build --release --locked

install -Dm755 target/release/wordpad-plus-plus "$prefix/bin/wordpad-plus-plus"
mkdir -p "$prefix/share/applications"
# Use the full path, so the menu entry and "Open with" work even when
# $prefix/bin is not on the desktop session's PATH.
sed "s|^Exec=wordpad-plus-plus |Exec=\"$prefix/bin/wordpad-plus-plus\" |" linux/WordpadPlusPlus.desktop > "$entry"
sed "s|^Exec=wordpad-plus-plus |Exec=\"$prefix/bin/wordpad-plus-plus\" |" linux/WordpadPlusPlus-PDF.desktop > "$pdf"
chmod 644 "$entry" "$pdf"
rm -f "$old_entry"
"$prefix/bin/wordpad-plus-plus" --export-icons "$prefix/share/icons/hicolor"
install -Dm644 icons/Writer-Blue-Quill.png "$prefix/share/icons/hicolor/512x512/mimetypes/wordpad-plus-plus-document.png"
install -Dm644 icons/Writer-Purple-Quill.png "$prefix/share/icons/hicolor/512x512/mimetypes/wordpad-plus-plus-note.png"
install -Dm644 icons/Writer-Orange-Quill.png "$prefix/share/icons/hicolor/512x512/mimetypes/wordpad-plus-plus-pdf.png"
install -Dm644 linux/wordpad-plus-plus.xml "$prefix/share/mime/packages/wordpad-plus-plus.xml"
linux/file-types.sh add "$prefix/share/applications/mimeapps.list"
command -v update-mime-database >/dev/null && update-mime-database "$prefix/share/mime" || true
command -v update-desktop-database >/dev/null && update-desktop-database -q "$prefix/share/applications" || true
if [ -f "$prefix/share/icons/hicolor/index.theme" ] && command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q "$prefix/share/icons/hicolor" 2>/dev/null || true
fi
echo "Installed Wordpad++ to $prefix/bin/wordpad-plus-plus"
case ":$PATH:" in
    *":$prefix/bin:"*) ;;
    *) echo "Add $prefix/bin to PATH to start it from a terminal." ;;
esac
