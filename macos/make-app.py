"""Assemble Wordpad++.app for Apple Silicon from the cross-compiled executable
and conda-forge's osx-arm64 GTK 4, then ad-hoc sign it with rcodesign.

    python3 macos/make-app.py EXE PREFIX SOURCE OUT_DIR VERSION
"""
import os, plistlib, re, shutil, struct, subprocess, sys
from macholib.MachO import MachO
from macholib.mach_o import LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB, LC_RPATH

exe, prefix, source, out, version = sys.argv[1:6]
prefix = os.path.realpath(prefix)
here = os.path.dirname(os.path.abspath(__file__))
app = os.path.join(out, "Wordpad++.app")
contents = os.path.join(app, "Contents")
res = os.path.join(contents, "Resources")
shutil.rmtree(app, ignore_errors=True)
os.makedirs(os.path.join(contents, "MacOS"))


def macho_info(path):
    deps, rpaths = [], []
    for h in MachO(path).headers:
        for lc, cmd, data in h.commands:
            if lc.cmd in (LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB):
                deps.append(data.rstrip(b"\0").decode())
            elif lc.cmd == LC_RPATH:
                rpaths.append(data.rstrip(b"\0").decode())
    return deps, rpaths


# Libraries and GTK modules, each copied under the path it is loaded by.
modules = [
    os.path.join(d, f)
    for d in (f"{prefix}/lib/gdk-pixbuf-2.0/2.10.0/loaders", f"{prefix}/lib/gtk-4.0/4.0.0/printbackends")
    for f in sorted(os.listdir(d)) if f.endswith(".so")
]
wanted = {}  # path inside the prefix -> real file
todo = [(exe, os.path.join(prefix, "lib"))] + [(m, None) for m in modules]
seen = set()
while todo:
    path, exe_dir = todo.pop()
    if os.path.realpath(path) in seen:
        continue
    seen.add(os.path.realpath(path))
    if path != exe:
        wanted[os.path.relpath(path, prefix)] = os.path.realpath(path)
    deps, rpaths = macho_info(os.path.realpath(path))
    loader_dir = os.path.dirname(path)
    search = [r.replace("@loader_path", loader_dir).replace("@executable_path/../Resources/lib", f"{prefix}/lib") for r in rpaths]
    for d in deps:
        if d.startswith(("/usr/lib/", "/System/")):
            continue
        if d.startswith("@rpath/"):
            found = next((os.path.normpath(os.path.join(r, d[7:])) for r in search if os.path.exists(os.path.join(r, d[7:]))), None)
        elif d.startswith("@loader_path/"):
            found = os.path.normpath(os.path.join(loader_dir, d[13:]))
        else:
            raise SystemExit(f"{path}: unexpected dependency {d}")
        if not found or not found.startswith(prefix):
            raise SystemExit(f"{path}: cannot find {d}")
        todo.append((found, None))
for rel, real in sorted(wanted.items()):
    os.makedirs(os.path.join(res, os.path.dirname(rel)), exist_ok=True)
    shutil.copyfile(real, os.path.join(res, rel))
shutil.copyfile(exe, os.path.join(contents, "MacOS", "wordpad-plus-plus"))
os.chmod(os.path.join(contents, "MacOS", "wordpad-plus-plus"), 0o755)
shutil.copyfile(os.path.join(here, "loaders.cache.in"), os.path.join(res, "lib/gdk-pixbuf-2.0/2.10.0/loaders.cache.in"))

# GTK settings schemas, compiled (the format is the same on both systems).
schemas = os.path.join(res, "share/glib-2.0/schemas")
os.makedirs(schemas)
for f in os.listdir(f"{prefix}/share/glib-2.0/schemas"):
    if f.endswith(".gschema.xml") and "Demo" not in f:
        shutil.copyfile(f"{prefix}/share/glib-2.0/schemas/{f}", os.path.join(schemas, f))
subprocess.run(["glib-compile-schemas", schemas], check=True)

# Icon themes GTK draws its own symbols from (macOS supplies cursors).
for theme, parts in (("hicolor", None), ("Adwaita", ["index.theme", "scalable", "symbolic", "16x16"])):
    src, dst = f"{prefix}/share/icons/{theme}", os.path.join(res, "share/icons", theme)
    if parts is None:
        shutil.copytree(src, dst, symlinks=False)
    else:
        os.makedirs(dst)
        for p in parts:
            (shutil.copytree if os.path.isdir(f"{src}/{p}") else shutil.copyfile)(f"{src}/{p}", f"{dst}/{p}")
    if os.path.exists(f"{dst}/icon-theme.cache"):
        os.remove(f"{dst}/icon-theme.cache")
    subprocess.run(["gtk-update-icon-cache", "-q", "-f", "-t", dst], check=True)

