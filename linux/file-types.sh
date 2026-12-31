#!/bin/sh
# Makes Wordpad++ the program that opens documents, OneNote files and Markdown
# notes, also when LibreOffice or another program is installed for them. A
# program that a user chose in their desktop still wins, and so does one that
# is set in LIST already.
#   file-types.sh add LIST       (LIST is a mimeapps.list)
#   file-types.sh remove LIST
set -eu
list=$2
ours=WordpadPlusPlus.desktop
types="application/vnd.openxmlformats-officedocument.wordprocessingml.document
application/vnd.oasis.opendocument.text
application/rtf
application/onenote
text/markdown"

new=$(mktemp)
trap 'rm -f "$new"' EXIT
if [ -f "$list" ]; then
    # Without what was added before.
    grep -vx "[^=]*=$ours;*" "$list" > "$new" || true
fi
if [ "$1" = add ]; then
    grep -qx '\[Default Applications\]' "$new" || echo '[Default Applications]' >> "$new"
    add=
    for type in $types; do
        set_there=$(sed -n '/^\[Default Applications\]$/,/^\[/p' "$new" | grep -cF "$type=" || true)
        [ "$set_there" != 0 ] || add="$add$type=$ours\\n"
    done
    printed=$(awk -v add="$add" '{ print } !done && $0 == "[Default Applications]" { printf "%s", add; done = 1 }' "$new")
    printf '%s\n' "$printed" > "$new"
fi
if grep -qv '^\[Default Applications\]$\|^[[:space:]]*$' "$new"; then
    if ! cmp -s "$new" "$list"; then
        mkdir -p "$(dirname "$list")"
        cat "$new" > "$list"
        chmod 644 "$list"
    fi
else
    rm -f "$list"
fi
