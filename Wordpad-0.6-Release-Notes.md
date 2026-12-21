# Wordpad++ 0.6

December 20, 2026 · Windows x64 and Linux x86-64

Wordpad++ 0.6 adds free-positioned text and pictures in OneNote notebooks, remembers your view settings and font between sessions, updates the interface and includes prebuilt Windows and Linux applications. Both About dialogs and the application descriptions now mention OneNote. These notes cover the changes since [Wordpad++ 0.5](https://github.com/arcana42/Wordpad-plus-plus/commit/4506d375ae849a95e085c45b01517b752654997ca42c65a5b0e55db18250e492).

## Interface

- File and View use a glassy black background in both themes. On Windows the gradient follows the title bar across the menu, recent documents and submenus. Opening a submenu keeps the tint in place. Menu headers, hover states and separators share a palette.
- The dark title bar, ribbon, notebook rail and section strip share the same black tint. Windows can blend supported areas with the system backdrop. Menu panels use an opaque rendering of the tint for legibility across the ribbon and editor.
- Inactive notebook tabs sit edge to edge. The selected section stays visible when the window is too narrow for every tab. Light-mode sidebar selections use the hover color. Section labels no longer show colored dots.
- Writer-Blue-Quill is the default application icon. Windows also embeds Writer-Blue, Writer-Purple and Writer-Purple-Quill. The Linux installer exports Blue Quill icons.

## Remembered settings

- Wordpad++ now starts the way you left it. The ruler, status bar, scroll bar and dark mode settings are saved as soon as you change them, on Windows and Linux.
- The last font and size you choose from the ribbon lists or the font dialog are remembered too. New documents, plain text and Markdown files, new notebooks, new notebook pages and new notebook text boxes start in that font. Documents with their own fonts keep them, and **Clear formatting** still returns to Calibri 12.
- The settings are kept in `settings.txt` beside `window-size.txt`: `%LOCALAPPDATA%\Wordpad++` on Windows and `~/.local/share/Wordpad++` on Linux. Delete the file while Wordpad++ is closed to go back to the defaults.
- Closing a window with unsaved changes asks whether to save again, also with Auto save on. **Don't save** removes the recovery copy, so the next start no longer reopens it as a recovered copy. Recovery copies still bring your work back after a crash, and on Windows when you sign out.
- Turning the ruler on or off while a OneNote notebook is open still shows or hides the section tabs and leaves the ruler setting for documents unchanged.

## Notebook editing

- Click blank space on a notebook page to start a separate text box. Click a blank spot and choose Image to position a picture. Drag it to move it. The Windows Object menu lets you resize or remove it.
- Undo and Redo handle notebook picture edits. Making a new edit after Undo clears the old redo history.
- Find and Replace, paragraph settings, tab stops, links and tables use the active notebook text box. Drawings can be moved on the page.
- Print preparation includes text boxes and pages beyond the focused editor. Print preview uses a flowing layout, so positions can differ from the editing view.

## Documents and fixes

- Windows opens standalone Markdown as editable UTF-8 text. Saving as Markdown retains the markup and omits rich formatting and embedded objects.
- Using Select All on a single paragraph no longer prevents link insertion. Ctrl-clicking a link inside a notebook text box now asks for confirmation.
- Row insertion handles whole-row and whole-table selections. Hiding the scrollbar releases the right margin for editing.

## Downloads

| Platform | File | Use |
| --- | --- | --- |
| Windows x64 | Wordpad-plus-plus-0.6-installer.exe | Per-user setup wizard with shortcut and file type options, repair and removal |
| Windows x64 | Wordpad-plus-plus-0.6.exe | Run the application directly without registering file types |
| Linux x86-64 | wordpad-plus-plus-0.6-linux-x86_64.tar.xz | Extract and run ./wordpad-plus-plus or run ./install.sh to add a desktop entry and icons |

Every download has a GPG signature (`.sig`); see [Verifying downloads](#verifying-downloads). The Windows binaries are not Authenticode-signed, so SmartScreen may ask before running them. Both use your usual Wordpad++ recovery, recent file and view settings. The Windows installer options register Wordpad++ in **Open with**. You can choose your default apps in Windows Settings.

| Option | Icon | File types |
| --- | --- | --- |
| Documents | Blue quill | .docx, .rtf, .odt, .md |
| OneNote | Purple quill | .one, .onepkg, .onetoc2 |

The version remains 0.6. Setup can offer Repair for a previous 0.6 wizard installation. It is configured to replace the executable and remove the earlier purple Wordpad++ registration for .md. The Documents option controls the new blue .md registration. Repair keeps the previously installed feature selection.

The Linux executable targets glibc 2.34 or later and GTK 4.8 or later. The archive includes the desktop entry, blue quill icons, license and instructions. It does not require Rust to run.

## Verifying downloads

Each download is signed with the Wordpad++ release signing key, `RELEASE-KEY.asc` in the repository, fingerprint `F90F 8B21 C408 F3A1 DAB1  96B4 FD87 8E02 655B CD73`. `SHA256SUMS` lists the SHA-256 checksums and has its own signature, `SHA256SUMS.asc`.

~~~sh
gpg --import RELEASE-KEY.asc
gpg --verify Wordpad-plus-plus-0.6-installer.exe.sig Wordpad-plus-plus-0.6-installer.exe
gpg --verify SHA256SUMS.asc SHA256SUMS && sha256sum --check --ignore-missing SHA256SUMS
~~~

## Patch from 0.5

Both Git patches contain the same changes, including binary icons. Use only the one matching the repository's object format. The verified upstream commit is `4506d375ae849a95e085c45b01517b752654997ca42c65a5b0e55db18250e492`. The original 73 files were checked against their Git blob identifiers.

Run `git rev-parse --show-object-format` in a clean checkout of 0.5. For `sha256` use the commands below. For `sha1` substitute `Wordpad-plus-plus-0.5-to-0.6-sha1.patch` in both commands.

~~~sh
git apply --check Wordpad-plus-plus-0.5-to-0.6.patch
git apply Wordpad-plus-plus-0.5-to-0.6.patch
~~~

The patch applies to source files. It does not modify an installed copy of Wordpad++. See the project README for builds, setup/README.md for the wizard, linux/README-binary.md for the Linux package and qa/UI-README.md for the Windows test selection.

## Validation and limits

- These binaries were built on Linux: the Linux application natively, the Windows application with the Rust MinGW toolchain, and the setup wizard with `setup/build-on-linux.py`, which runs `setup/build.py` unchanged. The wizard's embedded MSI has the same tables and summary information as one built on Windows.
- The Linux tests passed (58, including a new test that toggles each setting, picks a font and size from the ribbon lists, opens a new window and checks that everything comes back). A Linux desktop run restored dark mode, the ruler, status bar, scroll bar and font after a restart.
- A new Windows test checks the same settings. In Wine, 90 Windows tests passed, including it. The 13 that failed and the 6 that hang there fail or hang the same way on the 0.6 source without this change, so they reflect Wine rather than Wordpad++. The Windows build restored the settings in Wine. Earlier 0.6 builds passed 116 tests with 15 exclusions on Windows.
- The embedded MSI installed, registered all seven file types, created the Start menu shortcut and uninstalled cleanly with Wine's Windows Installer. Installing with the wizard on Windows, repair, launching from Explorer and physical printing remain unverified for this build.
- The historical OneNote desktop results in qa/README.md apply to 0.5. That run observed section order changes after opening folders in OneNote. The full desktop matrix was not repeated here.
