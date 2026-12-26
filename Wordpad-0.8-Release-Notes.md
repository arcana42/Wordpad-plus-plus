# Wordpad++ 0.8

December 26, 2026 · Windows x64 and Linux x86-64

Wordpad++ 0.8 encrypts documents and OneNote notebooks with a password, saves OneNote files in place without losing what it doesn't show, and leaves the Obsidian syntax in your notes alone. It also asks before a save replaces what another window or program wrote. These notes cover the changes since Wordpad++ 0.7.

## Changed from 0.7

- **Other documents can no longer be saved as Markdown or as an Obsidian vault.** Vaults and Markdown files can still be saved in every other format, and a Markdown file as another Markdown file. An open vault can't be saved as a second vault.
- **Save** (Ctrl+S) writes a OneNote section, notebook or package back to its own files. In 0.7 it asked for a new file.
- Line breaks inside a paragraph of an Obsidian note show as line breaks, as in Obsidian. They were joined into one line.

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
- The same notebook can be open in two windows. Changes to different pages are all kept. If the page you changed was also changed elsewhere, **Save** asks first, and if you replace it, the other version stays in **File → Versions**. Auto save never replaces such a page; it keeps your changes as a recovery copy.
- Saving keeps everything else in a section. Only what you changed on a page is written anew; the rest stays as OneNote had it, whether Wordpad++ shows it or not. **Save as** in a OneNote format takes it along as well. Before, saving rebuilt the whole section from what Wordpad++ shows, and on Windows attached files were reduced to their names.
- The file's previous contents are still kept in the `History` folder beside `settings.txt`, except when a password is being added.

## Tags, recordings and page history

- **Tags** show as symbols in front of their text, such as ☐, ☑, ★ and ❓. Click a check box to check it. The list menu and Ctrl+1, Ctrl+2 and Ctrl+3 add To Do, Important and Question tags, as in OneNote.
- **Recordings** show by name and play with a double click in your usual player. Sound and video files you add are saved as recordings.
- **File → Versions** lists the versions of the page shown, from its OneNote file, with dates and authors. Choose one to see it, and save to restore it. Saving a changed page adds the page as it was to its history.

## Obsidian and Markdown

- What you don't edit in a note stays exactly as it is written: tags, callouts, comments, formulas, footnotes, HTML, code block languages, and the style of lists and tables. In a paragraph you edit, only the part you change is written anew. In 0.7, saving an edited note could turn `#tag` into `\#tag` and break callouts.
- `#tag`, `[[note]]` and `$formula$` that you type work as Obsidian syntax.
- Files embedded in a note are saved to the vault's attachment folder. They were left out.
- On Linux, saving a changed note no longer closes Wordpad++ with an error.
- After you save a vault as another document, such as a DOCX, **Save** writes to that document. It still wrote to the vault's notes.
- Renaming notes and folders no longer renames others along the way or overwrites a note with the same name. If a rename can't be finished, the vault stays as it was.
- A Markdown file opens its Obsidian vault when it is in one, and as text otherwise. A note its vault can't show now opens as text too, instead of an error or another note.

## Safer saving and version history

- If another program changed, moved or deleted a document since you opened it, **Save** asks before writing. In 0.7 it replaced the other program's changes without a word. Auto save doesn't write over them either, and keeps your changes as a recovery copy. Files are compared by their contents as well as by time and size.
- On Windows, saving waits a moment for a file that another window or program is reading, instead of failing at once.
- The first save of a document also keeps what the file held before, so you can go back to the original from **File → Versions**.
- Emptying a Markdown file is kept as a version too.

## Pictures, RTF and emoji

- JPEG XL pictures with a color profile open. Some gave the error "color management system is not available".
- An ODT with a JPEG XL picture also holds a PNG copy, so LibreOffice shows it instead of a blank space.
- On Linux, RTF files show the pictures that Word and LibreOffice put in them, and text in Cyrillic and other non-Western encodings is readable. A character after some symbols is no longer dropped.
- On Windows, right-clicking right after you insert an emoji opens the emoji picker again. For a moment the click was ignored, and what you typed to search went into the document.

## Installer and file dialogs

- The Windows installer associates .md and .onetoc2 files with Wordpad++, so a double click opens them there, unless you chose another program for them in Windows. Markdown files now have the purple quill, like OneNote files.
- When an earlier version is installed, Setup offers its folder and updates it there.
- On Linux, saving under a name that gets its extension added asks before it replaces an existing file.
- In the source, `linux/install.sh` can be run directly.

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

The macOS app (Apple silicon) is not part of this GitHub release. [macos/README.md](macos/README.md) explains how it is built from the source.

## Verifying downloads

Each download is signed with the Wordpad++ release signing key, `RELEASE-KEY.asc` in the repository, fingerprint `F90F 8B21 C408 F3A1 DAB1  96B4 FD87 8E02 655B CD73`. `SHA256SUMS` lists the SHA-256 checksums and has its own signature, `SHA256SUMS.asc`.

~~~sh
gpg --import RELEASE-KEY.asc
gpg --verify Wordpad-plus-plus-0.8-installer.exe.sig Wordpad-plus-plus-0.8-installer.exe
gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum --check --ignore-missing SHA256SUMS
~~~

## Validation and limits

This build:

- The Windows version was tested with Wine on Linux, not on Windows itself. That includes the installer package, installing it new and over 0.7, but not the setup wizard. The Linux version was tested on Linux.
- Saving from two windows was tested with sections, notebooks and packages, but not with a notebook that OneNote has open at the same time.
- An ODT with JPEG XL pictures showed them in LibreOffice 24.2, with the right colors.

Earlier 0.8 builds, not repeated with this one:

- Encrypted ODT and DOCX files opened in LibreOffice 24.2 and 26.2, and the DOCX in msoffcrypto-tool. Encrypted PDFs passed qpdf's check. Files encrypted by LibreOffice 24.2 and 26.2 (ODT with AES-256, DOCX with AES-128) and by msoffcrypto-tool opened in Wordpad++; the Blowfish file tested was made by a script, not by OpenOffice.
- Two sections protected in OneNote for Windows (AES-256) opened with all their pages and pictures, and protected sections saved by Wordpad++ opened in OneNote for Windows.
- Changing every page of nine sections written by OneNote (43 pages, 43 older page versions) left the rest of each page and all its versions as they were.

Not tested in 0.8:

- Encrypted documents in Microsoft Word or Adobe Acrobat.
- Sections saved in place, new tags, recordings and page versions in OneNote. Tags and recordings were tested only with files made by Wordpad++.
- Pen, touch and input method typing in the **Pen color** menu on Windows.
