# Wordpad++ 0.7 setup for Windows x64

Run Wordpad-plus-plus-0.7-installer.exe from a local folder. This is a self-contained Windows Forms wizard with an embedded per-user MSI. It needs Windows Installer and .NET Framework 4.8 on Windows 10 or 11 x64. It installs Wordpad++ for editing documents, Markdown files and OneNote notebooks.

Choose a new or empty folder that your account can write to. By default Setup installs to %LOCALAPPDATA%\Programs\Wordpad++. The Start menu shortcut and both groups of file types are checked initially. The desktop shortcut is optional.

- Documents use the blue quill for .docx, .rtf, .odt and .md. This option also lists Wordpad++ under **Open with** for every other file type, which opens as plain text when it is UTF-8 text (.log, .ini, .csv and so on).
- OneNote files use the purple quill for .one, .onepkg and .onetoc2.

These options register Wordpad++ for Open with. The finish page offers to open Windows Default apps, where you can choose the default for each file type. The installer leaves your existing default choices intact.

Run the setup EXE again to repair or remove this version. You can also uninstall through Windows Settings. Keep the setup EXE for repairs. The local build is unsigned and requires no certificate import.

## Rebuild

Use a clean source folder on Windows x64. Install the Rust prerequisites listed in the project README and Python 3.10 or later. From the source root in PowerShell, run the following commands.

~~~powershell
.\build.ps1
python .\setup\build.py
~~~

The file to distribute is setup\out\Wordpad-plus-plus-0.7-installer.exe. The MSI and other files in the output folder are build intermediates. The packaging script uses the Windows Installer API, MakeCab and the .NET Framework C# compiler. Pass --exe and --out to use other paths.

## Build on Linux

`setup/build-on-linux.py` runs `build.py` unchanged with Linux stand-ins: libmsi (msitools) for the Windows Installer API, gcab for MakeCab and Mono's C# compiler for csc. The MSI tables and summary information come out the same as on Windows. The wizard compiles against Mono's .NET Framework 4.8 reference assemblies, so it only uses methods that .NET Framework 4.8 has, and the icon, manifest and version details go in as Win32 resources. On Ubuntu 24.04, install `gir1.2-libmsi-1.0 python3-gi gcab mono-devel binutils-mingw-w64-x86-64`, then run the following with the system Python and a Windows build of Wordpad++ 0.7.

~~~sh
/usr/bin/python3 setup/build-on-linux.py --exe path/to/Wordpad++.exe --out setup/out
~~~

## Test without installation

Use a fresh test account without Wordpad++ installed and an empty output directory for the build. From the source root, run the following after building.

~~~powershell
Set-Location .\setup\out
& "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /platform:x64 /win32manifest:..\Setup.manifest ..\CheckWizard.cs
.\CheckWizard.exe
python ..\verify.py ..\..\Wordpad++.exe
~~~

CheckWizard renders six pages off-screen and exercises navigation and option retention. It skips the installation action. The verification script checks the embedded cabinet, license, executable, all 16 combinations of optional features, path handling, registry entries and icon settings using the Windows Installer API. It does not write file associations. Before publishing a release, test installation, launching from Explorer, repair and removal in a clean Windows profile.
