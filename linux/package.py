"""Package the compiled Linux x86-64 application: a .tar.xz to run from any
folder, a .deb for Debian and Ubuntu, and an .rpm for Fedora and openSUSE.

    python3 linux/package.py [--exe FILE] [--out DIR] [tar] [deb] [rpm]

Without a list it makes all three. The .deb needs dpkg-deb and appstreamcli
(Debian packages dpkg and appstream), the .rpm needs rpmbuild (package rpm).
Set SOURCE_DATE_EPOCH to choose the date that files get.
"""
from pathlib import Path
import argparse, gzip, hashlib, io, os, re, shutil, struct, subprocess, tarfile, tempfile, textwrap, time

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("--exe", type=Path, default=root / "target/release/wordpad-plus-plus")
parser.add_argument("--out", type=Path, default=root)
parser.add_argument("kinds", nargs="*", help="tar, deb and rpm")
args = parser.parse_args()
full = re.search(r'^version = "(\d+\.\d+\.\d+)"', (root/"Cargo.toml").read_text(), re.M)[1]
version = full.rsplit(".", 1)[0]
exe = args.exe.read_bytes()
if exe[:6] != b"\x7fELF\x02\x01" or exe[18:20] != b"\x3e\x00":
    raise SystemExit("Expected a 64-bit Linux x86-64 application")
args.out.mkdir(parents=True, exist_ok=True)
when = int(os.environ.get("SOURCE_DATE_EPOCH", args.exe.stat().st_mtime))

app_id = "io.github.arcana42.WordpadPlusPlus"
# The App Center shows the package's name as its title.
package = "wordpad++"
publisher = "Wordpad++ <joe@wordpad-plus-plus.com>"
site = "https://github.com/arcana42/Wordpad-plus-plus"
summary = "Document and OneNote notebook editor"
# Counts packages made of the same version.
build = 3
# Installing stops on a processor the program can't run on (see
# .cargo/config.toml), before anything is changed.
runs_here = """for loader in /lib64/ld-linux-x86-64.so.2 /usr/lib64/ld-linux-x86-64.so.2; do
    [ -x "$loader" ] || continue
    if "$loader" --help 2>/dev/null | grep -q 'x86-64-v2' && ! "$loader" --help | grep -q 'x86-64-v3 (supported'; then
        echo "Wordpad++ needs a processor with x86-64-v3 (AVX2), which this computer doesn't have." >&2
        exit 1
    fi
    break
done
"""
about = [
    "Wordpad++ edits Word (.docx), OpenDocument (.odt), RTF and text documents, opens and saves OneNote notebooks and Obsidian vaults, and exports PDF.",
    "File > Sync keeps a folder the same on your computers and phones. It uses Syncthing, a separate program, which is installed along with this one unless you leave out recommended packages. It only starts when you choose Sync.",
    "Publisher: " + publisher,
]


def text(path):
    return (root/path).read_bytes().replace(b"\r\n", b"\n")


def pictures(ico):
    """The PNG pictures of an .ico file, by size."""
    ico = (root/ico).read_bytes()
    for i in range(struct.unpack_from("<H", ico, 4)[0]):
        offset = 6 + i * 16
        length, start = struct.unpack_from("<II", ico, offset+8)
        png = ico[start:start+length]
        if png.startswith(b"\x89PNG\r\n\x1a\n"):
            yield ico[offset] or 256, png


def tar():
    name = f"wordpad-plus-plus-{version}-linux-x86_64"
    output = args.out / (name + ".tar.xz")
    with tarfile.open(output, "w:xz", preset=6) as archive:
        def put(path, data, mode=0o644):
            entry = tarfile.TarInfo(name + "/" + path)
            entry.size = len(data)
            entry.mode = mode
            entry.mtime = when
            entry.uname = entry.gname = "root"
            archive.addfile(entry, io.BytesIO(data))

        put("wordpad-plus-plus", exe, 0o755)
        put("install.sh", text("linux/install-binary.sh"), 0o755)
        put("WordpadPlusPlus.desktop", text("linux/WordpadPlusPlus.desktop"))
        put("LICENSE", (root/"LICENSE").read_bytes())
        put("RELEASE-NOTES.md", (root/f"Wordpad-{version}-Release-Notes.md").read_bytes())
        put("README.md", (root/"linux/README-binary.md").read_bytes())
        put("file-types.sh", text("linux/file-types.sh"), 0o755)
        put("wordpad-plus-plus.xml", text("linux/wordpad-plus-plus.xml"))
        for size, png in pictures("src/wordpad.ico"):
            put(f"icons/hicolor/{size}x{size}/apps/{app_id}.png", png)
            put(f"icons/hicolor/{size}x{size}/mimetypes/wordpad-plus-plus-document.png", png)
        for size, png in pictures("icons/Writer-Purple-Quill.ico"):
            put(f"icons/hicolor/{size}x{size}/mimetypes/wordpad-plus-plus-note.png", png)
    return output


