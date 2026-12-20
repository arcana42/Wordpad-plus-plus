using System;
using System.IO;
using System.Drawing;
using System.Reflection;
using System.Windows.Forms;
class CheckWizard {
    [STAThread] static void Main() {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        var asm=Assembly.LoadFrom("Wordpad-plus-plus-0.6-installer.exe");
        var t=asm.GetType("Setup");
        var flags=BindingFlags.Instance|BindingFlags.NonPublic;
        var form=(Form)Activator.CreateInstance(t);
        var show=t.GetMethod("ShowPage",flags);
        var selected=t.GetMethod("Selected",flags);
        var forward=t.GetMethod("Forward",flags);
        var extract=t.GetMethod("Extract",BindingFlags.NonPublic|BindingFlags.Static);
        if ((bool)t.GetField("installed",flags).GetValue(form))
            throw new Exception("Use a test profile without Wordpad++ installed.");
        form.StartPosition=FormStartPosition.Manual;
        form.ShowInTaskbar=false;
        form.Location=new Point(-32000,-32000);
        form.Show();
        Application.DoEvents();
        for (int step=0;step<=5;step++) {
            if(step>0 && step<4) forward.Invoke(form,null);
            if(step>=4) show.Invoke(form,new object[]{step});
            if ((int)t.GetField("step",flags).GetValue(form)!=step) throw new Exception("Unexpected page");
            if(step==3) {
                var docs=(CheckBox)t.GetField("docs",flags).GetValue(form);
                var notes=(CheckBox)t.GetField("notes",flags).GetValue(form);
                if(!docs.Text.Contains(".md") || notes.Text.Contains(".md") || !notes.Text.Contains("OneNote"))
                    throw new Exception("File type descriptions");
                if((string)selected.Invoke(form,null)!="Core,Start,Documents,Notes") throw new Exception("Default choices");
                foreach(string name in new[]{"start","desktop","docs","notes"}) {
                    CheckBox c=(CheckBox)t.GetField(name,flags).GetValue(form);
                    c.Checked=!c.Checked;
                }
                show.Invoke(form,new object[]{2});
                show.Invoke(form,new object[]{3});
                if((string)selected.Invoke(form,null)!="Core,Desktop") throw new Exception("Back");
                foreach(string name in new[]{"start","desktop","docs","notes"}) {
                    CheckBox c=(CheckBox)t.GetField(name,flags).GetValue(form);
                    c.Checked=!c.Checked;
                }
            }
            Application.DoEvents();
            using(var b=new Bitmap(form.Width,form.Height)) {
                form.DrawToBitmap(b,new Rectangle(Point.Empty,b.Size));
                b.Save("Page"+step+".png",System.Drawing.Imaging.ImageFormat.Png);
            }
        }
        extract.Invoke(null,new object[]{"CheckPayload.msi"});
        form.Dispose();
        Console.WriteLine("Wizard navigation, component choices, Back, finish screen and embedded MSI check passed.");
    }
}
