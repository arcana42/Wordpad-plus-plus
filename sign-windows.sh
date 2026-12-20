#!/bin/sh
# Signs a Windows build of Wordpad++ from Linux or macOS with osslsigncode:
# a SHA-256 file digest and a SHA-256 RFC 3161 timestamp, the same as
# build.ps1 on Windows.
#
#   WPP_SIGN_PFX=cert.pfx [WPP_SIGN_PFX_PASSWORD=...] ./sign-windows.sh Wordpad++.exe
#
# WPP_SIGN_TIMESTAMP overrides the timestamp server; "none" leaves the
# signature without a timestamp, for testing only (it stops being valid when
# the certificate expires).
set -eu

file=${1:?usage: sign-windows.sh Wordpad++.exe}
pfx=${WPP_SIGN_PFX:?set WPP_SIGN_PFX to the .pfx file holding the code signing certificate}
timestamp=${WPP_SIGN_TIMESTAMP:-http://timestamp.digicert.com}
command -v osslsigncode >/dev/null || {
    echo "osslsigncode is needed: install it from your package manager." >&2
    exit 1
}

set -- -pkcs12 "$pfx" -h sha256 -n "Wordpad++" -i "https://github.com/arcana42/Wordpad-plus-plus"
if [ -n "${WPP_SIGN_PFX_PASSWORD:-}" ]; then
    set -- "$@" -pass "$WPP_SIGN_PFX_PASSWORD"
fi
if [ "$timestamp" != none ]; then
    set -- "$@" -ts "$timestamp"
fi

signed="$file.signed"
rm -f "$signed"
if ! osslsigncode sign "$@" -in "$file" -out "$signed" || [ ! -s "$signed" ]; then
    rm -f "$signed"
    echo "Signing failed. If the timestamp server ($timestamp) cannot be reached," >&2
    echo "check the network or set WPP_SIGN_TIMESTAMP to another RFC 3161 server." >&2
    exit 1
fi
mv "$signed" "$file"
# The digest and its check, the signer and the timestamp. Whether the signer
# is trusted is for Windows to decide, so that part is not shown here.
osslsigncode verify -in "$file" 2>/dev/null |
    grep -E "Message digest algorithm  :|Current message digest|Calculated message digest|Subject:|Timestamp|Signing time" |
    sort -u || true
echo "Signed $file with SHA-256"
