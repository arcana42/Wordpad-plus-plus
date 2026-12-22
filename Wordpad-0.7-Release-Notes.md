# Wordpad++ 0.7

December 22, 2026 · Windows x64 and Linux x86-64

Wordpad++ 0.7 adds JPEG XL pictures, a version history for every document, an emoji picker on right-click, and opens any UTF-8 text file, from logs to source code. These notes cover the changes since Wordpad++ 0.6.

## Version history

- The right side of the **File** menu has a **Recent | Versions** switch. **Versions** lists earlier copies of the open document, newest first, with when each was kept and whether a save or Auto save kept it. The switch is remembered.
- Every successful save keeps a version. Auto save also keeps one, at most every five minutes, while there are unsaved changes. A copy identical to the newest one is not kept twice.
- Choosing a version opens it in place of the document as unsaved changes, titled for example *report.docx (version from Dec 20, 9:41 PM)*. Save to put it back (that save becomes a version too), or close without saving to keep the current file. Press **1–7** in the File menu to open one of the first seven.
- Each document keeps up to 100 versions and 256 MiB; past that the oldest Auto save versions go first. Versions are kept for single documents: DOCX, ODT, RTF, Markdown and text files. OneNote notebooks, Obsidian vaults and PDF exports have none.
- Versions are stored locally in a `History` folder beside `settings.txt`, one folder per document. They are not encrypted.

## Emoji picker

- Right-click the document or a notebook text box to open an emoji picker with every emoji the system font can show, in nine categories plus **Recently used**, with search by name and shortcode. Click an emoji or press Enter to insert it in place of the selection, and **Ctrl+Z** to undo it. The emoji picker's bottom row is now Screen Clipping (below).
- Type to search, use the arrow keys to move, Tab or the category icons to jump between categories, and Esc to clear the search or close. **Shift+F10** or the Menu key opens it at the cursor.
- On Windows the picker draws emoji in color with Direct2D and DirectWrite Emoji in the document are drawn in color too: Rich Edit shows them in one color, so Wordpad++ draws the ones in view again in color, over whatever is behind them (paper, highlight or selection). Printing still shows them in one color. Windows 11 offers emoji up to version 15.0, Windows 10 up to 12.0. Country flags are left out because Windows shows them as letters. Linux and macOS use the GTK emoji chooser, which adds skin tones.
- The picker replaces the old right-click menu. Cut, Copy, Paste, Undo, Find and Font remain on the ribbon and their shortcuts, and **Horizontal line** has moved to **Insert → Object**. In a Windows table, right-click still opens the table menu.

## Screen Clipping and drawing on notebook pages