def installed(to):
    """Lay out the files the .deb and the .rpm both install under `to`."""
    def put(path, data, mode=0o644):
        path = to / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        path.chmod(mode)

    put("usr/bin/wordpad-plus-plus", exe, 0o755)
    put("usr/libexec/wordpad-plus-plus/file-types", text("linux/file-types.sh"), 0o755)
    put("usr/share/applications/WordpadPlusPlus.desktop", text("linux/WordpadPlusPlus.desktop"))
    put("usr/share/mime/packages/wordpad-plus-plus.xml", text("linux/wordpad-plus-plus.xml"))
    put(f"usr/share/metainfo/{app_id}.metainfo.xml",
        text(f"linux/{app_id}.metainfo.xml").replace(b"@DATE@", time.strftime("%Y-%m-%d", time.gmtime(when)).encode()))
    # The same pictures as on Windows: the blue quill for the program and for
    # documents, the purple one for OneNote files and Markdown notes.
    for design, names in [("Blue", ["apps/" + app_id, "mimetypes/wordpad-plus-plus-document"]),
                          ("Purple", ["mimetypes/wordpad-plus-plus-note"])]:
        large = (root/f"icons/Writer-{design}-Quill.png").read_bytes()
        for size, png in [*pictures(f"icons/Writer-{design}-Quill.ico"), (512, large)]:
            for name in names:
                put(f"usr/share/icons/hicolor/{size}x{size}/{name}.png", png)
    put(f"usr/share/doc/{package}/README.md", text("README.md"))


def date_all(folder):
    for path in [folder, *folder.rglob("*")]:
        if path.is_dir():
            path.chmod(0o755)
        os.utime(path, (when, when), follow_symlinks=False)


def catalog(metainfo):
    """What Ubuntu's App Center knows about an installed program comes from
    AppStream catalogs. It doesn't read the metainfo file."""
    xml = metainfo.read_text(encoding="utf-8").split("?>", 1)[1]
    xml = re.sub(r"\s*<(developer_name|update_contact)>.*", "", xml)
    xml = xml.replace("</id>", f"</id>\n  <pkgname>{package}</pkgname>", 1)
    with tempfile.TemporaryDirectory() as folder:
        source, made = Path(folder)/"catalog.xml", Path(folder)/"catalog.yml"
        source.write_text(f'<components version="0.16" origin="wordpad-plus-plus">{xml}</components>', encoding="utf-8")
        subprocess.run(["appstreamcli", "convert", str(source), str(made)], check=True, stdout=subprocess.DEVNULL)
        yml = made.read_text(encoding="utf-8")
    # The App Center reads the publisher from the older field.
    yml = yml.replace("\nDeveloper:\n", "\nDeveloperName:\n  C: Wordpad++\nDeveloper:\n", 1)
    assert "DeveloperName" in yml
    return gzip.compress(yml.encode(), 9, mtime=when)


