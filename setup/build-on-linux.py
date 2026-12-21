"""Build the Windows installer on Linux by running setup/build.py unchanged.

build.py drives the Windows Installer API (msi.dll), MakeCab, PowerShell and
the .NET Framework C# compiler. This script gives it Linux stand-ins:

- msi.dll calls go to libmsi (msitools), which imports the same .idt tables.
- MakeCab's directive file is read and the cabinet made with gcab (MSZIP).
- The FileVersion check reads the version resource of the executable.
- csc.exe becomes Mono's mcs, compiling against Mono's .NET Framework 4.8
  reference assemblies (lib/mono/4.8-api), so every call exists on Windows.
  Mono's own runtime library has newer overloads, such as
  String.TrimEnd(char), that .NET Framework lacks. mcs has no
  /win32manifest, so the icon, manifest and version details that csc would
  add go in a Win32 resource file made with windres.

Requires the system Python with PyGObject, gir1.2-libmsi-1.0, gcab, mono-devel
(for the 4.8-api reference assemblies) and x86_64-w64-mingw32-windres.

    python3 setup/build-on-linux.py --exe path/to/Wordpad++.exe [--out DIR]
"""
from pathlib import Path
import codecs, ctypes, os, re, shutil, subprocess, sys, tempfile

import gi

gi.require_version("Libmsi", "1.0")
from gi.repository import Gio, Libmsi  # noqa: E402

here = Path(__file__).resolve().parent

# build.py writes the MakeCab directives in the Windows ANSI code page.
codecs.register(lambda name: codecs.lookup("cp1252") if name == "mbcs" else None)


class Msi:
    """The msi.dll functions build.py calls, on libmsi. Handles are ints."""

    def __init__(self):
        self.objects, self.next = {}, 1

    def _put(self, obj):
        self.objects[self.next] = obj
        self.next += 1
        return self.next - 1

    @staticmethod
    def _out(ref, value):
        ref._obj.value = value  # the c_uint passed with byref()

    def __getattr__(self, name):
        method = getattr(self, "_" + name, None)
        if method is None:
            raise AttributeError(name)

        def call(*args):
            # ctypes passes a c_uint handle as its value.
            args = [a.value if isinstance(a, ctypes.c_uint) else a for a in args]
            try:
                method(*args)
                return 0
            except Exception as e:  # report like a Windows Installer error
                print(name, "failed:", e, file=sys.stderr)
                return 1627

        return call

    def _MsiOpenDatabaseW(self, path, mode, ref):
        assert mode == 3, "build.py creates a new database"
        db = Libmsi.Database.new(str(Path(path).resolve()), Libmsi.DbFlags.CREATE, None)
        self._out(ref, self._put(db))

    def _MsiGetSummaryInformationW(self, db, _path, updates, ref):
        self._out(ref, self._put(Libmsi.SummaryInfo.new(self.objects[db], updates)))

    def _MsiSummaryInfoSetPropertyW(self, si, prop, kind, value, _time, text):
        si = self.objects[si]
        if kind == 30:
            si.set_string(Libmsi.Property(prop), text)
        else:
            si.set_int(Libmsi.Property(prop), value)

    def _MsiSummaryInfoPersist(self, si):
        self.objects[si].persist()

    def _MsiDatabaseImportW(self, db, folder, name):
        self.objects[db].import_(str(Path(folder) / name))

    def MsiCreateRecord(self, count):  # returns a handle, as in msi.dll
        return self._put(Libmsi.Record.new(count))

    def _MsiRecordSetStringW(self, rec, field, text):
        self.objects[rec].set_string(field, text)

    def _MsiRecordSetStreamW(self, rec, field, path):
        stream = Gio.File.new_for_path(str(path)).read(None)
        self.objects[rec].set_stream(field, stream, os.path.getsize(path), None)

    def _MsiDatabaseOpenViewW(self, db, sql, ref):
        self._out(ref, self._put(Libmsi.Query.new(self.objects[db], sql)))

    def _MsiViewExecute(self, view, rec):
        self.objects[view].execute(self.objects[rec] if rec else None)

    def _MsiViewClose(self, view):
        self.objects[view].close()

    def _MsiDatabaseCommit(self, db):
        self.objects[db].commit()

    def _MsiCloseHandle(self, handle):
        self.objects.pop(handle, None)


def makecab(ddf):
    """Make the cabinet a MakeCab directive file describes, with gcab."""
    lines = Path(ddf).read_text(encoding="cp1252").splitlines()
    name = next(l.split("=", 1)[1] for l in lines if l.startswith(".Set CabinetNameTemplate="))
    files = [re.fullmatch(r'"(.*)" (\S+)', l).groups() for l in lines if l.startswith('"')]
    with tempfile.TemporaryDirectory() as staging:
        # gcab stores each file under its own name, which must be the File key.
        for source, key in files:
            shutil.copyfile(source, Path(staging) / key)
        subprocess.run(["gcab", "-c", "-z", "-n", str(Path(name).resolve())]
                       + [str(Path(staging) / key) for _, key in files], check=True)


