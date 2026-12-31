#!/bin/bash
# Cross-compile Wordpad++ for Apple Silicon on Linux and make Wordpad++.app
# and its zip. Needs Rust with rust-src, Python 3 with macholib, micromamba,
# Zig (pip install ziglang), cargo-zigbuild and rcodesign (cargo install
# cargo-zigbuild apple-codesign), and glib-compile-schemas and
# gtk-update-icon-cache from the host. Run from the source root:
#   macos/build-on-linux.sh [WORK_DIR]
set -euo pipefail
src=$(pwd); work=$(realpath -m "${1:-target/macos}")
version=$(sed -n 's/^version = "\([0-9]*\.[0-9]*\).*"/\1/p' Cargo.toml | head -1)
prefix=$work/gtk; mkdir -p "$work"
# conda-forge's osx-arm64 GTK 4, built to be relocated into the app.
if [ ! -f "$prefix/lib/libgtk-4.1.dylib" ]; then
    MAMBA_ROOT_PREFIX=$work/mamba micromamba create -y -q -p "$prefix" --platform osx-arm64 -c conda-forge \
        "gtk4>=4.8" glib pango cairo gdk-pixbuf graphene librsvg adwaita-icon-theme hicolor-icon-theme || true
    # (Its post-link scripts are macOS programs and fail here; make-app.py
    # compiles the schemas and icon caches instead.)
fi
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_PATH= PKG_CONFIG_LIBDIR=$prefix/lib/pkgconfig
export MACOSX_DEPLOYMENT_TARGET=11.0 RUSTC_BOOTSTRAP=1
export CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="-Zlocation-detail=none -C link-arg=-Wl,-rpath,@executable_path/../Resources/lib"
cargo zigbuild --release --locked --target aarch64-apple-darwin -Zbuild-std=std,panic_abort --target-dir "$work/target"
python3 macos/make-app.py "$work/target/aarch64-apple-darwin/release/wordpad-plus-plus" "$prefix" "$src" "$work" "$version"
(cd "$work" && rm -f "Wordpad-plus-plus-$version-macos-arm64.zip" && python3 -c '
import os, sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for root, dirs, files in os.walk("Wordpad++.app"):
        for name in sorted(dirs) + sorted(files):
            p = os.path.join(root, name)
            info = zipfile.ZipInfo.from_file(p)
            info.create_system = 3
            if os.path.isdir(p):
                z.writestr(info, b"")
            else:
                info.compress_type = zipfile.ZIP_DEFLATED
                z.writestr(info, open(p, "rb").read())
' "Wordpad-plus-plus-$version-macos-arm64.zip")
echo "$work/Wordpad-plus-plus-$version-macos-arm64.zip"
