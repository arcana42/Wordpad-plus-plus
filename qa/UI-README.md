# Windows UI regression tests for Wordpad++ 0.6

Run on Windows x64 with English Windows dialogs, using a disposable desktop session and an empty clipboard. Close other test instances. The tests use temporary data, can display windows, and exercise the desktop clipboard and file dialogs. They do not need administrator rights. Run from the project root and use one test thread. Do not type in the test windows.

## Standard tests

~~~powershell
cargo test --locked -- --test-threads=1
~~~

## Additional native UI tests

~~~powershell
cargo test --locked audit -- --include-ignored --test-threads=1 --skip printer_cancel --nocapture
cargo test --locked ui::tests::preview -- --ignored --test-threads=1
~~~

The second command writes BMP previews under target. File picker tests require a functioning Windows desktop. The clipboard test refuses to start if the clipboard already contains data. Use a disposable account to keep file picker history separate.

## Full verified selection

~~~powershell
cargo test --locked -- --include-ignored --test-threads=1 --skip clipboard_actions --skip printer_cancel --skip writer_docx_exchange --skip addendum_numbering --skip display_corpus --skip layout_interop --skip odt_user_fixture --skip layout_tests::user_fixture --skip writer_page_parts --skip odt::tests::writer_interop --skip sample_sections --skip after_desktop_open --skip export_samples --skip notebook_matrix --skip writer_table_interop
~~~

The omitted tests require an empty clipboard, separate external fixtures, additional applications or a print host that can be dismissed. Older OneNote matrix tests have their own instructions in this folder.

## Method

The tests in src/ui/audit create a real Wordpad++ window with its own temporary recovery directory. They drive editor controls, menu geometry and native dialog callbacks in the application process. For Win32 TrackPopupMenu, test code checks the generated menu for a requested ID and returns that selection to the normal command handler. This deliberately avoids driving a global menu with the system mouse. The File, View and color flyouts instead receive pointer messages at their item centers. Picker, preview, image, table, notebook and clipboard assertions cover actual data or control state. An accepted menu command alone does not establish the behavior of every nested Windows control.

## Remaining release checks

Use a clean interactive Windows desktop with a configured printer to check the system print UI and dismiss it without printing. A proxy window alone is insufficient to confirm the native choices. The separate printer_cancel test must be run alone with a timeout on systems that support an in-process dialog. Verify installation, Explorer associations, repair and removal in a test account before publishing the unsigned installer. Windows tests do not exercise the Linux front end.
