using System;
using System.IO;
using System.Text;
using System.ComponentModel;
using System.Runtime.InteropServices;

public static class WordpadFileVersion {
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern IntPtr BeginUpdateResource(string file, bool deleteExisting);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern bool UpdateResource(IntPtr handle, IntPtr type, IntPtr name, ushort language, byte[] bytes, uint length);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)]
    static extern bool EndUpdateResource(IntPtr handle, bool discard);

    static void Align(BinaryWriter w) {
        while (w.BaseStream.Position % 4 != 0) w.Write((byte)0);
    }
    static byte[] Block(string name, bool text, byte[] value, params byte[][] children) {
        using (var buf = new MemoryStream())
        using (var w = new BinaryWriter(buf)) {
            w.Write((ushort)0);
            w.Write((ushort)(text ? value.Length/2 : value.Length));
            w.Write((ushort)(text ? 1 : 0));
            w.Write(Encoding.Unicode.GetBytes(name + "\0"));
            Align(w);
            w.Write(value);
            foreach (var child in children) { Align(w); w.Write(child); }
            buf.Position = 0;
            w.Write((ushort)buf.Length);
            return buf.ToArray();
        }
    }
    static byte[] Field(string key, string s) {
        return Block(key, true, Encoding.Unicode.GetBytes(s + "\0"));
    }
    public static void Stamp(string path, Version v) {
        uint hi = (uint)((v.Major<<16) | v.Minor);
        uint lo = (uint)(Math.Max(0,v.Build)<<16);
        string version = v.ToString(2);
        var empty = new byte[0];
        var info = new byte[52];
        Buffer.BlockCopy(new uint[]{0xFEEF04BD,0x10000,hi,lo,hi,lo,0x3F,0,0x40004,1,0,0,0},0,info,0,info.Length);
        var resource = Block("VS_VERSION_INFO",false,info,
            Block("StringFileInfo",true,empty,
                Block("040904B0",true,empty,
                    Field("Comments","Free software under the GNU General Public License, version 2"),
                    Field("CompanyName","Wordpad++"),
                    Field("FileDescription","Wordpad++ - Document and OneNote notebook editor"),
                    Field("FileVersion",version),
                    Field("OriginalFilename",Path.GetFileName(path)),
                    Field("ProductName","Wordpad++"),
                    Field("ProductVersion",version))),
            Block("VarFileInfo",true,empty,Block("Translation",false,new byte[]{9,4,176,4})));
        var handle = BeginUpdateResource(path,false);
        if (handle == IntPtr.Zero) throw new Win32Exception();
        if (!UpdateResource(handle,(IntPtr)16,(IntPtr)1,0x409,resource,(uint)resource.Length)) {
            var error = new Win32Exception();
            EndUpdateResource(handle,true);
            throw error;
        }
        try {
            // Group 1 is also loaded by the main window. Keep shortcut indices stable.
            string root = Path.GetDirectoryName(path);
            string[] files = {
                Path.Combine(root, "src", "wordpad.ico"),
                Path.Combine(root, "icons", "Writer-Blue-Quill.ico"),
                Path.Combine(root, "icons", "Writer-Orange-Quill.ico"),
                Path.Combine(root, "icons", "Writer-Purple-Quill.ico")
            };
            int imageId = 0, groupId = 0;
            foreach (string file in files)
            using(var icon=new BinaryReader(File.OpenRead(file)))
            using(var group=new MemoryStream())
            using(var writer=new BinaryWriter(group)){
                groupId++;
                writer.Write(icon.ReadBytes(4));
                ushort count=icon.ReadUInt16();
                writer.Write(count);
                for(int n=1;n<=count;n++){
                    icon.BaseStream.Position=6+16*(n-1);
                    writer.Write(icon.ReadBytes(8));
                    int size=icon.ReadInt32();
                    writer.Write(size);
                    writer.Write(checked((ushort)++imageId));
                    int offset=icon.ReadInt32();
                    icon.BaseStream.Position=offset;
                    var data=icon.ReadBytes(size);
                    if(data.Length!=size) throw new InvalidDataException(file);
                    if(!UpdateResource(handle,(IntPtr)3,(IntPtr)imageId,0x409,data,(uint)size)) throw new Win32Exception();
                }
                if(!UpdateResource(handle,(IntPtr)14,(IntPtr)groupId,0x409,group.ToArray(),(uint)group.Length)) throw new Win32Exception();
            }
        } catch { EndUpdateResource(handle,true); throw; }
        if (!EndUpdateResource(handle,false)) throw new Win32Exception();
    }
}