# Fontconfig: the macOS font folders, with its cache in ~/Library/Caches.
fonts = os.path.join(res, "etc/fonts")
os.makedirs(os.path.join(fonts, "conf.d"))
conf = open(f"{prefix}/etc/fonts/fonts.conf").read()
conf = re.sub(r"\s*<cachedir>[^<]*</cachedir>", "", conf)
conf = re.sub(r'\s*<cachedir prefix="xdg">[^<]*</cachedir>', "", conf)
conf = conf.replace("</fontconfig>", "\t<cachedir>~/Library/Caches/Wordpad++/fontconfig</cachedir>\n</fontconfig>")
assert prefix not in conf
open(os.path.join(fonts, "fonts.conf"), "w").write(conf)
for f in os.listdir(f"{prefix}/etc/fonts/conf.d"):
    if f.endswith(".conf"):
        shutil.copyfile(os.path.realpath(f"{prefix}/etc/fonts/conf.d/{f}"), os.path.join(fonts, "conf.d", f))

# An icon, from the PNGs in a Windows icon.
def icns(name, ico):
    ico = open(os.path.join(source, ico), "rb").read()
    pngs = {}
    for i in range(struct.unpack_from("<H", ico, 4)[0]):
        e = 6 + 16 * i
        size = ico[e] or 256
        length, start = struct.unpack_from("<II", ico, e + 8)
        if ico[start:start + 8] == b"\x89PNG\r\n\x1a\n":
            pngs[size] = ico[start:start + length]
    chunks = b"".join(t + struct.pack(">I", len(pngs[s]) + 8) + pngs[s]
                      for t, s in ((b"icp4", 16), (b"icp5", 32), (b"icp6", 64), (b"ic07", 128), (b"ic08", 256)) if s in pngs)
    open(os.path.join(res, name + ".icns"), "wb").write(b"icns" + struct.pack(">I", len(chunks) + 8) + chunks)


# The application's, and that of the PDF files it opens.
icns("Wordpad++", "src/wordpad.ico")
icns("PDF", "icons/Writer-Orange-Quill.ico")

# Document types Wordpad++ can open; Finder keeps your default apps.
def doc(name, exts, utis, role="Editor", **more):
    return {"CFBundleTypeName": name, "CFBundleTypeRole": role, "LSHandlerRank": "Alternate",
            "CFBundleTypeExtensions": exts, "LSItemContentTypes": utis, **more}
info = {
    "CFBundleName": "Wordpad++", "CFBundleDisplayName": "Wordpad++",
    "CFBundleIdentifier": "io.github.arcana42.WordpadPlusPlus",
    "CFBundleExecutable": "wordpad-plus-plus", "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": version, "CFBundleVersion": version + ".0",
    "CFBundleIconFile": "Wordpad++", "CFBundleInfoDictionaryVersion": "6.0",
    "LSMinimumSystemVersion": "11.0", "LSArchitecturePriority": ["arm64"],
    "LSApplicationCategoryType": "public.app-category.productivity",
    "NSHighResolutionCapable": True, "NSHumanReadableCopyright": "GNU General Public License, version 2",
    "CFBundleDocumentTypes": [
        doc("Word document", ["docx"], ["org.openxmlformats.wordprocessingml.document"]),
        doc("OpenDocument text", ["odt"], ["org.oasis-open.opendocument.text"]),
        doc("PDF document", ["pdf"], ["com.adobe.pdf"], CFBundleTypeIconFile="PDF"),
        doc("Rich Text document", ["rtf"], ["public.rtf"]),
        doc("Plain text", ["txt"], ["public.plain-text"]),
        doc("Markdown", ["md", "markdown"], ["net.daringfireball.markdown"]),
        doc("OneNote notebook", ["one", "onetoc2", "onepkg"], ["com.microsoft.onenote.section"]),
        # Open With lists Wordpad++ for any file; UTF-8 text files open as text.
        doc("Text file", [], ["public.text", "public.data"]),
    ],
}
with open(os.path.join(contents, "Info.plist"), "wb") as f:
    plistlib.dump(info, f)
open(os.path.join(contents, "PkgInfo"), "w").write("APPL????")
shutil.copyfile(os.path.join(source, "LICENSE"), os.path.join(res, "LICENSE"))

# Apple Silicon runs only signed code: sign each library and module, then the
# app (ad-hoc; there is no Developer ID certificate).
for rel in sorted(wanted):
    subprocess.run(["rcodesign", "sign", os.path.join(res, rel)], check=True, capture_output=True)
subprocess.run(["rcodesign", "sign", app], check=True, capture_output=True)
print(app, len(wanted), "libraries and modules")