def deb():
    with tempfile.TemporaryDirectory() as folder:
        folder = Path(folder) / "root"
        installed(folder)
        doc = folder / "usr/share/doc" / package
        notes = f"{package} ({full}-{build}) stable; urgency=medium\n\n  * See {site}/releases\n\n -- {publisher}  " \
            + time.strftime("%a, %d %b %Y %H:%M:%S +0000", time.gmtime(when)) + "\n"
        (doc/"changelog.Debian.gz").write_bytes(gzip.compress(notes.encode(), 9, mtime=when))
        (doc/"copyright").write_text(
            "Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/\n"
            f"Upstream-Name: Wordpad++\nUpstream-Contact: {publisher}\nSource: {site}\n\n"
            "Files: *\nCopyright: The Wordpad++ authors\nLicense: GPL-2\n"
            " On Debian systems, the full text of the GNU General Public License,\n"
            " version 2, is in /usr/share/common-licenses/GPL-2.\n", encoding="utf-8")
        # Ubuntu's icon theme draws Markdown, Word and OpenDocument files itself,
        # and GTK would show those. In the theme's own folders ours come first.
        for size in (16, 24, 32, 48, 256):
            for scale, suffix in ((1, ""), (2, "@2x")):
                for name in ("wordpad-plus-plus-document.png", "wordpad-plus-plus-note.png"):
                    link = folder / f"usr/share/icons/Yaru/{size}x{size}{suffix}/mimetypes" / name
                    link.parent.mkdir(parents=True, exist_ok=True)
                    link.symlink_to(f"../../../hicolor/{size*scale}x{size*scale}/mimetypes/{name}")
        yml = folder / "usr/share/swcatalog/yaml/wordpad-plus-plus.yml.gz"
        yml.parent.mkdir(parents=True)
        yml.write_bytes(catalog(folder/f"usr/share/metainfo/{app_id}.metainfo.xml"))
        files = sorted(p for p in folder.rglob("*") if p.is_file() and not p.is_symlink())
        size = sum((p.stat().st_size + 1023) // 1024 for p in files)
        control = folder / "DEBIAN"
        control.mkdir()
        (control/"md5sums").write_text("".join(
            f"{hashlib.md5(p.read_bytes()).hexdigest()}  {p.relative_to(folder)}\n" for p in files))
        description = "\n .\n".join(textwrap.fill(p, 76, initial_indent=" ", subsequent_indent=" ") for p in about)
        # Versions that Debian 12 has. Newer releases provide the same names.
        (control/"control").write_text(f"""Package: {package}
Version: {full}-{build}
Architecture: amd64
Maintainer: {publisher}
Installed-Size: {size}
Depends: libc6 (>= 2.34), libcairo2 (>= 1.16), libgcc-s1 (>= 4.2), libgdk-pixbuf-2.0-0 (>= 2.42), libglib2.0-0 (>= 2.66), libgraphene-1.0-0 (>= 1.10), libgtk-4-1 (>= 4.8), libpango-1.0-0 (>= 1.50), libpangocairo-1.0-0 (>= 1.50), desktop-file-utils, hicolor-icon-theme, shared-mime-info
Recommends: syncthing, glib-networking
Suggests: fonts-crosextra-carlito, fonts-crosextra-caladea, fonts-liberation2
Section: editors
Priority: optional
Homepage: {site}
Description: {summary}
{description}
""", encoding="utf-8")
        (control/"preinst").write_text("""#!/bin/sh
set -e
case "$1" in
install|upgrade)
""" + runs_here + """    ;;
esac
""")
        yaru = """if [ -e /usr/share/icons/Yaru/index.theme ] && command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q -f /usr/share/icons/Yaru || true
fi
"""
        (control/"postinst").write_text("""#!/bin/sh
set -e
if [ "$1" = configure ]; then
    # An earlier package made this one.
    rm -f /usr/share/mime/packages/wordpad-plus-plus-documents.xml
    /usr/libexec/wordpad-plus-plus/file-types add /etc/xdg/mimeapps.list
fi
[ "$1" != configure ] || """ + yaru)
        (control/"postrm").write_text("""#!/bin/sh
set -e
[ "$1" != remove ] || """ + yaru)
        (control/"prerm").write_text("""#!/bin/sh
set -e
if [ "$1" = remove ]; then
    /usr/libexec/wordpad-plus-plus/file-types remove /etc/xdg/mimeapps.list
fi
""")
        for script in ("preinst", "postinst", "prerm", "postrm"):
            (control/script).chmod(0o755)
        date_all(folder)
        output = args.out / f"wordpad-plus-plus_{version}_amd64.deb"
        subprocess.run(["dpkg-deb", "--root-owner-group", "-Zxz", "--build", str(folder), str(output)], check=True,
                       env=dict(os.environ, SOURCE_DATE_EPOCH=str(when)))
    return output


def rpm():
    with tempfile.TemporaryDirectory() as folder:
        folder = Path(folder)
        tree = folder / "tree"
        installed(tree)
        licenses = tree / "usr/share/licenses" / package
        licenses.mkdir(parents=True)
        shutil.copyfile(root/"LICENSE", licenses/"LICENSE")
        date_all(tree)
        listed = []
        for p in sorted(p for p in tree.rglob("*") if p.is_file()):
            p = "/" + str(p.relative_to(tree))
            kind = "%doc " if "/share/doc/" in p else "%license " if "/share/licenses/" in p else ""
            listed.append(kind + p)
        listed += ["%dir /usr/libexec/wordpad-plus-plus", f"%dir /usr/share/doc/{package}", f"%dir /usr/share/licenses/{package}"]
        # Fedora and openSUSE do this by themselves; others may not.
        noted = "".join(f"command -v {c} >/dev/null 2>&1 && {c} {d} >/dev/null 2>&1 || :\n" for c, d in
                        [("update-mime-database", "/usr/share/mime"), ("update-desktop-database", "/usr/share/applications")])
        spec = folder / "wordpad.spec"
        newline = "\n"
        spec.write_text(f"""%global debug_package %{{nil}}
%global __os_install_post %{{nil}}
%global _build_id_links none
%global _binary_payload w9.xzdio
Name: {package}
Version: {full}
Release: {build}
Summary: {summary}
License: GPL-2.0-only
Group: Productivity/Office/Word Processor
URL: {site}
BugURL: {site}/issues
Vendor: Wordpad++
Packager: {publisher}
BuildArch: x86_64
# By library name, which Fedora and openSUSE share. The program also uses
# newer calls of the C library when it has them, which rpm would insist on.
AutoReqProv: no
Provides: wordpad-plus-plus = %{{version}}-%{{release}}
Provides: application()
Provides: application(WordpadPlusPlus.desktop)
Requires: libc.so.6(GLIBC_2.34)(64bit)
Requires: libm.so.6()(64bit)
Requires: libgcc_s.so.1()(64bit)
Requires: libcairo.so.2()(64bit)
Requires: libgdk_pixbuf-2.0.so.0()(64bit)
Requires: libgio-2.0.so.0()(64bit)
Requires: libglib-2.0.so.0()(64bit)
Requires: libgobject-2.0.so.0()(64bit)
Requires: libgraphene-1.0.so.0()(64bit)
Requires: libgtk-4.so.1()(64bit)
Requires: libpango-1.0.so.0()(64bit)
Requires: libpangocairo-1.0.so.0()(64bit)
Requires: desktop-file-utils
Requires: hicolor-icon-theme
Requires: shared-mime-info
Requires: /bin/sh
Conflicts: gtk4 < 4.8
Conflicts: libgtk-4-1 < 4.8
Recommends: syncthing
Recommends: glib-networking

%description
{(newline * 2).join(about)}

%install
cp -a {tree}/. %{{buildroot}}

%pre
{runs_here}
%post
/usr/libexec/wordpad-plus-plus/file-types add /etc/xdg/mimeapps.list || :
{noted}
%preun
if [ "$1" = 0 ]; then
    /usr/libexec/wordpad-plus-plus/file-types remove /etc/xdg/mimeapps.list || :
fi

%postun
{noted}

%files
%defattr(-,root,root,-)
{newline.join(listed)}
""", encoding="utf-8")
        subprocess.run(["rpmbuild", "-bb", "--quiet", "--target", "x86_64", "--define", f"_topdir {folder}/build",
                        "--define", "use_source_date_epoch_as_buildtime 1", "--define", "_buildhost wordpad-plus-plus",
                        "--define", "clamp_mtime_to_source_date_epoch 1", str(spec)],
                       check=True, env=dict(os.environ, SOURCE_DATE_EPOCH=str(when)))
        output = args.out / f"wordpad-plus-plus-{version}.x86_64.rpm"
        shutil.copyfile(next((folder/"build/RPMS").rglob("*.rpm")), output)
    return output


for kind in args.kinds or ["tar", "deb", "rpm"]:
    print({"tar": tar, "deb": deb, "rpm": rpm}[kind]())
