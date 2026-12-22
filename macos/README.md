# Wordpad++ for macOS

Wordpad++ runs on Macs with Apple silicon (M1 or later) and macOS 11 Big Sur or later. It uses the same GTK 4 interface as the Linux version, with GTK and the libraries it needs inside `Wordpad++.app`.

## Install

1. Download `Wordpad-plus-plus-0.7-macos-arm64.zip` and open it to get **Wordpad++**.
2. Move **Wordpad++** to your Applications folder.
3. The app is not notarized by Apple, so macOS blocks the first start. Open it once, then go to **System Settings → Privacy & Security** and choose **Open Anyway** beside the message about Wordpad++. On macOS 14 and earlier you can instead Control-click the app and choose **Open**.

## On a Mac

- Shortcuts use Command instead of Ctrl: ⌘S saves, ⌘P prints, ⌘-click opens a link and ⌘-scroll zooms.
- Settings, recent documents and drafts are kept in `~/Library/Application Support/Wordpad++`.
- **Print** offers **Print to File** (PDF or PostScript). Print the PDF from Preview, or use **Export PDF**.
- Fonts come from the Mac's font folders. Windows fonts such as Calibri are used when installed (for example with Microsoft Office); otherwise similar Mac fonts stand in.

## Build

To build on a Mac with Homebrew: `brew install gtk4 pkg-config`, then `cargo build --release` and run `target/release/wordpad-plus-plus`.

To cross-compile on Linux and make the app, run `macos/build-on-linux.sh` from the source root. It gets conda-forge's macOS GTK 4 with micromamba, builds with cargo-zigbuild, collects the 54 libraries and GTK modules the program loads into the app, and signs every part ad-hoc with rcodesign, since Apple silicon runs only signed code. `loaders.cache.in` lists GTK's image loaders; the app fills in their location when it starts.