def file_version(path):
    """The FileVersion string of a Windows executable, like PowerShell's."""
    data = Path(path).read_bytes()
    key = "FileVersion".encode("utf-16-le") + b"\0\0"
    at = data.find(key)
    if at < 0:
        return ""
    at += len(key)
    at += -at % 4  # values start on a 32-bit boundary
    end = at
    while data[end:end + 2] != b"\0\0":
        end += 2
    return data[at:end].decode("utf-16-le")


def compile_setup(args):
    """Run Mono's mcs with csc.exe's arguments, putting the icon, manifest
    and version details that csc would add in a Win32 resource file."""
    options = {}
    sources, resources = [], []
    for a in args[1:]:
        # A switch is /name or /name:value; anything else (even an absolute
        # Linux path) is a source file.
        switch = re.fullmatch(r"/([a-z0-9]+\+?)(?::(.*))?", a)
        if not switch:
            sources.append(a)
            continue
        key, value = switch[1], switch[2] or ""
        if key == "resource":
            resources.append(value)
        else:
            options[key] = value
    source = Path(sources[0]).read_text(encoding="utf-8")
    attr = dict(re.findall(r'\[assembly: Assembly(\w+)\("([^"]*)"\)\]', source))
    out = options["out"]
    v = attr["FileVersion"]
    q = lambda s: '"' + s.replace('"', '""') + '"'
    rc = f"""LANGUAGE 0, 0
32512 ICON {q(options['win32icon'])}
1 24 {q(options['win32manifest'])}
1 VERSIONINFO
FILEVERSION {v.replace('.', ',')}
PRODUCTVERSION {v.replace('.', ',')}
FILEFLAGSMASK 0x3F
FILEOS 0x4
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "000004b0"
    BEGIN
      VALUE "Comments", {q(attr['Description'])}
      VALUE "CompanyName", {q(attr['Company'])}
      VALUE "FileDescription", {q(attr['Title'])}
      VALUE "FileVersion", {q(v)}
      VALUE "InternalName", {q(out)}
      VALUE "LegalCopyright", " "
      VALUE "OriginalFilename", {q(out)}
      VALUE "ProductName", {q(attr['Product'])}
      VALUE "ProductVersion", {q(attr.get('InformationalVersion', v))}
      VALUE "Assembly Version", {q(attr['Version'])}
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0, 1200
  END
END
"""
    Path("Setup.rc").write_text(rc, encoding="utf-8")
    subprocess.run(["x86_64-w64-mingw32-windres", "-c", "65001", "-O", "res",
                    "Setup.rc", "Setup.res"], check=True)
    api = Path("/usr/lib/mono/4.8-api")
    if not (api / "mscorlib.dll").exists():
        raise SystemExit("Install mono-devel for the .NET Framework 4.8 reference assemblies")
    command = ["mcs", "-nologo", "-sdk:4.8", "-target:" + options["target"],
               "-platform:" + options["platform"], "-optimize+", "-codepage:utf8",
               "-out:" + out, "-win32res:Setup.res",
               "-r:System.dll", "-r:System.Core.dll", "-r:System.Drawing.dll",
               "-r:System.Windows.Forms.dll"]
    command += ["-resource:" + r for r in resources] + sources
    subprocess.run(command, check=True)


real_run, real_output = subprocess.run, subprocess.check_output


def run(args, *rest, **kw):
    tool = Path(args[0]).name.lower()
    if tool == "makecab.exe":
        makecab(args[2])
        return subprocess.CompletedProcess(args, 0)
    if tool == "csc.exe":
        compile_setup(args)
        return subprocess.CompletedProcess(args, 0)
    return real_run(args, *rest, **kw)


def check_output(args, *rest, env=None, **kw):
    if Path(args[0]).name.lower() == "powershell.exe":
        return file_version((env or os.environ)["WPP_PAYLOAD"]) + "\n"
    return real_output(args, *rest, env=env, **kw)


if __name__ == "__main__":
    os.environ.setdefault("WINDIR", "/nonexistent/Windows")
    ctypes.WinDLL = lambda name: Msi()
    subprocess.run, subprocess.check_output = run, check_output
    sys.argv[0] = str(here / "build.py")
    code = compile((here / "build.py").read_text(encoding="utf-8"), str(here / "build.py"), "exec")
    exec(code, {"__name__": "__main__", "__file__": str(here / "build.py")})
