using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("Wordpad++ Setup - Document and OneNote notebook editor")]
[assembly: AssemblyDescription("Install Wordpad++ 0.9 for documents, Markdown and OneNote notebooks on Windows x64")]
[assembly: AssemblyProduct("Wordpad++")]
[assembly: AssemblyCompany("Wordpad++")]
[assembly: AssemblyVersion("0.9.0.0")]
[assembly: AssemblyFileVersion("0.9.0.0")]

sealed class Setup : Form {
    [DllImport("msi.dll", CharSet=CharSet.Unicode)]
    static extern int MsiQueryProductState(string code);
    [DllImport("msi.dll", CharSet=CharSet.Unicode)]
    static extern int MsiEnumRelatedProducts(string upgradeCode, uint reserved, uint index, StringBuilder code);
    [DllImport("shell32.dll")]
    static extern void SHChangeNotify(int eventId, uint flags, IntPtr a, IntPtr b);
    static Stream Resource(string name) { return typeof(Setup).Assembly.GetManifestResourceStream(name); }
    readonly Bitmap indigo = new Bitmap(Resource("Indigo"));
    readonly Bitmap blue = new Bitmap(Resource("Blue"));
    readonly Bitmap purple = new Bitmap(Resource("Purple"));
    readonly Bitmap orange = new Bitmap(Resource("Orange"));
    readonly Color ink = Color.FromArgb(23,43,66), muted = Color.FromArgb(70,88,109);
    readonly Panel page = new Panel();
    readonly Button back = new Button(), next = new Button(), cancel = new Button();
    readonly TextBox directory = new TextBox();
    readonly CheckBox start = new CheckBox(), desktop = new CheckBox(), docs = new CheckBox(), notes = new CheckBox(), pdf = new CheckBox(), sync = new CheckBox();
    readonly CheckBox run = new CheckBox(), defaults = new CheckBox();
    readonly RadioButton repair = new RadioButton(), remove = new RadioButton();
    readonly bool installed;
    // The folder of an earlier version, which Windows Installer replaces.
    readonly string earlier;
    readonly float scale;
    int step;
    bool busy, removed, restart;
    string problem;
    // Setup never touches a Syncthing that is here already.
    readonly bool? syncs=Syncthing.Present();
    bool synced;
    string syncProblem;
    Label working;
    // File types that Windows is set to open with another program, which the
    // user chose there or came with it. Only the user can change that.
    static List<string> Chosen(bool docs,bool notes,bool pdf) {
        var list=new List<string>();
        foreach (string ext in ((docs?".docx .rtf .odt ":"")+(notes?".one .onepkg .onetoc2 .md ":"")+(pdf?".pdf":"")).Split(new[]{' '},StringSplitOptions.RemoveEmptyEntries)) {
            try {
                string prog=null;
                foreach (string key in new[]{@"UserChoiceLatest\ProgId","UserChoice"})
                    prog=prog ?? Registry.GetValue(@"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\"+ext+@"\"+key,"ProgId",null) as string;
                if (!String.IsNullOrEmpty(prog) && !prog.StartsWith("Arcana42.",StringComparison.OrdinalIgnoreCase) &&
                    !prog.Equals(@"Applications\Wordpad++.exe",StringComparison.OrdinalIgnoreCase)) list.Add(ext);
            } catch (Exception) {}
        }
        return list;
    }
    [STAThread] static void Main() {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        Application.Run(new Setup());
    }

    public Setup() {
        Text = "Wordpad++ 0.9 Setup";
        Icon = Icon.ExtractAssociatedIcon(typeof(Setup).Assembly.Location);
        Font = new Font("Segoe UI",9.5f);
        ForeColor = ink;
        BackColor = Color.FromArgb(243,245,248);
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        AutoScaleMode = AutoScaleMode.None;
        using (Graphics g = CreateGraphics()) scale = g.DpiX/96f;
        ClientSize = new Size(S(592),S(416));
        Put(this,page,0,0,592,358);
        Put(this,back,285,373,91,29);
        Put(this,next,379,373,91,29);
        Put(this,cancel,483,373,91,29);
        back.Text = "< &Back"; cancel.Text = "Cancel";
        AcceptButton = next; CancelButton = cancel;
        back.Click += (s,e) => ShowPage(step-1);
        next.Click += (s,e) => Forward();
        cancel.Click += (s,e) => Close();
        FormClosing += (s,e) => {
            if (busy) { e.Cancel=true; return; }
            if (step>0 && step<4 && MessageBox.Show(this,"Exit setup without installing Wordpad++?",Text,
                    MessageBoxButtons.YesNo,MessageBoxIcon.Question) != DialogResult.Yes) e.Cancel=true;
        };
        Paint += (s,e) => e.Graphics.DrawLine(Pens.LightGray,0,S(358),Width,S(358));
        directory.Text = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Programs","Wordpad++");
        installed = MsiQueryProductState(Identity.Product)==5;
        if (installed) directory.Text=Registered() ?? directory.Text;
        else {
            earlier=Earlier();
            directory.Text=earlier ?? directory.Text;
        }
        start.Checked=docs.Checked=notes.Checked=pdf.Checked=run.Checked=repair.Checked=true;
        ShowPage(0);
    }
    static string Registered() {
        return Registry.GetValue(@"HKEY_CURRENT_USER\Software\Arcana42\WordpadPlusPlus","Core",null) as string;
    }
    // Another version that is installed, by the upgrade code all versions
    // share, with its program in the folder it was registered with.
    static string Earlier() {
        var code=new StringBuilder(39);
        for (uint i=0; MsiEnumRelatedProducts(Identity.Upgrade,0,i,code)==0; ++i) {
            string path=Registered();
            if (MsiQueryProductState(code.ToString())==5 && !String.IsNullOrEmpty(path) && File.Exists(Path.Combine(path,"Wordpad++.exe")))
                return path.TrimEnd('\\','/');
        }
        return null;
    }
    int S(int v) { return (int)Math.Round(scale*v); }
    T Put<T>(Control host,T control,int x,int y,int w,int h) where T:Control {
        host.Controls.Add(control);
        control.SetBounds(S(x),S(y),S(w),S(h));
        return control;
    }
    Label Say(string text,int x,int y,int w,int h,float size=9.5f,bool bold=false) {
        var l=Put(page,new Label(),x,y,w,h);
        l.Text=text; l.UseMnemonic=false;
        l.Font=new Font("Segoe UI",size,bold?FontStyle.Bold:FontStyle.Regular);
        l.ForeColor=bold?ink:muted;
        return l;
    }
    void Picture(Bitmap icon,int x,int y,int side) {
        var pic=Put(page,new PictureBox(),x,y,side,side);
        pic.Image=new Bitmap(icon,S(side),S(side)); pic.SizeMode=PictureBoxSizeMode.Zoom;
    }
    void Banner(string title,string subtitle) {
        Say(title,24,14,486,29,13,true);
        Say(subtitle,25,45,486,26);
        Picture(indigo,519,10,53);
        Put(page,new Panel(),0,78,592,1).BackColor=Color.Gainsboro;
    }
    void Artwork() {
        Panel art=Put(page,new Panel(),0,0,183,358);
        art.Paint += (s,e) => {
            Graphics g=e.Graphics;
            g.SmoothingMode=SmoothingMode.AntiAlias;
            using(var brush=new LinearGradientBrush(art.ClientRectangle,Color.FromArgb(16,78,151),Color.FromArgb(18,138,197),68f))
                g.FillRectangle(brush,art.ClientRectangle);
            using(var pen=new Pen(Color.FromArgb(45,Color.White),S(1))) {
                for(int i=0;i<9;++i) g.DrawEllipse(pen,S(-173+i*6),S(213+i*7),S(421),S(263));
            }
            g.InterpolationMode=InterpolationMode.HighQualityBicubic;
            g.DrawImage(indigo,S(27),S(81),S(128),S(128));
            using(Font f=new Font("Segoe UI",14,FontStyle.Bold))
                TextRenderer.DrawText(g,"Wordpad++",f,new Rectangle(0,S(213),S(183),S(33)),Color.White,TextFormatFlags.HorizontalCenter);
            TextRenderer.DrawText(g,"0.9   /   x64",Font,new Rectangle(0,S(249),S(183),S(28)),Color.White,TextFormatFlags.HorizontalCenter);
        };
    }
    void Choice(CheckBox c,string text,int y,Bitmap image) {
        Put(page,c,32,y,418,26);
        c.Text=text;
        if(image!=null) Picture(image,509,y-1,27);
    }
    void ShowPage(int p) {
        step=p;
        page.SuspendLayout();
        // Keep selections when navigating back from the component page.
        foreach(Control c in new Control[]{start,desktop,docs,notes,pdf,sync,run,defaults,repair,remove,directory})
            page.Controls.Remove(c);
        while(page.Controls.Count>0) {
            Control c=page.Controls[0];
            var pic=c as PictureBox;
            page.Controls.Remove(c);
            if(pic!=null && pic.Image!=null) pic.Image.Dispose();
            c.Dispose();
        }
        page.BackColor=Color.White;
        back.Visible=p>=1 && p<=3;
        cancel.Visible=p<5;
        next.Enabled=cancel.Enabled=p!=4;
        next.Text=p==1?"I &Agree":p==3?"&Install":p==5?"&Finish":"&Next >";
        if (p==0) {
            Artwork();
            if (installed) {
                Say("Change Wordpad++ 0.9",210,37,360,61,16,true);
                Say("Wordpad++ is already installed for this account. Close the editor before continuing.",212,106,349,72);
                Put(page,repair,214,195,347,27).Text="Repair the current installation";
                Put(page,remove,214,230,347,27).Text="Uninstall Wordpad++";
                next.Text="&Continue";
            } else {
                Say("Welcome to the Wordpad++\r\nSetup Wizard",210,35,367,86,16,true);
                Say("Install Wordpad++ 0.9 to edit documents, PDF files, Markdown files and OneNote notebooks.",212,135,341,64,10);
                Say("You can choose where to install the editor, create shortcuts and select the file types to open with Wordpad++.",212,206,343,85,10);
                Say("Click Next to continue.",212,305,345,28);
            }
        } else if (p==1) {
            Banner("License Agreement","Review the license terms before installing Wordpad++.");
            var box=Put(page,new TextBox(),23,98,546,199);
            box.Multiline=true; box.ReadOnly=true; box.ScrollBars=ScrollBars.Vertical;
            box.BackColor=Color.White; box.Font=new Font("Consolas",9f);
            box.SetBounds(S(23),S(98),S(546),S(199));
            using(var r=new StreamReader(Resource("License"))) box.Text=r.ReadToEnd().Replace("\r\n","\n").Replace("\n","\r\n");
            Say("Click I Agree to accept the license and continue.",24,312,539,32);
        } else if (p==2) {
            Banner("Choose Install Location","Choose a folder for Wordpad++.");
            Say(earlier==null?"Setup will install Wordpad++ in the folder below. To use a different folder, click Browse.":
                "Setup will update the Wordpad++ in the folder below. To use a different folder, click Browse.",26,106,534,56);
            Say("Destination folder",26,174,428,25,9.5f,true);
            Put(page,directory,27,203,425,26);
            var browse=Put(page,new Button(),459,200,105,30);
            browse.Text="B&rowse...";
            browse.Click += (s,e) => {
                using(var d=new FolderBrowserDialog()) {
                    d.Description="Select a parent folder for Wordpad++.";
                    if(d.ShowDialog(this)==DialogResult.OK)
                        directory.Text=String.Equals(Path.GetFileName(d.SelectedPath),"Wordpad++",StringComparison.OrdinalIgnoreCase)?
                            d.SelectedPath:Path.Combine(d.SelectedPath,"Wordpad++");
                }
            };
            Say("Space required on disk  •  approximately 8 MB",27,269,530,28);
        } else if (p==3) {
            Banner("Choose Components","Choose shortcuts, file associations and syncing for Wordpad++.");
            var core=Put(page,new CheckBox(),32,85,450,26);
            core.Text="Wordpad++ 0.9  (required)"; core.Checked=true; core.Enabled=false;
            Choice(start,"Create a Start menu shortcut",110,null);
            Choice(desktop,"Create a desktop shortcut",135,null);
            Put(page,new Panel(),28,167,536,1).BackColor=Color.Gainsboro;
            Choice(docs,"Documents and text     .docx, .rtf, .odt, .txt",171,blue);
            Choice(notes,"OneNote and notes     .one, .onepkg, .onetoc2, .md",199,purple);
            Choice(pdf,"PDF files     .pdf",227,orange);
            Say("These open in Wordpad++, also if you have other programs for them. Text files keep the program they have and list it under Open with.",32,254,528,34);
            Put(page,new Panel(),28,290,536,1).BackColor=Color.Gainsboro;
            Choice(sync,"Syncthing, for File > Sync     "+(syncs==true?"already on this computer":syncs==null?"can't tell if it is here already":"downloads about 19 MB"),294,null);
            if(syncs!=false) sync.Enabled=sync.Checked=false;
            Say("A separate free program that keeps a folder the same on your devices. It is installed by its own setup and starts when you sign in.",50,319,510,36);
        } else if (p==4) {
            Banner(removed?"Uninstalling Wordpad++":installed?"Repairing Wordpad++":"Installing Wordpad++","Please wait while Windows Installer finishes.");
            var bar=Put(page,new ProgressBar(),27,162,538,21);
            bar.Style=ProgressBarStyle.Marquee;
            working=Say(directory.Text,27,199,539,70);
            next.Text="Please wait";
        } else {
            Artwork();
            if (problem!=null) {
                Say("Setup could not finish",210,38,365,73,15,true);
                var error=Put(page,new TextBox(),212,119,352,184);
                error.ReadOnly=true; error.Multiline=true; error.ScrollBars=ScrollBars.Vertical;
                error.SetBounds(S(212),S(119),S(352),S(184)); error.Text=problem;
            } else if (restart) {
                Say("Restart required",210,43,360,82,16,true);
                Say("Windows needs to restart to finish setup. Click Finish, save your work and restart Windows when ready.",212,145,343,142,10);
            } else if (removed) {
                Say("Wordpad++ was removed",210,43,360,82,16,true);
                Say("Your documents and notebooks have been kept. Click Finish to close Setup.",212,145,343,97,10);
            } else {
                Say("Wordpad++ is ready",210,43,363,70,16,true);
                if (syncProblem!=null) Say("Syncthing couldn't be set up: "+syncProblem+" You can get it from syncthing.net.",212,113,350,92);
                else Say(synced?"Syncthing is ready too. To use it, choose Sync in the File menu of Wordpad++.":
                    "Setup has finished. Click Finish to close the wizard.",212,127,342,71,10);
                Put(page,run,212,207,348,28).Text="Run Wordpad++";
                if (docs.Checked || notes.Checked || pdf.Checked) {
                    Put(page,defaults,212,240,353,28).Text="Open Windows Default apps settings";
                    List<string> chosen=Chosen(docs.Checked,notes.Checked,pdf.Checked);
                    if (chosen.Count>0) {
                        defaults.Checked=true;
                        Say("Windows is set to open "+String.Join(", ",chosen)+" with another program. Only you can change that, in these settings: choose Wordpad++ there.",230,270,335,76);
                    }
                }
            }
        }
        page.ResumeLayout(false);
        next.Select();
    }
    string Selected() {
        var list=new List<string>{"Core"};
        if(start.Checked) list.Add("Start");
        if(desktop.Checked) list.Add("Desktop");
        if(docs.Checked) list.Add("Documents");
        if(notes.Checked) list.Add("Notes");
        if(pdf.Checked) list.Add("Pdf");
        return String.Join(",",list);
    }
    static string Destination(string input,string earlier) {
        string path=input.Trim().TrimEnd('\\','/');
        if (path.Length<4 || path.Length>224 || path[1]!=':' || path[2]!='\\' ||
            path.IndexOfAny(Path.GetInvalidPathChars())>=0 || path.Contains("\"") ||
            !String.Equals(Path.GetFullPath(path),path,StringComparison.OrdinalIgnoreCase))
            throw new IOException("Choose a full local folder path, such as C:\\Apps\\Wordpad++.");
        // An upgrade goes where the earlier version is.
        if (String.Equals(path,earlier,StringComparison.OrdinalIgnoreCase)) return path;
        if (File.Exists(path) || (Directory.Exists(path) && Directory.EnumerateFileSystemEntries(path).Any()))
            throw new IOException("Choose an empty folder or a new folder for Wordpad++.");
        return path;
    }
    static void Launch(string name) {
        try { Process.Start(new ProcessStartInfo(name) {UseShellExecute=true}); }
        catch (Exception ex) { MessageBox.Show(ex.Message,"Wordpad++ Setup"); }
    }
    async void Forward() {
        if (busy) return;
        if (step==5) {
            if (!removed && !restart && problem==null) {
                if (run.Checked) Launch(Path.Combine(directory.Text,"Wordpad++.exe"));
                if (defaults.Checked) Launch("ms-settings:defaultapps?registeredAppUser=Wordpad%2B%2B");
            }
            Close(); return;
        }
        if (step==2) {
            try { directory.Text=Destination(directory.Text,earlier); }
            catch (Exception ex) { MessageBox.Show(this,ex.Message,Text,MessageBoxButtons.OK,MessageBoxIcon.Warning); return; }
        }
        if (!installed && step<3) { ShowPage(step+1); return; }
        removed=installed && remove.Checked;
        if (removed && MessageBox.Show(this,"Remove Wordpad++ from this account? Your documents will be kept.",
            Text,MessageBoxButtons.YesNo,MessageBoxIcon.Question)!=DialogResult.Yes) return;
        string dir=directory.Text, selected=Selected();
        busy=true;
        ShowPage(4);
        try {
            await Task.Run(() => Apply(dir,selected));
            SHChangeNotify(0x08000000,0,IntPtr.Zero,IntPtr.Zero);
        } catch(Exception ex) { problem=ex.Message; }
        if (problem==null && !installed && sync.Checked) {
            working.Text="Wordpad++ is installed. Downloading and setting up Syncthing. This can take a few minutes.";
            try { await Task.Run(() => Syncthing.Install()); synced=true; }
            catch(Exception ex) { syncProblem=ex.Message; }
        }
        busy=false;
        ShowPage(5);
    }
    static void Extract(string path) {
        using(var source=Resource("Package"))
        using(var file=new FileStream(path,FileMode.CreateNew,FileAccess.ReadWrite,FileShare.None))
        using(var sha=SHA256.Create()) {
            source.CopyTo(file); file.Position=0;
            if (!BitConverter.ToString(sha.ComputeHash(file)).Replace("-","").Equals(Identity.Hash,StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("The installer is damaged. Please download it again.");
        }
    }
    void Apply(string path,string selected) {
        string temp=Path.Combine(Path.GetTempPath(),"WordpadSetup-"+Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(temp);
        string msi=Path.Combine(temp,"Wordpad.msi"), log=Path.Combine(temp,"Setup.log");
        bool ok=false;
        try {
            string action;
            if (removed) action="/x "+Identity.Product;
            else {
                Extract(msi);
                action="/i \""+msi+"\" INSTALLDIR=\""+path.TrimEnd('\\')+"\" "+
                    (installed?"REINSTALL=ALL REINSTALLMODE=vamus":"ADDLOCAL="+selected);
            }
            var info=new ProcessStartInfo(Path.Combine(Environment.SystemDirectory,"msiexec.exe"),
                action+" /qn /norestart /L*v \""+log+"\"") {UseShellExecute=false,WorkingDirectory=temp};
            using(var process=Process.Start(info)) {
                process.WaitForExit();
                int code=process.ExitCode;
                if(code!=0 && code!=3010)
                    throw new IOException(new System.ComponentModel.Win32Exception(code).Message+" ("+code+")\r\n\r\nSetup log\r\n"+log);
                restart=code==3010;
            }
            ok=true;
        } finally {
            try {
                File.Delete(msi);
                if (ok) { File.Delete(log); Directory.Delete(temp,false); }
            } catch(IOException) {} catch(UnauthorizedAccessException) {}
        }
    }
}
