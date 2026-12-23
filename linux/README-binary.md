# Wordpad++ 0.8 for Linux x86-64

Edit DOCX, ODT and RTF documents, open and save OneNote notebooks and Obsidian vaults, and export PDF files.

This archive includes a prebuilt 64-bit executable for Linux on AMD and Intel processors. It needs a graphical desktop, glibc 2.34 or later and GTK 4.8 or later with its runtime dependencies. Debian 12 and Ubuntu 24.04 or later are suitable targets. A Rust toolchain is unnecessary for this package.

## Run from the extracted folder

~~~sh
./wordpad-plus-plus
~~~

To open a file, pass its path as the first argument. For OneNote notebooks, keep the .onetoc2 index together with the associated .one sections.

## Install for your account

~~~sh
./install.sh
~~~

The script installs the executable in ~/.local/bin, adds the desktop entry under ~/.local/share/applications and copies the blue quill icons. It replaces any previous Wordpad++ files at those locations. Set PREFIX to use another absolute installation directory.

## Remove

From this extracted folder, use the same PREFIX as during installation.

~~~sh
./install.sh --uninstall
~~~

Your documents, settings and recovery files stay in place. The accompanying LICENSE contains the GNU GPL version 2 terms.
