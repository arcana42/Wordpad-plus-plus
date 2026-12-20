"""Package the compiled Linux x86-64 application and its desktop launcher."""
from pathlib import Path
import argparse, io, struct, tarfile, re

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument("--exe", type=Path, default=root / "target/release/wordpad-plus-plus")
parser.add_argument("--out", type=Path, default=root)
args = parser.parse_args()
version = re.search(r'^version = "(\d+\.\d+)\.', (root/"Cargo.toml").read_text(), re.M)[1]
name = f"wordpad-plus-plus-{version}-linux-x86_64"
exe = args.exe.read_bytes()
if exe[:6] != b"\x7fELF\x02\x01" or exe[18:20] != b"\x3e\x00":
    raise SystemExit("Expected a 64-bit Linux x86-64 application")
args.out.mkdir(parents=True, exist_ok=True)
output = args.out / (name + ".tar.xz")
with tarfile.open(output, "w:xz", preset=6) as package:
    def put(path, data, mode=0o644):
        entry = tarfile.TarInfo(name + "/" + path)
        entry.size = len(data)
        entry.mode = mode
        entry.mtime = int(args.exe.stat().st_mtime)
        entry.uname = entry.gname = "root"
        package.addfile(entry, io.BytesIO(data))

    put("wordpad-plus-plus", exe, 0o755)
    put("install.sh", (root/"linux/install-binary.sh").read_bytes().replace(b"\r\n", b"\n"), 0o755)
    put("WordpadPlusPlus.desktop", (root/"linux/WordpadPlusPlus.desktop").read_bytes().replace(b"\r\n", b"\n"))
    put("LICENSE", (root/"LICENSE").read_bytes())
    put("RELEASE-NOTES.md", (root/f"Wordpad-{version}-Release-Notes.md").read_bytes())
    put("README.md", (root/"linux/README-binary.md").read_bytes())
    ico = (root/"src/wordpad.ico").read_bytes()
    for i in range(struct.unpack_from("<H", ico, 4)[0]):
        offset = 6 + i * 16
        size = ico[offset] or 256
        length, start = struct.unpack_from("<II", ico, offset+8)
        png = ico[start:start+length]
        if png.startswith(b"\x89PNG\r\n\x1a\n"):
            put(f"icons/hicolor/{size}x{size}/apps/io.github.arcana42.WordpadPlusPlus.png", png)
print(output)
