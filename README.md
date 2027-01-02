# Wordpad++

[Windows setup wizard](setup/README.md)

Wordpad++ is a document and OneNote notebook editor for Windows 10/11 x64, Linux and macOS (Apple silicon), written in Rust. On Windows it uses the Rich Edit control for editing and Windows dialogs for file selection and printing. On Linux it uses GTK 4, Cairo and Pango. Both versions share the native Rust code for DOCX, OpenDocument Text, page layout and PDF. No office suite or PDF printer is required. The [older WordPad sample](https://github.com/pmachapman/WordPad) served as a feature reference. This project does not include its MFC source.

## Application icons

Writer-Indigo-Quill is the default on every system: the icon of the program,
its shortcuts and its installer. Documents have the blue quill, OneNote files
and Markdown notes the purple one, and PDF files the orange one. The shared file
`src/wordpad.ico` is a copy of `icons/Writer-Indigo-Quill.ico`. Keep those
files identical when updating the design, and replace `src/attachment.png`
with the 32-pixel picture from it. That is the icon of attached files.

On Windows, use `build.ps1` to embed the four icons. In a shortcut's
Properties, choose **Change Icon** and browse to **Wordpad++.exe**.
The icons appear in this order, starting at index 0.

1. Writer-Indigo-Quill
2. Writer-Blue-Quill
3. Writer-Orange-Quill
4. Writer-Purple-Quill

On Linux, run `sh linux/install.sh` from this source directory to rebuild
and install the application and its icons. The prebuilt Linux archive also includes all icon sizes in `icons/hicolor`.

## Run

On Windows, run Wordpad-plus-plus-0.9-installer.exe for the setup wizard or launch Wordpad-plus-plus-0.9.exe directly. On Linux, unpack the archive and run it, as described in [Linux](#linux). Use **File → Open** to load a document, drag one file onto the window, or pass the file path as the first command-line argument. Use **File → Save as** to choose a format. New documents default to **OpenDocument Text**.

Any file of UTF-8 text opens as plain text: logs, `.ini`, `.csv`, `.json`, source code or files without an extension. Saving writes it back as UTF-8 text under its own name. A file that isn't UTF-8 text gets a message saying so. The Windows installer and the macOS app list Wordpad++ under **Open with** for every file type, and the Linux packages for every kind of text file.

## Auto save

**File → Auto save** is on by default. It keeps a local recovery copy of unsaved changes, including untitled documents. While you edit, Wordpad++ schedules a checkpoint about every three seconds. With Auto save on, **New**, **Open** and closing the window never ask whether to save: a document with a file is saved to it (its previous contents stay in [version history](#version-history)), and anything that can't be saved without a question (an untitled document, an earlier version you opened, a file or a notebook page that another program or window has changed, moved or deleted since you opened it, or a save that would simplify the document or drop RTF layout) keeps its recovery copy, which opens again the next time you start Wordpad++. With Auto save off, Wordpad++ asks as before, and **Don't save** removes the recovery copy. If Wordpad++ stops unexpectedly or Windows signs out with unsaved changes, the recovery copy is kept.

- **Ctrl+S** still writes the document to disk. The asterisk marks changes that have not been saved to the document. Saving successfully removes the window’s recovery copy.
- After a crash or sign-out, launch Wordpad++ to restore the newest available draft and its text selection. Opening a named file looks for its matching draft. Each window uses its own copy. If several drafts are waiting, open additional Wordpad++ windows to restore them.
- A file changed or moved outside Wordpad++, or one that needed a layout rebuild, can reopen as **Recovered copy of …**. Save it under a new name. A layout rebuild has the same limitations as a regular simplified save.
- A OneNote notebook or Obsidian vault is kept whole: it comes back with its section and page tabs and its placed pictures. If a OneNote notebook's files haven't changed since, Save writes to them as usual; otherwise it is a **Recovered copy of …** and saving it asks where, with OneNote section as the suggested format.
- To discard a draft, turn off Auto save, choose **File → New** and answer **No** to the Save prompt. Opening a different document also prompts before replacing the current work. Turning off Auto save removes the active recovery copy and keeps the editor contents. The setting is remembered on this PC.
- Drafts are stored locally under `%LOCALAPPDATA%\Wordpad++\Drafts`, those of [PDF files](#pdf-files) in its `PDF` folder. They contain document data. The draft of an [encrypted document](#encryption) is encrypted with its password; others are not encrypted. The 64 MiB document limit applies to recovery, too. If the title shows **Auto save failed**, save manually before closing.

## Changes made elsewhere

While a document is open, Wordpad++ notices when another program or device changes its file, and shows the change at the same place in the text.

- **With unsaved changes here,** yours stay. A message says the file changed, and **Save** asks before it replaces the other version, which goes to **File → Versions**.
- **In a notebook or vault,** only the pages that changed are read again. The others, and pages with unsaved changes, stay as they are.
- Undo starts over in a document or page that was read again.

## Encryption

**File → Encryption**, under Auto save, protects the open document with a password. Checking it asks for the password twice; the file is encrypted from the next save on. Choose it again to turn encryption off, and save to write the file without a password. Wordpad++ cannot recover a forgotten password.

Wordpad++ always saves with AES-256:

| Format | How it is encrypted |
| --- | --- |
| ODT | The whole package at once, as LibreOffice 24.8 and later do by default ("wholesome" encryption): AES-256-GCM, with the key derived by Argon2id. |
| DOCX | Office agile encryption, as Microsoft Word does: AES-256 with SHA-512, 100,000 rounds and an integrity check. |
| OneNote (.one, .onetoc2, .onepkg) | Password protection as OneNote does it, on every section: AES-256 with SHA-512 and 100,000 rounds, like current OneNote versions. |
| PDF | AES-256, revision 6 of PDF 2.0, for an [open PDF](#pdf-files) and for a document that is exported while Encryption is on. |

**Opening** an encrypted document asks for its password, and Encryption is then on with that password. Older and weaker files open too: ODF packages encrypted entry by entry with AES or Blowfish, DOCX files with AES-128 or AES-192, in the agile or the Office 2007 form, and OneNote sections with AES-128. Saving one upgrades it to AES-256.

- RTF, plain text, Markdown and Obsidian files can't be encrypted. While Encryption is on, Wordpad++ refuses to save to them instead of writing a readable copy.
- Auto save drafts of an encrypted document are encrypted, and restoring one asks for the password. Canceling keeps the draft.
- The first encrypted save also encrypts the versions already in the document's [version history](#version-history). Copies you made elsewhere, backups and printouts are not affected.
- Password-protected OneNote sections open with their password and are decrypted in memory only. In a notebook, all sections are saved with one password. A section that has a different one than you entered shows a page saying so: **Save** leaves its file as it is, and **Save as** leaves it out. Such a section can be renamed as long as its file is the one that was there when you opened the notebook; if it has changed since, open the notebook again first. As in OneNote, the section names, colors and order stay readable.
- File names, sizes, dates, the recent documents list and the version history's folder names are not hidden.

## Sync

**File → Sync**, under Encryption, keeps a folder named **Ditto** the same on your computers and phones. [Syncthing](https://syncthing.net) does the syncing. It is a separate program that every device needs. The Windows installer can set it up for you. On Linux, install the package `syncthing`; on a phone, a Syncthing app. While Wordpad++ can't find it, Sync is grayed out and says why. If it is installed but not running, choosing Sync offers to start it.

Choose the folder and select **Create code**. Wordpad++ tries the local network, then this computer. Entering a STUN server adds a first attempt via that server. Refreshing a code replaces the previous invitation. **Disable LAN access** stops LAN sharing through the desktop browser listener. If Windows asks, allow access only on a trusted network.

With a STUN server set, a code stays one for the Internet. While that server can't be reached, the window shows the same code for the local network, or for this computer if LAN access is off, and says why. The secret is the same, so what you shared before works again as soon as the server is back and the mapped address is unchanged. The code still connects one device only, whichever way it comes.

The 13 emojis encode all 128 bits of the pairing secret. On a LAN the desktop shows the host separately. Select **Copy emojis + IP** to include the @address, or enter the 13 emojis in row order followed by that address. Without an address the receiver looks on this computer. The older 16-emoji invitations remain readable. For browser-created invitations use the QR or full code.

**Desktop to HTML over the Internet (experimental)**

1. Enter a STUN server you trust in the desktop Sync window and select **Create code**.
2. When the route says Internet, use **Copy 18 emojis**. Share the entire code privately. The grid has three rows of six symbols.
3. Open Sync in the matching HTML build. Paste the emojis in row order and choose **Connect**. The browser can use its own optional STUN setting. The 18 symbols do not include a server name.
4. Keep the desktop open. If direct contact fails, copy the full code for the manual reply workflow. If the mapped port changes, use a fresh invitation.

The 18 symbols include the entire 128-bit secret, the mapped IPv4 address, the UDP port and four version bits. There is no separate checksum on the emoji secret. The temporary certificate allows only the authenticated identity lookup. The browser reconnects with the permanent certificate fingerprint before starting Sync. There is no central pairing registry or relay. STUN still provides address discovery. Some networks block the direct route. Older HTML builds can use the full code.

With a current HTML build, the smaller desktop QR lets the browser retrieve the desktop identity and expiry after authenticated contact. If a firewall prevents this, use **Copy full code** to access the previous connection flow and any manual reply it offers. Use the full code for older clients as well. Keep the emojis and codes private.

On a phone, open the sync-enabled Wordpad++ HTML page and select **File → Sync → Scan QR**. Aim at the other device’s invitation, include the white border and confirm the device. If the camera is unavailable, choose **QR from photo**. For an HTTPS page on the local network, scan the desktop QR so the browser also gets the local WebRTC details. Live capture requires browser permission and a secure context. Some phones only preview local HTML files. Open the page in a browser that runs JavaScript and supports persistent storage.

A code is for the folder as you approved it. If the folder is moved, paused or shared differently in Syncthing before the code is used, the code is taken back and nobody is connected.

Paste the code on the other device, or scan it there in the HTML version. After pairing, the two devices trust each other and share Ditto. The code works once, for 4 hours, and says itself where this computer is: at all its addresses, or only here. Treat it like a password: whoever uses it first gets the folder. **Cancel code** stops it sooner. You can close the window meanwhile, but keep Wordpad++ open. If you close it, it goes on waiting the next time it is open.

- **A phone.** While no code shows, scan the square with the phone's Syncthing app, choose **Allow** in Wordpad++, and accept the folder Ditto on the phone. Wordpad++ shows the phone's whole ID, to compare with the one in its app.
- **A third computer, and more.** Give each one a code of its own from any computer that has Ditto. It syncs with that computer, which passes changes on to the others while it is on. To have two of them sync directly too, use a code between those two.

After that, choosing Sync turns syncing off and on again. The files stay on every device. The arrow beside it has **Connect a device…** and **Open the synced folder**. It says **waiting** when Sync is on but no other device can sync now, and the Sync window shows how each one is doing. Turning Sync off only pauses it: to stop sharing with a device, take it out of the folder Ditto in Syncthing. What it has already stays on it.

- Ditto is in your user folder (`C:\Users\you\Ditto` or `~/Ditto`) unless you choose another place before it is made. If Syncthing already has a folder with the ID `Ditto`, that one is used where it is. If it was there before or has files in it, Wordpad++ first says what is in it and who has it, and asks. It asks again if the folder is shared differently since, and always before it resumes a paused one. It can't be in OneDrive, in another folder that Syncthing syncs, or where the two programs keep their settings.
- Only what you save in Ditto syncs. Drafts, version history and settings stay on each computer.
- In a Ditto that Wordpad++ made, what another device deletes or replaces is kept in its folder `.stversions`: the last 10 versions of each file, each for up to 30 days. They are as they were, so those from before you encrypted a document aren't encrypted. A Ditto that was there before keeps what it is set to in Syncthing. This is no backup.
- **Several networks, and addresses that change.** The code has all of this computer's addresses, IPv4 and IPv6, and its name. Those of cable and Wi-Fi come first, then a VPN's and those for virtual machines. A browser tries them together, keeps the ones that worked, and asks for the current ones while it is connected. So it finds this computer again when the router gives it another address, by itself within a minute or so. If that happened while the browser was closed and nothing it knows works any more, make a new code here: it stays the same device. IPv6 calls are only taken from your own network.
- **Browsers over the internet.** Most routers let a browser in only after this computer has sent something to it: then the browser shows a reply, and you paste that where a code goes. To never need one, and for a browser that is closed and opened again, forward UDP port 22080 on the router to this computer.
- Your other Syncthing folders, who has them and their settings stay as they are, and so do your devices. If one of the folders changes while a computer is being connected, Wordpad++ says so.
- Wordpad++ only talks to the Syncthing on the same computer, through its control page, also when that uses HTTPS. With a STUN server set it also asks that for this computer's address, and lets browsers in that have a code. It makes no other connections.
- A document that is open when a change comes in shows it within a few seconds, at the same place (see [Changes made elsewhere](#changes-made-elsewhere)).
- If two devices change a file at the same time, the newer one keeps the name, and Syncthing puts the other beside it with `.sync-conflict-` in its name. In Ditto, Wordpad++ takes that copy in when you open the file or have it open:
  - **A document:** the other version goes to **File → Versions**, marked **From another device**. The other computers list it there too, from what Syncthing keeps in `.stversions`.
  - **A OneNote section:** pages that only the other device changed or added are brought in. A page both changed keeps the newer version, and the other becomes a subpage below it.
  - **A note in a vault, or a OneNote package:** the other version becomes a file of its own, such as `Groceries (other version 2026-12-26 14.05).md`.
  - The device that made the copy does this, so that it happens once. If it hasn't after 5 to 15 minutes, as with a phone, another one with Wordpad++ does. Until then, Wordpad++ says that the copy is there and what it is called.
  - A copy that can't be taken in stays where it is, and Wordpad++ says why and tries again. That happens if only one of two OneNote sections has a password, or with files in a vault that aren't notes.

## File and View

**File** opens a two-column menu based on the [WordPad File menu](https://litterapublicschool.com/wp-content/uploads/2022/07/class-2-ch-4-introduction-to-Word-Pad.pdf#page=26). Select **Save as** to open the file dialog, or use its arrow to select a format first. An Obsidian vault or a Markdown file can be saved in any of the formats, but no other document can be saved as a vault or as Markdown. The arrow next to **Print** offers printing, preview and page setup. Select **Recent documents** to return to the list.

The seven most recently opened or saved document paths are stored locally in `%LOCALAPPDATA%\Wordpad++\recent.txt`. Use **Clear recent list** to remove those entries. This leaves the documents in place. Press **1–7** with the File menu open to choose a recent item.

### Version history

The right side of the File menu switches between **Recent** and **Versions**. **Versions** lists earlier copies of the open document, newest first, with the time and whether a save or Auto save kept it. Choosing one opens it in place of the document as unsaved changes, with the date in the title. Save to put that version back, or close without saving to keep the current file. The switch is remembered.

- Every successful save keeps a version, and the first save also keeps what the file held before it. If another program changed the file since you opened it, **Save** asks before replacing it, and the other version is kept here. It also asks if the file was moved or deleted. Auto save keeps one at most every five minutes while there are unsaved changes. A copy identical to the newest version is not kept twice.
- Each document keeps up to 100 versions and 256 MiB. When it runs over, the oldest Auto save versions go first.
- Versions are kept for single documents (DOCX, ODT, RTF, Markdown and text files). OneNote files keep their own versions of each page (see [OneNote](#onenote)). Obsidian vaults and PDF exports have none.
- They are stored locally in `History` beside `settings.txt`, one folder per document. Versions of an [encrypted document](#encryption) are encrypted with its password; others are not encrypted. Delete a document's folder, or the whole `History` folder while Wordpad++ is closed, to remove them.

### Emoji

Right-click the document (or a notebook text box) to open the emoji picker. It has every emoji the system can show, in categories, with search and your recently used emoji first. Click one or press Enter to insert it in place of the selection; **Ctrl+Z** undoes it. Type to search, use the arrow keys to move, Tab to go to the next category and Esc to clear the search or close. **Shift+F10** or the Menu key opens it at the cursor. On Windows emoji are drawn in color with Direct2D, in the picker and in the document; recent emoji are kept in `emoji-recent.txt`. Linux and macOS use the GTK emoji chooser. Inside a Windows table, right-click still opens the table menu. **Horizontal line** is now under **Insert → Object**.

### Screen Clipping

**Screen Clipping**, at the bottom right of the emoji picker (the name of the emoji you point at is on the left), puts part of the screen into the document as a picture: at the cursor in a document, or on the page in a notebook. On Windows, Wordpad++ steps aside and shows the screen frozen and dimmed; drag across the area you want, or press Esc to cancel. On Linux the desktop's own screenshot tool lets you choose the area (through the Screenshot portal, which GNOME, KDE and most desktops provide). On macOS the system's screenshot tool does: drag across an area, or press Space and click a window. The clipping starts at three quarters of the available width (the text's width in a document, the page in a notebook), keeping its shape; drag its corner to resize it. The clipping is a PNG and isn't saved anywhere else.

**Alt+F** and **Alt+V** open File and View. In File and View use the arrow keys or Tab to move, Enter to choose and Esc to go back or close the menu. **View** opens over the page and leaves the formatting tools in place.

## Using the ribbon

The [WordPad ribbon reference](https://www.uc.edu/content/dam/refresh/cont-ed-62/olli/fall-23-class-handouts/refined%200.pdf#page=14) guided the layout. Use **File → Save** or **Ctrl+S** to save. Click the centered-lines icon to choose Align left, Center, Align right or Justify. A check on the left marks the current alignment. A selection that mixes alignments has no check. Undo, Redo and Clear formatting sit beside it. The eraser clears character formatting for selected text or the next text you type. Use the chevron or **Ctrl+F1** to collapse or restore the tools.

| Function | Tools |
| --- | --- |
| Clipboard | Cut, Copy, Paste and a Paste menu with a text-only option (**Ctrl+Shift+V**). |
| Font | Font family, size, H1 heading menu, bold, italic, underline, strikethrough, subscript, superscript, highlighting and text color. Use **Ctrl+[** or **Ctrl+]** to step through sizes. |
| Paragraph | Decrease or increase indent, bullets, decimal, letter and Roman numbering, line spacing and four alignments. Use **View → Paragraph and tabs** to set indents, space before and after, and tab stops in points. Use **Ctrl+1**, **Ctrl+5** and **Ctrl+2** for single, 1.5 and double spacing. |
| Insert | Image, Draw, Table, Date (**Ctrl+Shift+D**), Link (**Ctrl+K**) and Object. Object lists embedded files and shows picture controls when the cursor is in a paragraph with an image. |
| Editing | Find, Replace (**Ctrl+H**), Replace All and Select all. |

Click **A** for the text color palette. Click anywhere on the highlighter to open its palette. The bar underneath shows the selected highlight color. Both tools start with black selected. Yellow is in the bottom-right corner of the highlight palette, and neon orange is in the bottom row. A swatch applies to the selected text or what you type next. **Automatic** resets text color. **No color** clears highlighting. **More colors** opens the Windows color dialog.

Keyboard shortcuts remain active without labels in the menus. Recent documents appear by filename and folder. The status bar starts hidden the first time. Select **View → Status bar** to show it. Wordpad++ remembers that choice.

**View** includes zoom, ruler, status bar, ribbon visibility, paragraph settings and appearance. Word wrap, measurement units and columns each open a submenu. Choose no wrap, wrap to window or wrap to page. Page wrapping limits the editing width to the approximate printable width at the current zoom. The ruler can show inches, centimeters, points or picas.

**Draw** opens a built-in canvas. Choose a pen, sketch with the mouse, then press Insert to anchor a PNG at the current paragraph. Use ODT or DOCX to keep pictures and drawings. In a notebook, **Draw** draws right on the page instead: click it and drag to draw. It also opens **Pen color**, with the highlighter's swatches and **More colors…**, to change the pen; the colors close by themselves as soon as you draw or type. Start typing, click **Draw** again or press Esc to stop; drawing starts again when you click **Draw**. In dark mode, black and other dark ink is shown lighter so it reads on the dark page; the file keeps the real color. The strokes become one transparent picture placed on the page, which you can move, resize or delete like any placed picture; **Ctrl+Z** takes the last stroke away.

**Resizing and copying pictures.** Drag the bottom right corner of any picture to resize it, keeping its shape: in documents, in a notebook page's text, or placed on a notebook page (a chosen placed picture shows a small square there). Click a placed picture and press **Ctrl+C** (or **Ctrl+X**) to copy it; a picture copied on its own pastes into other programs as a picture.

**File → Print → Page setup** changes paper, orientation and margins for the current print session. The native print dialog uses these settings. Composed pages with pictures or multiple columns are scaled to fit the print area. Native preview and PDF export use the imported page size and margins. New documents use US Letter.

## Links

Select a phrase and click **Link** under **Date** or press **Ctrl+K**. Enter the display text and web address, then choose **Insert**. A blank display text uses the address. Inside an existing web link, the same command allows editing or removing it. Ctrl-click a link to review the destination and confirm opening it in your browser. The editor never opens a link on import.

Web links use HTTP or HTTPS. DOCX, ODT and RTF store the destination with the visible label. TXT exports the visible text. The PDF writer draws link text without interactive link annotations. Internal bookmarks, email addresses, local files and other link types can lose their targets on rebuild.

## Headers

The editor displays a read-only summary of the first header above the body, without a label. The summary stays separate from the body and word count. The built-in page preview, print and PDF output show header text, basic formatting, tables and supported pictures. First-page and even-page headers are supported. Complex sections and custom fields may differ from the source.

Footers are ignored. Rebuilding or converting a file omits them. Unchanged or compatible edits in the same format may retain the original footer data in the file, so other editors may still display it.

**H1** applies a heading size and bold weight to the current paragraph or selected paragraphs. Choose **Normal text** to return to regular 12-point text. These are visual styles. They do not create an automatic table of contents.

## Embedded files

Choose **Object → Browse for file…** to insert a copy of a local file as a Windows OLE Package. Files up to 16 MiB can be added. Wordpad++ uses a file name without the source directory. The legacy package format substitutes underscores for non-ASCII characters in the name. The file data stays intact.

- Use **Object** to list embedded items. Choosing a live RTF object selects it in the editor. For an imported DOCX or ODT package, the menu shows stored entries and their details. Choosing an entry does not launch its application.
- Save new embedded files as RTF, DOCX or ODT. RTF provides the most direct Windows object editing. Imported Office objects are preserved in the original package when Wordpad++ can save with the original layout. Rebuilding a document or changing formats can discard those original entries. Use **Save as** to keep a copy.
- PDF and text exports do not carry the embedded file data.

## OneNote

OneNote sections (`.one`), notebooks (the `.onetoc2` table of contents, with the section files beside it) and notebook packages (`.onepkg`) open as notebooks. Section names appear on tabs above the page. The original section colours are saved with the notebook. Sections in section groups are named "Group › Section". When a section has more than one page, its pages appear as tabs on the left, and the window widens to make room for them (unless it is maximized). **View → Ruler** becomes **View → Tabs** to show or hide the tabs. **Ctrl+Page Down** and **Ctrl+Page Up** move between pages. Text formatting, lists, links, tables, pictures and attached files are kept, and ink drawings and handwriting become pictures. If a notebook's table of contents lists no section that is on this computer, Wordpad++ reads the section files in its folder instead. Each page keeps its own undo history while the notebook is open.

**New notebooks.** Choose **File → New → Notebook** (the arrow beside **New**) to start an empty notebook with one section and one page, ready for typing below the page title. **File → New** itself, or **New → Document**, still starts an ordinary document. Saving a new notebook asks for a file name and suggests a OneNote section.

**Typing anywhere.** Click a blank spot on a notebook page and type. Each text area has its own cursor and undo history. Click existing text to edit it. On Windows, press Esc to return to the main text. The OneNote formats keep the areas in place when you reopen the notebook. Linear exports such as plain text put this text after the main paragraphs.

**Inserting pictures.** Click a blank spot on a notebook page and choose **Image**. Pick a PNG, JPEG or JPEG XL picture to place it there. If the cursor is in a separate text area that already contains text, the picture goes below that area. Drag to reposition it. The Windows **Object** menu can resize or remove a selected picture. Use **Ctrl+Z** to undo a picture change. Print preview uses a flowing print layout.

**Placing pictures anywhere.** On a notebook page, press a picture in the text and drag it: it leaves the text and stays wherever you drop it on the page, over the text, as pictures do in OneNote. Click a placed picture to select it (it is outlined), drag it to move it, press Delete to remove it, and Ctrl+Z to undo. Placed pictures scroll and zoom with the page, and the OneNote formats save them at their place on the page. Pictures that OneNote itself placed on a page open where OneNote put them. Other formats keep a placed picture with the page's first paragraph; an Obsidian vault keeps it at the top of its note.

**File → Save as → OneNote notebook** or **OneNote package** saves any document as a notebook, with its files in a folder (`.onetoc2`) or all in one file (`.onepkg`): an ordinary document becomes one section with one page, both named after it, and then opens as a notebook. The file dialog offers the OneNote formats below for any document.

**File → Save** writes a notebook back to the files it was opened from, without asking where. In a notebook folder only the sections with changes are written, and renamed sections keep their place. Only what you changed on a page is written anew. Everything else in the section stays as it was, including what Wordpad++ doesn't show, such as handwriting recognition, text found in pictures, authors and dates, and each page's history. Pages added to the file elsewhere since you opened it stay too. A few sections use a file layout Wordpad++ can't change in place, such as ones downloaded from OneDrive's website; those are written anew from what Wordpad++ shows. As a further safeguard, the file's previous contents are kept in a folder for each file under `History` beside `settings.txt` (not when a password is being added, so that no readable copy stays). Close the notebook in OneNote while you save it in Wordpad++. Use **Save as** to keep the original and make a new file; saving in a OneNote format takes along what Wordpad++ doesn't show.

**Page history.** With a notebook open, **File → Versions** lists the versions of the page shown that its OneNote file holds, with their dates and authors. Choose one to see it in the page's place; **Save** makes it the current page, and closing without saving leaves the page as it was. If the page has unsaved changes, they are saved first. A page you only looked at an earlier version of stays as it was, also when Auto save saves the rest of the notebook. When you save a changed page, Wordpad++ adds the page as it was to its history, as OneNote does, at most every 30 minutes for its own changes. These versions show in OneNote under Page Versions.

**One notebook in two windows.** Two windows, or Wordpad++ and OneNote, can have the same notebook open. Saving writes only the pages you changed, so changes to other pages are kept. If the page you changed was also changed there since you opened the notebook, **Save** asks first. **Yes** puts your page in place, and the other version stays in **File → Versions**. **No** saves nothing; **Save as** then keeps yours in a file of its own. Auto save never replaces such a page: your changes stay in the recovery copy. A window doesn't show what another one saved until you open the notebook again.

**Tags.** OneNote's tags show as symbols in front of their paragraph: ☐ and ☑ for To Do and other check boxes, ★ for Important, ❓ for Question, and other symbols for other tags. Click a check box to check or clear it. The arrow beside the list button puts To Do, Important and Question tags on the selected paragraphs, and **Ctrl+1**, **Ctrl+2** and **Ctrl+3** do the same, as in OneNote: Ctrl+1 again checks the box, and once more removes it. Deleting a symbol removes its tag, and typing one of these symbols and a space at the start of a paragraph adds one. Tags keep their own names. Tags on pictures, tables and attached files are kept but not shown.

**Recordings.** Audio and video recordings show by name, such as `[Lecture.wma]`. Double-click one to play it in your computer's program for such files; until Wordpad++ closes, the recording is in a temporary folder for that program to read, also when the notebook is encrypted. Sound and video files added with **Object** are saved as recordings, so OneNote can play them. Wordpad++ does not record sound itself, and it doesn't show which notes were taken at which point of a recording; OneNote still does.

Save as writes a new file. Pictures keep their size, their side (Switch picture side) and their place before or after a paragraph's text. Besides DOCX, ODT, RTF and text (every page in one document, each starting on a new page), a notebook can be saved as:

- **OneNote section (`.one`)**: every page in one section.
- **OneNote notebook (`.onetoc2`)**: a folder named after the notebook, with one `.one` file per section, a folder for each section group, and an `Open Notebook.onetoc2` table of contents.
- **OneNote package (`.onepkg`)**: the same notebook in one file.

OneNote notebooks and other documents can't be saved as an Obsidian vault.

The OneNote sections, notebooks and packages Wordpad++ writes open in Microsoft OneNote (tested with OneNote for Microsoft 365 on Windows 11): text and its formatting, links, bullet and numbered lists, tables, pictures (in the text and placed on the page), attached files and sub-pages all show. When OneNote first opens a notebook saved by Wordpad++, it lists the sections in alphabetical order rather than Wordpad++'s order. Wordpad++ also reads the files back with its own OneNote reader, including files that OneNote has since changed.

## Windows installer and Markdown

The [Windows installer](setup/README.md) registers Wordpad++ under **Open with**. DOCX, RTF and ODT use the blue quill. OneNote files (.one, .onepkg and .onetoc2) and Markdown (.md) use the purple quill and PDF files the orange one, and all of these open in Wordpad++ with a double click, also when other programs for them are installed. Only a program that Windows is set to for a type comes first, because you chose it or because it came that way; the installer's last page tells you which types that concerns and opens the settings to change it. A Markdown file in an Obsidian vault opens the vault (see below). Any other one opens as editable UTF-8 source. **Save as** saves it in any other format, with its text as you see it, Markdown syntax included. Other documents can't be saved as Markdown.

## Obsidian vaults

Open any note (`.md`) inside an Obsidian vault, or drop the vault folder on the window, or pass the folder on the command line, and the whole vault opens like a OneNote notebook: the vault folder and each subfolder get a tab along the top (subfolders are named "Folder › Subfolder"), and the notes in a folder appear as tabs on the left. The note you opened is shown first. If the vault can't be read, or doesn't show that note, the note opens by itself as text. Headings, bold, italic, strikethrough, inline code and code blocks, quotes, bullet, numbered and task lists, tables, links, `[[wiki links]]` and embedded pictures (`![[picture.png]]` or `![](picture.png)`) are shown. Front matter is kept as it is.

What isn't shown is listed when the vault opens, and stays as it is: notes that aren't UTF-8 text or can't be read, links that lead out of the vault's folder, and what is beyond 5,000 notes or 64 folders deep. Of a vault with more than 200,000 files some pictures can be missing, which is listed too. Nothing is read or written outside the vault's folder, also if its settings name an attachment folder elsewhere: new files then go to its top folder.

**Save** writes the notes you changed back to their files, in Markdown. Pictures already in the vault keep their links; a new picture is saved as `Pasted image <date and time>.png` in the vault's attachment folder (set in Obsidian's settings), and an embedded file under its own name. Its link names that folder too, such as `![[attachments/picture.png]]`, so that another file with the same name isn't shown instead. Where a folder has characters that such a link can't have, it is written as an address: `![](./Notes%20%231/picture.png)`. Everything you don't change in a note stays exactly as it is written: tags, callouts, comments, formulas, footnotes, HTML, embeds of other notes, and how lists and tables are laid out. In a paragraph you edit, only the part you changed is written anew. Characters you type that Markdown would read as formatting are escaped, except for Obsidian's own syntax, such as `#tag`, `[[note]]` and `$formula$`. Only notes and folders you renamed get a new file name; changing the title line at the top of a page renames the note too. If a name is taken, or two notes would get the same one, Wordpad++ says so and leaves the vault as it was. If another program changed a note since you opened the vault, Wordpad++ asks before replacing it and copies the other version to the `History` folder. **Save as** can save the vault as a OneNote section, notebook or package, or as one DOCX, ODT, RTF or text document, and opens what it saved; the vault stays as it was. Vaults can't be encrypted.

This works the same way on Windows and Linux.

## Native page layout

Use **File → Print → Page preview** for the paginated view. The editing window stays continuous. The built-in renderer reads paper sizes, margins, section changes, table widths, row heights, merged cells, drawing positions and saved page boundaries. It can draw basic shapes and linked text frames, read standard WMF images, and lay out footnotes separately from headers. Preview, printing of composed pages and PDF export share the same layout code.

Saved ODT page boundaries are hints. Wordpad++ can adjust line spacing slightly or reflow the text when the font metrics differ. For adjacent multicolumn Word sections with footnotes, reducing the column count can move the next reference and note together to a new page. Footnote placement is approximate, especially across long sections. Structural edits can invalidate imported positioning hints. Advanced drawing effects, mixed writing directions, font substitutions, table splits and wrapping can look different. Keep the original when editing complex files. Rebuilding a document on save may flatten drawings, notes or other layout details.

## Preview and printing

- **File → Print → Page preview** displays current edits using the built-in renderer. This is the layout used for native PDF export. No office suite is required.



## Page layout and PDF export

ODT pictures can be stored in `media/`, `Pictures/` or another folder in the document. Wordpad++ reads local references from both the body and page styles. Simple column, pie, line and area charts can appear as static images using local ODT tables or DOCX chart caches. The importer also handles cropped and rotated raster images, selected drawing groups and SmartArt picture caches, DOCX text boxes in reading order, content controls within tables, ODT footnote text and cell background colors. Chart styles and colors may differ. You cannot edit chart data here. A full rebuild or conversion saves the previews as pictures.

Embedded PNG, JPEG and JPEG XL pictures appear directly in the editor, anchored at the beginning of their paragraph. Check **Page preview** for positioning and text wrapping. Large pictures can use the full column width. The continuous editor displays nested tables containing pictures as paragraphs in reading order. The editor reconstructs the cell layout for preview and export while the paragraph sequence remains intact. Structural edits can flatten those tables. Use Save As for important originals.

To see the pages, select **File → Print → Page preview** or press **Ctrl+Shift+P**.

- **View → Columns → One column**, **Two columns** or **Three columns** applies a layout to the whole document and opens a preview. Imported documents can contain multiple sections and up to eight columns. Columns are equal width. The editor keeps a continuous text view.
- **Image** embeds a PNG, JPEG or JPEG XL (.jxl) picture at the current paragraph. ODT documents and Obsidian vaults keep a JPEG XL picture as the original .jxl file, and an ODT also holds a PNG copy for programs that can't show it; DOCX, RTF and OneNote, which have no JPEG XL support, store a PNG copy. Pictures larger than 64 megapixels are refused. Text wraps around the picture in the preview. Keep the cursor in that paragraph and use **Object** to switch sides, resize or remove the last anchored picture. Insert new pictures outside tables. External image links are never fetched.
- Click inside a table and choose **Table → Nested table** to pick a grid. The editor represents a nested grid as text with a **[Grid n]** label. Replace the middle dots with cell contents. Keep the label, tabs between cells and line breaks between rows intact. The preview shows the actual grid. **[Frame n]** identifies a cell carrying layout information. These labels belong to the editing view. Use DOCX or ODT to save the layout.
- In preview, use the arrow keys, mouse wheel, or left and right halves of the window to change pages. Press **Esc** to return to the editor.
- **File → Save as → Export PDF** saves the current document, including unsaved edits, without changing the open file or its save status. The built-in PDF 1.7 writer draws text as text, with the shapes of its letters in the file, so it looks the same everywhere and can be searched, selected and copied. Emoji in color become small pictures. It supports up to 500 pages within the file size limit of 64 MiB. Check the preview before exporting.

## PDF files

Open a PDF like any other file: with **File → Open**, by dropping it on the window, or with **Open with** in the file manager. It opens in the same window as other documents, and the document that was open is saved or kept as when you open any other file. The ribbon has the tools for it, from left to right: what you put on a page (**Edit text**, **Add text**, **Draw**, **Highlight**), how that text looks, undo, copy and delete, the pages, the size they are shown in, and Find. Without one of the first four, the mouse selects text and what was added, and follows links. Click such a tool again or press **Esc** to stop using it. The side bar lists the pages, as it does for a notebook; **View → Sidebar** hides it. The pages fill the window up to the ribbon and the side bar, one right after the other, and scroll like any other document, with the same scroll bar: see **View → Scroll bar** under [Window and appearance](#window-and-appearance). Everything is done by Wordpad++ itself, in Rust (`src/pdf`); no other PDF program or library is needed.

| To | Do this |
| --- | --- |
| Change text that is there | **Edit text** (Ctrl+E), click a line, type, press Enter. The page's own fonts are used as far as they have the letters; others come from a similar font on this computer. The text after it on the line moves along. Lines don't wrap into the next one. |
| Add text | **Add text** (Ctrl+T) and click. Double-click such a text to change it, drag it to move it, **Delete** removes it. Font, size, bold, italic and color are chosen in the ribbon, for the next text or the one that is selected. |
| Mark text | Select it, then **Highlight** and a color, or Ctrl+H for the color as it is. Without a selection, **Highlight** stays on for what you drag over. **Underline** (Ctrl+U) and **Strikethrough** mark what is selected |
| Draw | **Draw** (Ctrl+D), which offers colors and three widths. Click it again or press Esc to stop. |
| Fill in a form | Click its fields and boxes. Scripts in forms are not run, so nothing is calculated. Lists where several can be chosen are shown, but not changed. Password fields aren't filled in, as the password would be readable in the file. A form that is also there as an Adobe XFA form can be filled in once you agree to lose that one. |
| Change the pages | The ribbon turns, moves and deletes the page that the side bar marks as the current one. Or right-click a page there. |
| Go around | Click a page in the side bar. **Ctrl+Page Down** and **Ctrl+Page Up** for the next and previous page, **Ctrl+0** for the whole page, **Ctrl+1** for its actual size, **Ctrl+2** for its width |
| Find and copy | **Ctrl+F**, **Enter**, **F3**; select text with the mouse and press Ctrl+C |
| Print | **File → Print** (Ctrl+P), all pages or some. A page that is larger than the paper is made smaller, and turned if it fits better that way. |

- **Save** writes the file anew, without anything that you deleted or replaced since: it isn't hidden in the file for someone who looks for it. That goes for text, notes with how they looked, old form entries and deleted pages, with their bookmarks' targets, small preview pictures, the text for screen readers, and the fonts, pictures and drawings in lists that several pages share, as far as no other page uses them. The title and other facts about the document stay as they were, and so do text that only has something drawn over it and what a form's own Reset button puts into its fields. Before anything is written, the result is read again to see that all pages are there. A file that can only be added to would keep what you deleted: Wordpad++ then asks before it saves, and writes nothing until you agree. It also asks where a page that stays can't be read, so that it can't be told what that uses. Where a damaged file has pages that can't be read, the others can't be moved or deleted, as those would be lost.
- **Auto save** follows the same setting as [for other documents](#auto-save). Unsaved changes are kept in a recovery copy every three seconds and come back after a crash. Closing the window or opening another file saves them to the PDF without asking. There is no version history for PDFs, as it would keep what you deleted; turn Auto save off to be asked. If another program has changed the file, it isn't overwritten: use **Save as**.
- PDFs with a password open once you type it, and stay encrypted when saved. **File → Encryption** gives a PDF a password or takes it off again, from the next save on; to change a password, turn it off and on again. Until you save, **Undo** takes that back. Where the author doesn't allow changes or copying, Wordpad++ goes by that unless you open the file with the owner's password, and it asks for that before it changes the encryption. A signed PDF is written anew then, so its signature is no longer valid: Wordpad++ asks when you save. If unsaved changes come back after a crash and have another password than the file, Wordpad++ asks for it.
- **Save as** goes by what the document shows now, not by what you changed since you opened it. So it also leaves out what was deleted before: by a save that could only add to the file, by an earlier version of Wordpad++, or by another program. That means the earlier versions inside the file, however many, with pages and notes that aren't on any page any more, and fonts, pictures and drawings that nothing uses. Small preview pictures and the text for screen readers are compared with those earlier versions: what is still from before a page or a note was changed goes, and what is new stays. Later saves to that file leave all of it out too. If a page can't be read, or the earlier versions can't be found, Wordpad++ can't be sure and asks before it saves. The file that you opened stays as it is. This isn't a check for secrets: a word that is in the text, the title or a note that is still there stays.
- Saving a signed PDF makes its signature invalid; Wordpad++ asks first. With **Save**, the signed version stays inside the file, with what you deleted since. With **Save as** it doesn't. Wordpad++ doesn't check or make signatures.
- Pages are printed as pictures with 300 dots for an inch. Notes and fields that a PDF marks as not for paper are left out.
- Pictures in JPEG, JPEG 2000, JBIG2 and fax formats are shown.
- Not supported: changing text inside repeated parts of a page or text that is a picture, such as a scan, and files over 256 MiB. Colors made for a printing press can look different.

## Document support

| Format | Support |
| --- | --- |
| Word DOCX | Opens Strict and Transitional WordprocessingML. New documents use Transitional DOCX. [ECMA-376](https://ecma-international.org/publications-and-standards/standards/ecma-376/) |
| OpenDocument Text ODT | Built-in reader and ODF 1.4 writer for new documents. Supports common text and paragraph formatting. [OASIS OpenDocument 1.4](https://docs.oasis-open.org/office/OpenDocument/v1.4/os/) |
| RTF | Native Windows Rich Edit import and export |
| TXT | UTF-8 plain text. Formatting is discarded on save. If pictures, tables, links or formatting were added to a text file, Save asks first and offers a copy in another format. It asks again when something new would be lost; closing with Auto save on keeps them in the recovery copy. |
| PDF | Opens to read, search, annotate, fill in and change: see [PDF files](#pdf-files). Documents are exported via the File menu, with a password when [Encryption](#encryption) is on |

**Use Save As for important originals.** Wordpad++ opens DOCX and ODT directly. The editor handles named and automatic styles, Unicode, font family and size, emphasis, colors, highlighting, alignment, superscript, subscript, bullets, numbered lists, tabs, line breaks, horizontal rules and editable tables. It also imports and exports left and right indents, first-line and hanging indents, space before and after paragraphs, proportional, minimum and exact line spacing, and up to 32 custom tab stops per paragraph. Rich Edit rounds proportional line spacing to the nearest 5 percent.

**How saving works**

- For compatible text changes in the same format, Wordpad++ updates text inside the original package, including text inside table cells. This keeps existing page settings, sections, styles, images, headers, footers, links and other package parts, including metadata you may not see in the editor. When enabled, the status bar reports **Saved with original layout**. Text can still reflow. Unchanged documents keep their original package bytes.
- Changing structure or formatting, introducing a different font, or editing text that cannot be matched to the original XML may require a rebuild. Wordpad++ asks before saving a simplified version of an imported file in its original format. Choose **No** to cancel. Use **Save As** with a new name to leave the original intact.
- Converting between formats also rebuilds the document. A rebuild can drop unsupported content including unsupported drawings and image formats, fields, comments, revisions, unsupported hyperlink targets, and advanced page or section settings. Complex list levels and custom markers can be simplified. When a document is rebuilt, interrupted lists use explicit starting numbers, so inserting items in an earlier section may require renumbering later sections.
- A rebuild keeps the fonts that a DOCX names through its theme, the lines around each table cell (their color and thickness, or none), table widths, row heights, and no space between list items where the original has none.
- Preview and PDF approximate Office layout. Images are positioned to the left or right of their text column. Exact anchor offsets, overlapping objects, advanced wrapping, unequal page columns, manual page breaks and original page sizes can differ or be omitted. RTF and TXT saves use the continuous text view. Use DOCX or ODT for the new layout features. OpenDocument support covers word-processing files only. For documents with a password, see [Encryption](#encryption).

The editor limits file and RTF stream sizes to 64 MiB and checks Office packages for a maximum declared expanded size of 256 MiB. Individual pictures are limited to 32 MiB and 50 megapixels. Saves use a temporary file in the destination folder and replace the destination after conversion and writing succeed.

## Window and appearance

- On first launch, the editor opens at US Letter width (816 logical pixels) and fits the available screen height. Drag any edge to resize. Wordpad++ remembers the normal window size in `%LOCALAPPDATA%\Wordpad++\window-size.txt`. Remove that settings file while the app is closed to reset it.
- Wordpad++ remembers the ruler, status bar, scroll bar and dark mode settings, and the last font and size you choose from the ribbon or the font dialog, in `%LOCALAPPDATA%\Wordpad++\settings.txt`. Each change is saved right away, and the next window starts with it. New documents, plain text files, Markdown, new notebooks, new notebook pages and new notebook text boxes start in the remembered font. Documents with their own fonts keep them, and **Clear formatting** still returns to Calibri 12. Remove `settings.txt` while the app is closed to return to the defaults: everything hidden, light mode and Calibri 12.
- **View → Scroll bar** toggles the slim vertical scroll bar. It starts hidden the first time and remains active in the narrow strip just inside the right window border: it shows when the pointer comes there. With a touchscreen the strip is wider. Tap it for one page, or drag a finger along it to go through the document. The outer resize border still resizes the window. Click the top or bottom of the strip for one line. Click above or below the current scroll position for one page. Hold to repeat, or drag from the current position. Shift-click to jump, or right-click for a scroll menu. The mouse wheel, touchpad, Page Up, Page Down and arrow keys also work.
- Wordpad++ edits one document per window. **File** and **View** are at the upper left. The document title shows an asterisk for unsaved changes. **New**, **Open** and **Close** prompt you to save changes.
- Light mode combines a white page with a sapphire title bar, toolbar, menus, table picker, dialogs and status bar. Link, Paragraph, Drawing and prompts use the same palette. Windows manages the inner file browser, driver-specific controls and some common dialog surfaces. Caption coloring depends on Windows support. Dark mode uses charcoal gray with brighter text and lighter colored ink for improved contrast. It follows Windows colors for the title bar. **View → Dark mode** changes the editor and is remembered for next time. This does not change document colors.
- Turn on the optional ruler under **View**. Find paragraph settings under View or line spacing. Color resets are in the highlight and text color palettes.

## Tables and horizontal lines

- Select the **Table** icon in the ribbon. Hover over the grid to preview the dimensions and click to create a table. You can also use the arrow keys and Enter. For an exact size, type the number of columns and rows and choose **Create**. The maximum is 63 columns and 500 rows for a new table.
- Inside a table, the grid button opens commands to insert or delete rows and columns, select the current cell, row or table, and fit columns to the window. Use **Ctrl+Z** to undo an edit. The fit setting applies to the current view.
- Choose **Insert → Object → Horizontal line** to insert a divider outside a table.

Wordpad++ supports ordinary DOCX and ODT tables with empty cells and multiple paragraphs per cell. It also handles repeated ODT rows and columns. Rectangular tables use the original column proportions scaled to the editing width when the source defines a complete grid. The first row sets column widths on export. Mixed grids, merged cells, formulas and cell shading may appear differently and can be lost on rebuild. Tables support up to eight levels and 63 columns per row. Editing text inside nested grids can simplify mixed formatting in the changed cell. New horizontal lines default to black in the document, preview and PDF. Dark mode displays them in light gray for visibility. Rebuilding a document normalizes horizontal rules to black. The native print control may omit rules. DOCX and ODT store real paragraph borders.

## Editing

- Left and Right move the caret normally. Up and Down move the caret and scroll one display line together when space allows. Shift selection and Ctrl navigation use Windows editing behavior.
- Use the toolbar for fonts, point sizes, emphasis, colors, highlighting, alignment, bullets and indentation. With the status bar enabled, hover over a button to see its action.
- Click the ruler to set the paragraph's left indent. Click the left margin to reset it.
- Press **Ctrl+F** to find text. **Enter** finds the next match. **Tab** switches fields. In the replacement field **Enter** replaces the current match and advances. **Esc** closes the bar.
- Use **Ctrl+N**, **Ctrl+O**, **Ctrl+S**, **Ctrl+Shift+S** and **Ctrl+P** for new, open, save, save as and print.
- Use **Ctrl+B**, **Ctrl+I**, **Ctrl+U** and **Ctrl+D** for bold, italic, underline and the font dialog.
- Use **Ctrl+L**, **Ctrl+E**, **Ctrl+R** and **Ctrl+J** for paragraph alignment.
- Use **Ctrl+Z** and **Ctrl+Y** to undo and redo. Use **Ctrl+mouse wheel** to zoom and **Ctrl+0** to reset.

## Tests

`cargo test --locked` checks saving, encryption, reading damaged and hostile files, and PDF. GitHub runs it on Linux and Windows for each change (`.github/workflows/test.yml`).

## Linux

The download for Linux is the [archive](linux/README-binary.md) `wordpad-plus-plus-0.9-linux-x86_64.tar.xz`, which runs from any folder and has an `./install.sh` for the menu. It needs a processor with x86-64-v3 (AVX2): Intel since about 2013, AMD since about 2015. On an older one, build the program yourself with `RUSTFLAGS="-C target-cpu=x86-64" ./linux/install.sh`.

You can also build a `.deb` and an `.rpm`. `python3 linux/package.py` makes them and the archive from a Linux release build. The toolchain requirements below apply to source builds. To install a package:

- **Debian 12, Ubuntu 24.04 or later:** `sudo apt install ./wordpad-plus-plus_0.9_amd64.deb`, or open the file with the App Center.
- **Fedora:** `sudo dnf install ./wordpad-plus-plus-0.9.x86_64.rpm`. **openSUSE:** `sudo zypper install --allow-unsigned-rpm ./wordpad-plus-plus-0.9.x86_64.rpm`.

If you installed the archive before, run its `./install.sh --uninstall` first: its menu entry would hide the one from a package. The packages refuse to install on a processor without x86-64-v3.

The `.deb` and `.rpm` set up file types as the Windows installer does. DOCX, ODT and RTF have the blue quill, OneNote files and Markdown the purple one, and PDF files the orange one. They open in Wordpad++, also when LibreOffice or a PDF viewer is installed; a program you choose for them in your file manager still wins. Other text files keep the program they have and list Wordpad++ under **Open with**. The packages recommend Syncthing for [Sync](#sync), so it is installed along with them. To leave it out, use `apt install --no-install-recommends`, `dnf install --setopt=install_weak_deps=False` or `zypper install --no-recommends`.

The Linux version is a native GTK 4 application with the same look and layout as the Windows version. It opens and saves the same DOCX, ODT, RTF and TXT files, exports the same PDF and uses the same page preview layout as the Windows version. Each window edits one document, and each start of the program opens one window.

### Requirements

- Rust stable 1.85 or newer, a C toolchain and the GTK 4 development files (GTK 4.8 or newer).
  - Debian and Ubuntu: `sudo apt install build-essential libgtk-4-dev`
  - Fedora: `sudo dnf install gcc gtk4-devel`
  - Arch Linux: `sudo pacman -S base-devel gtk4`
- Documents from Word look closest to the original with metric-compatible fonts installed: Carlito for Calibri, Caladea for Cambria and Liberation for Arial, Times New Roman and Courier New (`fonts-crosextra-carlito fonts-crosextra-caladea fonts-liberation2` on Debian and Ubuntu). Other Windows font names are substituted by fontconfig.

### Build, install and run

From the folder containing Cargo.toml:

```sh
./linux/install.sh            # build a release and install it under ~/.local
./linux/install.sh --uninstall
```

The script installs `~/.local/bin/wordpad-plus-plus`, a desktop entry that offers Wordpad++ for DOCX, ODT, RTF and text files, and the application icon. Set `PREFIX`, for example `sudo PREFIX=/usr/local ./linux/install.sh`, to install elsewhere. To run without installing, use `cargo run --release -- document.docx`.

Start it from the application menu, open a file with it from your file manager, drag one file onto the window, or pass the file path as the first argument.

### What is the same

The Linux window follows the Windows design: the sapphire title bar with **File** and **View**, the five-group ribbon with the same proportions and labeled tools, the two-column File and View flyouts, the Office-style text color and highlight palettes, the find bar, the ruler, the slim scroll bar and the status bar with the line number, counts, tool help, **Page preview** and zoom. **View → Dark mode** switches the chrome and page to charcoal. Keyboard shortcuts, **Alt+F**, **Alt+V**, **1–7** in the File menu, the emoji picker, Auto save, recent documents, version history, links, tables, pictures, embedded files, headings, lists, line spacing, paragraph and tab settings, page preview, printing, page setup, columns and the "Saved with original layout" behaviour work as described above. **Shift+F10** or the Menu key opens the emoji picker from the keyboard.

Settings and drafts follow the XDG base directories instead of `%LOCALAPPDATA%`:

- Drafts: `~/.local/share/Wordpad++/Drafts` (or `$XDG_DATA_HOME/Wordpad++/Drafts`). The draft format is the same as on Windows.
- Recent documents: `~/.local/share/Wordpad++/recent.txt`
- Window size: `~/.local/share/Wordpad++/window-size.txt`
- View settings and the remembered font: `~/.local/share/Wordpad++/settings.txt`

### Differences on Linux

- Tables are grids of cells in the editor rather than Rich Edit tables. Click a cell to edit it. **Tab** and **Shift+Tab** move between cells. Nested tables are edited in place, without **[Grid n]** labels. **Select table** selects the table as one object; there is no row selection.
- RTF is read and written by Wordpad++ itself. It covers fonts, sizes, emphasis, colors, highlighting, paragraph layout, lists, tabs, links, PNG and JPEG pictures (JPEG XL as a PNG copy), also in the shapes Word and LibreOffice write them in, embedded files and tables. Nested tables are saved to RTF as tab-separated text. Use DOCX or ODT to keep them.
- **Object → Browse for file…** stores the file as an OLE Package, as on Windows. Choosing an embedded file in the **Object** list selects it. Wordpad++ never opens embedded files.
- Copy and paste keep formatting, pictures and tables within a window. Other applications receive RTF and plain text. Pasting RTF from other editors keeps most formatting.
- **Find** searches the text outside tables. **Replace all** also changes text inside tables.
- The ribbon and menu icons are line drawings in the style of the Windows glyphs, drawn at the screen's scale so they stay sharp with any icon theme. Windows font names fall back to similar fonts.
- Files open by their content as well as their extension, so text files with other names (README, `.md`, `.log`, `.csv`) and RTF files named `.doc` open too. Text in UTF-16 or Windows-1252 is read and saved back as UTF-8. Saving keeps the format the file was read as. Word 97–2003 `.doc` files cannot be opened; Wordpad++ says so. [PDF files](#pdf-files) open too, with their own tools in the ribbon.
- Windows metafile (WMF) pictures in imported documents are skipped.

## macOS

Wordpad++ runs on Macs with Apple silicon (M1 or later) and macOS 11 or later, using the same GTK 4 interface as the Linux version. The macOS app isn't published on GitHub; once you have `Wordpad-plus-plus-0.9-macos-arm64.zip`, open it and move **Wordpad++** to Applications. The app is not notarized by Apple: after the first attempt to open it, choose **Open Anyway** in **System Settings → Privacy & Security**. Shortcuts use Command instead of Ctrl, and settings, recent documents and drafts are kept in `~/Library/Application Support/Wordpad++`. See [macos/README.md](macos/README.md) for printing, fonts and how the app is built.

## Running the Windows version in Wine

`Wordpad++.exe` runs in Wine 9 on Linux. Two settings matter:

- Wine 9.0 stops at once with `free(): invalid pointer` when the `TMPDIR` environment variable is set, before any program starts. Run it with `TMPDIR` unset: `env -u TMPDIR wine Wordpad++.exe`.
- Use a UTF-8 locale (for example `LANG=C.UTF-8`) so files whose names are not plain ASCII open and save.

Wine's Rich Edit shows bitmaps but not PNG or JPEG pictures, so in Wine Wordpad++ gives pictures to it as bitmaps; the files you save keep the original pictures. Wine has no Segoe MDL2 Assets font, so toolbar icons show as boxes, and some Rich Edit features Wordpad++ uses on Windows (tables, links, reading formatting back) are incomplete in Wine.

## Build on Windows

Use stable Rust with a Windows linker. From the folder containing Cargo.toml, run

```powershell
cargo build --release --locked
```

The output executable is `target\release\wordpad-plus-plus.exe`. Rust is only required for development.

The released programs are about a tenth smaller, since Rust's own library is built for size with them, and without the part that names functions in a stack trace, which can't find any in a released program. For that, with the library's source installed (`rustup component add rust-src`):

```sh
RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Zlocation-detail=none" cargo build --release --locked -Zbuild-std=std,panic_unwind -Zbuild-std-features=panic-unwind,optimize_for_size --target <target>
```

`RUSTFLAGS` takes the place of what `.cargo/config.toml` sets for Linux, so there add `-C target-cpu=x86-64-v3 -C link-arg=-Wl,--icf=all -C force-frame-pointers=yes`.

The optional PowerShell helper `.\build.ps1` copies the release executable into this folder as `Wordpad++.exe` and uses `version.cs` to set the product name and version shown in Windows Explorer. It uses Cargo on PATH or the workspace-local Rust installation in the sibling .build-rust directory.

### Code signing

`.\build.ps1` signs `Wordpad++.exe` with a SHA-256 file digest and a SHA-256 RFC 3161 timestamp when a code signing certificate is set up; add `-Sign` to make a build fail if it cannot be signed. Set one of:

- `WPP_SIGN_THUMBPRINT`: the thumbprint of a code signing certificate in your Windows certificate store;
- `WPP_SIGN_PFX`: a `.pfx` file, with `WPP_SIGN_PFX_PASSWORD` if it has a password;
- `WPP_SIGN_DLIB` and `WPP_SIGN_METADATA`: Azure Artifact Signing (formerly Trusted Signing), the path to `Azure.CodeSigning.Dlib.dll` and to its metadata `.json`.

It uses `signtool.exe` from the Windows SDK and checks the signature with `signtool verify /pa` afterwards. `WPP_SIGN_TIMESTAMP` chooses another timestamp server.

Signing names the publisher in Windows' prompts, but SmartScreen still warns about a new program until its signing certificate has built up a reputation through downloads. EV certificates no longer skip this. Sign every release with the same certificate so that reputation carries over.

## Verifying downloads

Release downloads are signed with the Wordpad++ release signing key, an Ed25519 OpenPGP key kept in this repository as `RELEASE-KEY.asc`, with the fingerprint

```
F90F 8B21 C408 F3A1 DAB1  96B4 FD87 8E02 655B CD73
```

Each download has a detached signature beside it (`.sig`), and `SHA256SUMS` lists the SHA-256 checksum of every download, with its own signature. To check a download with GnuPG:

```sh
gpg --import RELEASE-KEY.asc
gpg --verify Wordpad-plus-plus-0.9-installer.exe.sig Wordpad-plus-plus-0.9-installer.exe
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum --check --ignore-missing SHA256SUMS
```

"Good signature from Wordpad++ release signing" with the fingerprint above means the file is the one that was released. On Windows, Gpg4win provides `gpg`, and `Get-FileHash Wordpad-plus-plus-0.9.exe` shows the SHA-256 checksum to compare with `SHA256SUMS`.
