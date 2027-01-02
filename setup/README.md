# Wordpad++ 0.9 setup for Windows x64

Run Wordpad-plus-plus-0.9-installer.exe from a local folder. This is a self-contained Windows Forms wizard with an embedded per-user MSI. It needs Windows Installer and .NET Framework 4.8 on Windows 10 or 11 x64. It installs Wordpad++ for editing documents, Markdown files and OneNote notebooks.

Choose a new or empty folder that your account can write to. By default Setup installs to %LOCALAPPDATA%\Programs\Wordpad++. If an earlier version is installed, Setup offers its folder and updates it there. The Start menu shortcut and both groups of file types are checked initially. The desktop shortcut is optional.

- Documents use the blue quill for .docx, .rtf and .odt. This option also lists Wordpad++ under **Open with** for every other file type, which opens as plain text when it is UTF-8 text (.log, .ini, .csv and so on). Plain text files keep their usual icon, also if you choose Wordpad++ for them.
- OneNote files and Markdown notes use the purple quill for .one, .onepkg, .onetoc2 and .md.
- PDF files use the orange quill.

Documents, OneNote files, Markdown notes and PDF files open in Wordpad++ with a double click, also when other programs for them are installed. Text files keep the program they have and list Wordpad++ under **Open with**. Where Windows is set to another program for a type, because you chose it or because it came that way, as Microsoft Edge often does for PDF files, it keeps to that and lets no installer change it. The finish page then names those types and offers to open Windows Default apps, where you can choose Wordpad++ for them. Removing Wordpad++ gives the types back to the programs installed for everyone.

## Syncthing

**Syncthing, for File > Sync** is off unless you check it. Syncthing is a separate program and isn't in this installer. When checked, Setup downloads [Syncthing Windows Setup](https://github.com/Bill-Stewart/SyncthingWindowsSetup) 2.1.1, a community installer that Syncthing's documentation lists, and runs it only if its SHA-256 is the one in `Syncthing.cs`. That downloads the newest Syncthing from Syncthing's own releases, about 19 MB together, installs it for your account, starts it, and starts it again whenever you sign in. Windows may ask whether Syncthing may use your network.

If a Syncthing is already on the computer, the option is grayed out and Setup leaves it alone. If the download fails, Wordpad++ is installed all the same. Removing Wordpad++ keeps Syncthing: it has its own entry under Installed apps.

Run the setup EXE again to repair or remove this version. You can also uninstall through Windows Settings. Keep the setup EXE for repairs. The local build is unsigned and requires no certificate import.

## Rebuild

Use a clean source folder on Windows x64. Install the Rust prerequisites listed in the project README and Python 3.10 or later. From the source root in PowerShell, run the following commands.

~~~powershell
.\build.ps1
python .\setup\build.py
~~~

The file to distribute is setup\out\Wordpad-plus-plus-0.9-installer.exe. The MSI and other files in the output folder are build intermediates. The packaging script uses the Windows Installer API, MakeCab and the .NET Framework C# compiler. Pass --exe and --out to use other paths.

## Build on Linux

`setup/build-on-linux.py` runs `build.py` unchanged with Linux stand-ins: libmsi (msitools) for the Windows Installer API, gcab for MakeCab and Mono's C# compiler for csc. The MSI tables and summary information come out the same as on Windows. The wizard compiles against Mono's .NET Framework 4.8 reference assemblies, so it only uses methods that .NET Framework 4.8 has, and the icon, manifest and version details go in as Win32 resources. On Ubuntu 24.04, install `gir1.2-libmsi-1.0 python3-gi gcab mono-devel binutils-mingw-w64-x86-64`, then run the following with the system Python and a Windows build of Wordpad++ 0.9.

~~~sh
/usr/bin/python3 setup/build-on-linux.py --exe path/to/Wordpad++.exe --out setup/out
~~~

Before publishing a release, test installation, launching from Explorer, repair and removal in a clean Windows profile.
