#!/bin/sh
# Makes Wordpad++ the program that opens documents, OneNote files, Markdown
# notes and PDF files, also when another program is installed for them. A
# program that a user chose in their desktop still wins, and so does one that
# is set in LIST already, or a type that LIST says Wordpad++ isn't for.
#   file-types.sh add LIST       (LIST is a mimeapps.list)
#   file-types.sh remove LIST
# Only its own lines for these types in [Default Applications] are touched.
set -eu
list=$2
ours=WordpadPlusPlus.desktop
# PDF files have an entry of their own, with its icon.
paper=WordpadPlusPlus-PDF.desktop
types="application/vnd.openxmlformats-officedocument.wordprocessingml.document
application/vnd.oasis.opendocument.text
application/rtf
application/onenote
text/markdown
application/pdf"

# A link stays one: the file it leads to is changed.
if [ -L "$list" ]; then list=$(readlink -f "$list"); fi
if [ ! -e "$list" ]; then
    [ "$1" = add ] || exit 0
    mkdir -p "$(dirname "$list")"
fi
# Beside it, so that it takes its place at once. A list that can't be read
# stops this here, with nothing changed.
new=$(mktemp "$(dirname "$list")/.wordpad-XXXXXX")
trap 'rm -f "$new"' EXIT
old=/dev/null
if [ -e "$list" ]; then
    old=$list
    # With its owner and who can read it.
    cp -p "$list" "$new"
else
    chmod 644 "$new"
fi
awk -v what="$1" -v ours="$ours" -v paper="$paper" -v types="$(echo "$types" | tr '\n' ' ')" '
    function trim(s) { gsub(/^[ \t]+|[ \t\r]+$/, "", s); return s }
    function entry(type) { return type == "application/pdf" ? paper : ours }
    # An earlier version had one for all.
    function is_ours(s) { return s == ours || s == paper }
    # What is missing goes to the start of the section.
    function put(  i) {
        for (i = 1; i <= n; i++) if (!(want[i] in set) && !(want[i] in refused)) print want[i] "=" entry(want[i])
        done = 1
    }
    BEGIN { n = split(types, want, " "); for (i = 1; i <= n; i++) mine[want[i]] = 1 }
    # First, what is set there and where the user took Wordpad++ away.
    !second {
        if ($0 == "-- again --") { second = 1; here = ""; next }
        line = trim($0)
        if (line ~ /^\[/) { here = line; next }
        at = index(line, "=")
        if (!at || line ~ /^#/) next
        type = trim(substr(line, 1, at - 1))
        if (here == "[Default Applications]") set[type] = 1
        if (here == "[Removed Associations]") {
            m = split(substr(line, at + 1), all, ";")
            for (i = 1; i <= m; i++) if (is_ours(trim(all[i]))) refused[type] = 1
        }
        next
    }
    {
        line = trim($0)
        if (line ~ /^\[/) {
            here = line
            print
            if (what == "add" && here == "[Default Applications]" && !done) put()
            next
        }
        at = index(line, "=")
        type = trim(substr(line, 1, at - 1))
        value = trim(substr(line, at + 1))
        if (what == "remove" && here == "[Default Applications]" && (type in mine) && is_ours(substr(value, 1, length(value) - (value ~ /;$/)))) next
        print
    }
    END { if (what == "add" && !done) { print "[Default Applications]"; put() } }
' "$old" - "$old" > "$new" <<'END'
-- again --
END
if [ "$1" = remove ] && ! grep -qv '^\[Default Applications\]$\|^[[:space:]]*$' "$new"; then
    # Nothing else was in it.
    rm -f "$list"
elif ! cmp -s "$new" "$old"; then
    mv -f "$new" "$list"
fi
