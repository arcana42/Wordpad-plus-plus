# Wordpad++ 0.9 for Linux x86-64

Edit DOCX, ODT and RTF documents, open and save OneNote notebooks and Obsidian vaults, and read, fill in, change and export PDF files.

This archive includes a prebuilt 64-bit executable for Linux on AMD and Intel processors with x86-64-v3 (AVX2), which is Intel since about 2013 and AMD since about 2015. It needs a graphical desktop, glibc 2.34 or later and GTK 4.8 or later with its runtime dependencies. Debian 12 and Ubuntu 24.04 or later are suitable targets. A Rust toolchain is unnecessary for this package.

## Run from the extracted folder

~~~sh
./wordpad-plus-plus
~~~

To open a file, pass its path as the first argument. For OneNote notebooks, keep the .onetoc2 index together with the associated .one sections.

## Install for your account

~~~sh
./install.sh
~~~

The script installs the executable in ~/.local/bin, adds the desktop entry under ~/.local/share/applications and copies the quill icons. Documents (.docx, .odt, .rtf), OneNote files, Markdown notes and PDF files then open in Wordpad++, unless you choose another program for them in your file manager. It replaces any previous Wordpad++ files at those locations. Set PREFIX to use another absolute installation directory.

## Remove

From this extracted folder, use the same PREFIX as during installation.

~~~sh
./install.sh --uninstall
~~~

Your documents, settings and recovery files stay in place. The accompanying LICENSE contains the GNU GPL version 2 terms.
