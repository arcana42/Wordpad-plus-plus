# Wordpad++ 0.8

December 23, 2026 · Windows x64 and Linux x86-64

Wordpad++ 0.8 encrypts documents and OneNote notebooks with a password, and saves OneNote files without losing what it doesn't show. These notes cover the changes since Wordpad++ 0.7.

## Encryption

- **File → Encryption**, under Auto save, protects the open document. Checking it asks for a password twice, and the file is encrypted from the next save on. Choose it again and save to remove the password. Wordpad++ cannot recover a forgotten password.
- Saving always uses AES-256:
  - **ODT** the way LibreOffice 24.8 and later do it by default ("wholesome" encryption): the whole package at once with AES-256-GCM, and a key derived by Argon2id.
  - **DOCX** with Office's agile encryption: AES-256, SHA-512 and an integrity check.
  - **PDF** exports made while Encryption is on, with the same password: AES-256 as in PDF 2.0 (revision 6).
- **OneNote** notebooks, sections and packages are saved with OneNote's own password protection on every section, with AES-256 as in current OneNote versions. Sections protected in OneNote open with their password, AES-128 ones from older versions too; they are decrypted in memory only.
- Opening an encrypted ODT or DOCX asks for its password. Weaker, older encryption opens too: ODF files encrypted entry by entry with AES or Blowfish, and DOCX files with AES-128 or AES-192. Saving one upgrades it to AES-256.
- Auto save drafts and the version history of an encrypted document are encrypted with its password. The first encrypted save also encrypts the versions kept before.
- RTF, plain text, Markdown and Obsidian files can't be encrypted. While Encryption is on, Wordpad++ refuses to save to them instead of writing a readable copy.
- In a notebook, all sections get the same password. A section with a different one shows a page saying so; Save leaves its file as it is. Section names, colors and order stay readable, as in OneNote.

## Saving OneNote notebooks

- **Save** (Ctrl+S) now writes an opened section, notebook or package back to its own files instead of asking for a new one. In a notebook, only the sections you changed are written. **Save as** makes a new file, as before.
- With Auto save on, changes to a notebook are saved to it when you close it or open something else.
- Saving keeps everything else in a section. Only what you changed on a page is written anew; the rest stays as OneNote had it, whether Wordpad++ shows it or not. **Save as** in a OneNote format takes it along as well. Before, saving rebuilt the whole section from what Wordpad++ shows, and on Windows attached files were reduced to their names.
- The file's previous contents are still kept in the `History` folder beside `settings.txt`, except when a password is being added.

## Tags, recordings and page history

- **Tags** show as symbols in front of their text, such as ☐, ☑, ★ and ❓. Click a check box to check it. The list menu and Ctrl+1, Ctrl+2 and Ctrl+3 add To Do, Important and Question tags, as in OneNote.
- **Recordings** show by name and play with a double click in your usual player. Sound and video files you add are saved as recordings.
- **File → Versions** lists the versions of the page shown, from its OneNote file, with dates and authors. Choose one to see it, and save to restore it. Saving a changed page adds the page as it was to its history.

## Markdown and the Windows installer

- A Markdown file opens its Obsidian vault when it is in one, and as text otherwise. A note its vault can't show now opens as text too, instead of an error or another note.
- The installer associates .md and .onetoc2 files with Wordpad++, so a double click opens them there, unless you chose another program for them in Windows. Markdown files now have the purple quill, like OneNote files.

## Drawing on notebook pages

- Ink and placed pictures show in dark mode on Windows, where they were missing, and also on light pages with emoji or horizontal lines. Black and other dark ink is shown lighter on dark pages; the file keeps the real color.
- The **Pen color** menu closes as soon as you draw or type. It could stay open when typing with an input method or the touch keyboard, pressing Space or Enter, or drawing with a pen or finger; in the Linux and macOS version, also when you clicked elsewhere in the window.
- On Windows, stopping Draw with its button returns the cursor to the text box you were typing in.

## Downloads

