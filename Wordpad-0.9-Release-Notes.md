# Wordpad++ 0.9

## New

- **Sync.** **File → Sync**, under Encryption, keeps a folder named Ditto the same on your computers and phones, through Syncthing, a separate program. **Create code** finds a way that works, over the internet if you set a STUN server, on your network or on this computer. It shows a code that connects the two with nothing to accept on either: as 13 or 18 emojis to copy, as a square to scan, or in full. If the STUN server is away for a while, the same code goes on working on your network or this computer. A browser with the HTML version can connect too, also over the internet with a STUN server that you type. A phone scans a square and you allow it. Your other Syncthing folders stay as they are. See [Sync](README.md#sync).
- **Syncthing with one check mark.** The Windows installer can download Syncthing and set it up. It never touches one you have. If Syncthing is installed but not running, choosing Sync offers to start it.
- **Open documents show changes made elsewhere.** When a synced change or another program changes the file, the window shows it within a few seconds. Unsaved changes stay, and saving asks which to keep. See [Changes made elsewhere](README.md#changes-made-elsewhere).
- **Two devices can change a file at once, and both versions stay.** Syncthing's conflict copies in Ditto are taken in: as a version of a document, as pages of a OneNote notebook, or as a note of its own in a vault. One that can't be stays where it is, and Wordpad++ says so. See [Sync](README.md#sync).
- **File types open in Wordpad++.** DOCX, ODT, RTF, OneNote files and Markdown open in it on Windows and Linux, also when Word, OneNote or LibreOffice is installed. A program you chose yourself still wins. Text files keep their program and list Wordpad++ under Open with.

## Changed

- **The Linux version needs a processor with x86-64-v3 (AVX2)**, from about 2013 (Intel) or 2015 (AMD) on.
- **OneNote notebooks open and save faster.** Opening a large notebook, or saving a change to one of its pages, takes about 30% less time. A paragraph with very many formatting changes no longer slows a save down.

## Fixed

- **An edit by another program could be lost during a save.** If a file was in use when you saved, Wordpad++ waited, and could then replace a change made in the meantime. It now checks what the file holds right before replacing it, and leaves the other version alone.
- **Pages deleted by another program came back.** If you had changed such a page, saving put it back without asking. Save now asks first. Auto save leaves the notebook as it is and keeps your changes in a recovery copy. A section deleted from a package stays deleted too.
- **OneNote couldn't find a notebook saved as a folder.** Its index had a wrong checksum, so OneNote offered to open the folder instead. New notebooks have the right one, and saving a change to an older one corrects it.
- **Emoji search missed names with a hyphen or a colon**, such as "star-struck".
- **On Linux, the window's close button needed two clicks** with newer versions of GTK.