- A **Screen Clipping** button sits at the bottom right of the emoji picker, with the name of the emoji you point at on the left. It puts part of the screen into the document as a picture, at the cursor, or on the page in a notebook. The clipping starts at three quarters of the width there is for it (the text's width in a document, the page in a notebook), keeping its shape. On Windows, Wordpad++ steps aside and shows the screen frozen and dimmed; drag across the area you want, or press Esc to cancel. Linux uses the desktop's screenshot tool (the Screenshot portal) and macOS uses the system's, both of which let you choose the area.
- In a notebook, **Draw** now draws right on the page instead of opening the drawing canvas. Click **Draw** and drag to draw, over text boxes too. It also opens **Pen color**, the same swatches and **More colors…** as the highlighter, to change the pen; each stroke keeps its color. Before a color is chosen the pen is a blue that reads on light and dark pages. Start typing, click **Draw** again or press Esc to stop. The strokes become one transparent picture placed on the page, which moves, resizes and saves like any placed picture. **Ctrl+Z** takes the last stroke away. In documents, Draw still opens the canvas.
- Drag a picture's bottom right corner to resize it, keeping its shape: placed pictures in notebooks, pictures in a notebook page's text and pictures in documents. A chosen picture shows a small square on that corner, which can also be taken from just outside the picture and is as easy to hit at any display scale. Resizing is one step for **Ctrl+Z**.
- **Ctrl+C**, **Ctrl+X** or the ribbon's Copy and Cut copy the chosen placed picture. A picture copied on its own goes to other programs as a picture (a bitmap and, on Windows, a PNG with transparency), so it pastes into image editors and chat apps.
- The emoji picker's scroll bar can be dragged, and grows under the pointer. The emoji under the pointer is highlighted and named while the list scrolls, and only the parts that change are drawn again.
- Neon orange takes dark yellow's place in the highlighter colors, so it is also a pen color.

## JPEG XL pictures

- **Image** and notebook pictures accept JPEG XL (.jxl) alongside PNG and JPEG, on every platform. Wordpad++ decodes them without any extra software, with color management to sRGB, transparency and a limit of 64 megapixels.
- ODT documents and Obsidian vaults keep the original .jxl file, so nothing is lost when you save. DOCX, RTF and OneNote don't support JPEG XL, so they store a PNG copy. Opening an ODT or a vault note with a JPEG XL picture shows it in the editor.

## Open any text file

- Any file of UTF-8 text now opens as plain text: `.log`, `.ini`, `.csv`, `.json`, source code, or files without an extension. Saving writes it back as UTF-8 text under its own name, and saving a text file back to itself no longer asks whether to keep text only. A file that isn't UTF-8 text gets a message saying so instead of opening garbled.
- The Windows open dialog has **All files**. The installer's Documents option lists Wordpad++ under **Open with** for every file type. The Linux desktop entry adds common text types (logs, CSV, JSON, XML, YAML, INI, shell and source files), and the macOS app offers itself in **Open With** for any file.

## Auto save, the sidebar and menus

- With **Auto save** on, New, Open and closing the window no longer ask whether to save. A document with a file is saved to it, and what the file held before stays in its version history. Work that can't be saved without a question (an untitled document, a read-only OneNote file, an earlier version you opened, or a save that would simplify the document or drop RTF layout) keeps its recovery copy, which opens again the next time you start Wordpad++. With Auto save off, Wordpad++ asks as before.
- In the notebook sidebar, pages are as wide as the Table of Contents' rows, rounded on every corner and clear of the page edge, in light and dark mode. The page under the pointer lights up like a hovered Table of Contents row.
- In dark mode the Table of Contents tab and the sidebar rows that are selected or pointed at are a softer charcoal, and the rows have squarer corners. The selected page has a blue outline, or a blue left edge in the Table of Contents.
- The ribbon has no divider lines; only the notebook tabs do.
- The font and font size boxes in the ribbon look like the heading style button: no box behind them, and a blue arrow.
- Ribbon menus are as wide as their longest entry. The font size menu, for example, is about half as wide as before.

## Downloads

| Platform | File | Use |
| --- | --- | --- |
| Windows x64 | Wordpad-plus-plus-0.7-installer.exe | Per-user setup wizard with shortcut and file type options, repair and removal |
| Windows x64 | Wordpad-plus-plus-0.7.exe | Run the application directly without registering file types |
| Linux x86-64 | wordpad-plus-plus-0.7-linux-x86_64.tar.xz | Extract and run ./wordpad-plus-plus or run ./install.sh to add a desktop entry and icons |

Every download has a GPG signature (`.sig`); see [Verifying downloads](#verifying-downloads). The Windows binaries are not Authenticode-signed, so SmartScreen may ask before running them. The 0.7 installer replaces an installed 0.6. Settings, recent documents and drafts are kept, because they live in your profile.

| Option | Icon | File types |
| --- | --- | --- |
| Documents | Blue quill | .docx, .rtf, .odt, .md, and Open with for all other files |
| OneNote | Purple quill | .one, .onepkg, .onetoc2 |

The Linux executable targets glibc 2.34 or later and GTK 4.8 or later.

The macOS app (Apple silicon) is not part of this GitHub release. The source and patches include the macOS port, and [macos/README.md](macos/README.md) explains how the app is built.

## Verifying downloads

Each download is signed with the Wordpad++ release signing key, `RELEASE-KEY.asc` in the repository, fingerprint `F90F 8B21 C408 F3A1 DAB1  96B4 FD87 8E02 655B CD73`. `SHA256SUMS` lists the SHA-256 checksums and has its own signature, `SHA256SUMS.asc`.

~~~sh
gpg --import RELEASE-KEY.asc
gpg --verify Wordpad-plus-plus-0.7-installer.exe.sig Wordpad-plus-plus-0.7-installer.exe
gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum --check --ignore-missing SHA256SUMS
~~~

## Patch from 0.6

The two Git patches contain the same changes, including the macOS port that shipped with the 0.6 downloads. Use the one matching your repository's object format: run `git rev-parse --show-object-format` in a clean checkout of 0.6 (commit `ec496601c197b4e1939b44ff0710657d093d4927c8d47ce08e0683a6df6acf6d`). For `sha256`:

~~~sh
git apply --check Wordpad-plus-plus-0.6-to-0.7.patch
git apply Wordpad-plus-plus-0.6-to-0.7.patch
~~~

For `sha1`, use `Wordpad-plus-plus-0.6-to-0.7-sha1.patch` in both commands. The patch changes source files only, not an installed copy of Wordpad++.

## Validation and limits

- The Linux tests passed (70, including new checks for JPEG XL pictures in the editor and in ODT, opening and saving a .log file, version history in the File menu, the emoji picker with its Screen Clipping button, drawing on notebook pages in each pen color, clippings at three quarters of the width, resizing and copying pictures and Auto save keeping changes without asking).
- The Windows test suite was run from Linux: 113 tests passed, including new ones for JPEG XL, UTF-8 files, version history from saves, the Versions pane, opening a version, Auto save keeping changes on New and Close, right-clicks reaching the emoji picker, color emoji in the document, menu widths, Screen Clipping and its size, drawing on notebook pages with the pen colors, resizing pictures by their corner in notebooks and documents, copying a placed picture, and the picker's search, categories, keyboard and color drawing. The 13 that failed there fail the same way on 0.6, so they come from the test setup rather than Wordpad++. How emoji look on real Windows, in the picker and in the document, hasn't been checked for this build, and neither has Screen Clipping on real Windows (or with the Linux portal or on a Mac), nor resizing and copying pictures on real Windows, where Rich Edit also draws its own frame around a chosen picture in the text.
- The macOS app was cross-compiled on Linux for Apple silicon and has not been run on a Mac.
- Installing with the wizard on Windows and the new **Open with** entries remain unverified on real Windows for this build.
