# Wordpad++ OneNote interoperability test

Run on 18 December 2026 against arcana42/Wordpad-plus-plus, main at 4506d375ae849a95e085c45b01517b752654997ca42c65a5b0e55db18250e492 (0.5.0). All 73 upstream files matched GitHub's SHA-256 Git blob identifiers at retrieval. The test copy adds two include statements inside the Rust test module in src/onenote_write.rs. The shipping reader, writer and icon are unchanged.

## Findings

| Stage | Notebooks | Sections | Pages | Result |
| --- | ---: | ---: | ---: | --- |
| Folder write and read through Wordpad++ | 100 | 400 | 1,800 | All content and order checks passed |
| Separate package write and read through Wordpad++ | 100 | 401 | 1,805 | All content and order checks passed |
| Microsoft OneNote desktop open | 100 | 400 | 1,800 | One unique matching window title per folder |
| Wordpad++ read after OneNote updated the folders | 100 | 400 | 1,800 | All content checks passed. Section order differed in all 100 |

The 17 enabled upstream OneNote tests also passed. The optional external sample and export tests were skipped. The two added tests are opt-in and ran separately.

## What changed

Wordpad++ initially read the sections in their original sequence. After opening each local notebook in Microsoft OneNote 16.0.20625.20232, the sequence returned by Wordpad++ changed. In WPP001 and WPP002 the first section became Archive › Field instead of Survey. The changed order is recorded separately in the CSV. The second check matches sections by full path, then compares pages in their original order. No production fix was applied. This test does not isolate which program caused the change.

## What passed

The test uses 200 synthetic scenarios with 3–5 sections and 12–24 pages each. The scenarios vary group depth, page counts, multilingual strings, text lengths and table dimensions. Each page includes three possible hierarchy levels across the sequence, formatted runs, a hyperlink, nested lists, an embedded PNG, two tables and a benign text attachment. The checks compare section paths and colors, page levels and titles, body text including table contents, selected formatting, link target, list type and indentation, table dimensions, picture presence and attachment payload. Picture pixels and visual layout were not compared.

OneNote opened the 100 folder indexes via Windows File Explorer. For each folder WPPnnn the observed ONENOTE.EXE window title matched “Readings nnn-1-0 - OneNote”. This confirms one specific page loaded per notebook. Wordpad++ checked all 1,800 pages again on disk. The 100 separate .onepkg archives were tested only in Wordpad++. These fixtures were produced by Wordpad++, so the read suite does not represent an independent collection of 100 customer notebooks.

## Repeat the checks

Use a fresh local output directory and run from the source root with Rust and Cargo installed. The parent of the output directory must exist. The first command selects a unique new path. Keep the same PowerShell session throughout.

```powershell
$env:WPP_MATRIX = Join-Path $env:TEMP ("wpp-" + [guid]::NewGuid())
cargo test --locked onenote
cargo test --locked notebook_matrix -- --ignored --nocapture
```

Inspect matrix.csv in that directory. For a desktop test, open each WPP001 through WPP100 folder's Open Notebook.onetoc2 in Microsoft OneNote, check the unique page title, and allow OneNote to finish local writes. Run the following command once to produce reread.csv.

```powershell
cargo test --locked after_desktop_open -- --ignored --nocapture
```

The original run used Rust's Windows GNU toolchain, a temporary Windows-only Cargo manifest without Linux GTK dependencies, locked versions verified by SHA-256, and the getrandom windows_legacy backend because GNU assembler was unavailable. The distributed manifest and lockfile are upstream originals. No test relies on the user's personal notebooks.

## Icon choices

The icons folder contains two quill designs and two flat, unfolded Writer-style sheets. Every ICO includes 13 PNG sizes from 16 through 256 pixels. The standalone PNGs are 512 pixels square. Preview.png shows the four choices. To use one, copy its ICO over src/wordpad.ico in a working copy and rebuild. The existing icon is still the default.