| Platform | File | Use |
| --- | --- | --- |
| Windows x64 | Wordpad-plus-plus-0.8-installer.exe | Per-user setup wizard with shortcut and file type options, repair and removal |
| Windows x64 | Wordpad-plus-plus-0.8.exe | Run the application directly without registering file types |
| Linux x86-64 | wordpad-plus-plus-0.8-linux-x86_64.tar.xz | Extract and run ./wordpad-plus-plus or run ./install.sh to add a desktop entry and icons |

Every download has a GPG signature (`.sig`); see [Verifying downloads](#verifying-downloads). The Windows binaries are not Authenticode-signed, so SmartScreen may ask before running them. The 0.8 installer replaces an earlier version. Settings, recent documents and drafts are kept, because they live in your profile.

| Option | Icon | File types |
| --- | --- | --- |
| Documents | Blue quill | .docx, .rtf, .odt, and Open with for all other files |
| OneNote and notes | Purple quill | .one, .onepkg, .onetoc2, .md |

The Linux executable targets glibc 2.34 or later and GTK 4.8 or later.

The macOS app (Apple silicon) is not part of this GitHub release. The source and patches include the macOS port, and [macos/README.md](macos/README.md) explains how the app is built.

## Verifying downloads

Each download is signed with the Wordpad++ release signing key, `RELEASE-KEY.asc` in the repository, fingerprint `F90F 8B21 C408 F3A1 DAB1  96B4 FD87 8E02 655B CD73`. `SHA256SUMS` lists the SHA-256 checksums and has its own signature, `SHA256SUMS.asc`.

~~~sh
gpg --import RELEASE-KEY.asc
gpg --verify Wordpad-plus-plus-0.8-installer.exe.sig Wordpad-plus-plus-0.8-installer.exe
gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum --check --ignore-missing SHA256SUMS
~~~

## Patch from 0.7

The two Git patches contain the same changes. Use the one matching your repository's object format: run `git rev-parse --show-object-format` in a clean checkout of 0.7 (commit `28c0f73a53989ebe73974e9a05d26770f78a605c687bbc9604144d3ef5a77ca5`). For `sha256`:

~~~sh
git apply --check Wordpad-plus-plus-0.7-to-0.8.patch
git apply Wordpad-plus-plus-0.7-to-0.8.patch
~~~

For `sha1`, use `Wordpad-plus-plus-0.7-to-0.8-sha1.patch` in both commands. The patch changes source files only, not an installed copy of Wordpad++.

## Validation and limits

- Encrypted ODT and DOCX files from Wordpad++ opened in LibreOffice 24.2 and 26.2, and the DOCX in msoffcrypto-tool. Encrypted PDFs passed qpdf's check. Files encrypted by LibreOffice 24.2 and 26.2 (ODT with AES-256, DOCX with AES-128) and by msoffcrypto-tool open in Wordpad++; the Blowfish file tested was made by a script, not by OpenOffice.
- Two sections protected in OneNote for Windows (AES-256) opened in Wordpad++ with all their pages and pictures. Protected sections saved by Wordpad++ opened in OneNote for Windows. Saving back over a notebook that OneNote also has open hasn't been tested.
- Saving in place was checked on nine sections written by OneNote, 43 pages in all, with 43 older page versions: changing every page left the rest of each page and all its versions as they were, and opening and saving them without changes altered nothing. Sections changed this way, new tags, recordings and page versions haven't been opened in OneNote yet. None of the sections had tags or recordings made in OneNote; those were tested with files made by Wordpad++.
- Encrypted documents haven't been opened in Microsoft Word or Adobe Acrobat for this release.
- The Linux tests passed (91, including new checks of encryption, saving in place, tags and page versions). The Windows test suite was run from Linux: 136 tests passed, and the 13 that failed there fail the same way on 0.7, so they come from the test setup rather than Wordpad++.
- Pen, touch and input method typing in the Pen color menu, and installing with the wizard, haven't been checked on real Windows for this build. The macOS app was cross-compiled on Linux and has not been run on a Mac.
