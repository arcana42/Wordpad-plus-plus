using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Net;
using System.Security.Cryptography;
using Microsoft.Win32;

// Syncthing does the syncing for File > Sync. It is a separate program and is
// not in this installer. When the user asks for it, Setup downloads Syncthing
// Windows Setup, which Syncthing's documentation lists, and that downloads the
// newest Syncthing from its own releases. It installs for this account only,
// with its own entry under Installed apps, and starts when the user signs in.
static class Syncthing {
    // This exact file runs and nothing else. For a newer one, change all three.
    const string Url="https://github.com/Bill-Stewart/SyncthingWindowsSetup/releases/download/v2.1.1/syncthing-windows-setup-v2.1.1.exe";
    const string Hash="DD255E8B8E59A0FFF25A0E09959A2C76F10FCE91BFDC8AB931D3436F483FCE51";
    const long Size=4306764;
    const string Uninstall=@"Software\Microsoft\Windows\CurrentVersion\Uninstall\{1EEA2B6F-FD76-47D7-B74C-03E14CF043F9}_is1";

    static string Local(string path) {
        return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),path);
    }
    static string Installed { get { return Local(@"Programs\Syncthing\syncthing.exe"); } }

    // Any sign of a Syncthing on this computer. Setup leaves it as it is, and
    // so it does when it can't tell: then this is null.
    public static bool? Present() {
        try {
            if (File.Exists(Installed) || File.Exists(Local(@"Syncthing\config.xml"))) return true;
            foreach (string name in new[]{"STCONFDIR","STHOMEDIR"}) {
                string dir=Environment.GetEnvironmentVariable(name);
                if (!String.IsNullOrEmpty(dir) && File.Exists(Path.Combine(dir,"config.xml"))) return true;
            }
            Process[] running=Process.GetProcessesByName("syncthing");
            foreach (Process p in running) p.Dispose();
            if (running.Length>0) return true;
            foreach (RegistryKey root in new[]{Registry.CurrentUser,Registry.LocalMachine})
                using (RegistryKey key=root.OpenSubKey(Uninstall)) if (key!=null) return true;
            return (Environment.GetEnvironmentVariable("PATH") ?? "").Split(';').Any(d => {
                try { return d.Trim().Length>0 && File.Exists(Path.Combine(d.Trim().Trim('"'),"syncthing.exe")); }
                catch (ArgumentException) { return false; }
            });
        } catch (Exception) { return null; }
    }

    static void Download(Stream to) {
        var request=(HttpWebRequest)WebRequest.Create(Url);
        request.UserAgent="Wordpad-plus-plus-Setup";
        request.Timeout=request.ReadWriteTimeout=30000;
        if (request.Proxy!=null) request.Proxy.Credentials=CredentialCache.DefaultCredentials;
        using (WebResponse response=request.GetResponse())
        using (Stream from=response.GetResponseStream()) {
            var part=new byte[81920];
            long total=0;
            int n;
            while ((n=from.Read(part,0,part.Length))>0) {
                if ((total+=n)>Size) break;
                to.Write(part,0,n);
            }
        }
    }

    static void NotHere() {
        if (Present()!=false) throw new InvalidOperationException("There may be one on this computer already, so Setup didn't add another.");
    }

    // Throws with the reason when it can't be done. Wordpad++ is installed by
    // then, and stays installed.
    public static void Install() {
        string temp=Path.Combine(Path.GetTempPath(),"WordpadSetup-"+Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(temp);
        string exe=Path.Combine(temp,"syncthing-windows-setup.exe");
        try {
            NotHere();
            using (var file=new FileStream(exe,FileMode.CreateNew,FileAccess.Write,FileShare.None)) Download(file);
            // Kept open for reading, so that what was checked is what runs.
            using (var file=new FileStream(exe,FileMode.Open,FileAccess.Read,FileShare.Read)) {
                using (var sha=SHA256.Create())
                    if (BitConverter.ToString(sha.ComputeHash(file)).Replace("-","")!=Hash)
                        throw new InvalidDataException("The download isn't the expected file, so it was not run.");
                // One can have come in the minutes since the window opened.
                NotHere();
                var info=new ProcessStartInfo(exe,"/CURRENTUSER /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCONFIGPAGE") {UseShellExecute=false,WorkingDirectory=temp};
                using (Process process=Process.Start(info)) {
                    if (!process.WaitForExit(600000)) throw new TimeoutException("Its setup is taking too long.");
                    if (process.ExitCode!=0) throw new IOException("Its setup stopped ("+process.ExitCode+").");
                }
            }
            if (!File.Exists(Installed)) throw new IOException("Syncthing couldn't be downloaded.");
        } finally {
            try { File.Delete(exe); Directory.Delete(temp,false); }
            catch (IOException) {} catch (UnauthorizedAccessException) {}
        }
    }
}
