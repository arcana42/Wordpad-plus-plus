"""Build the per-user Windows x64 installer with Windows Installer and .NET Framework."""
from pathlib import Path
from ctypes import WinDLL, c_uint, byref
import argparse, hashlib, os, subprocess, uuid

here = Path(__file__).resolve().parent
root = here.parent
parser = argparse.ArgumentParser()
parser.add_argument("--exe", type=Path, default=root / "Wordpad++.exe")
parser.add_argument("--out", type=Path, default=here / "out")
args = parser.parse_args()
out = args.out.resolve()
out.mkdir(exist_ok=True, parents=True)
exe = args.exe.resolve(strict=True)
os.chdir(out)
V = "0.9.0"
S = V.rsplit(".",1)[0]
def guid(key):
    return "{" + str(uuid.uuid5(uuid.NAMESPACE_URL, "https://github.com/arcana42/Wordpad-plus-plus/Setup/" + key)).upper() + "}"
# Each build replaces any other, also one of the same version.
product = guid("Product-x64-" + V + "-" + hashlib.sha256(exe.read_bytes()).hexdigest())
upgrade = guid("Upgrade-x64")
site = "https://github.com/arcana42/Wordpad-plus-plus"
icon = root/"icons"/"Writer-Indigo-Quill.ico"
lic = root/"LICENSE"
api = WinDLL("msi")
def call(name, *args):
    result = getattr(api, "Msi" + name)(*args)
    if result:
        raise OSError(result, name + " failed: " + str(args[:3]))
def table(name, columns, types, keys, rows):
    lines = [columns.split(), types.split(), [name]+keys.split()]
    for row in rows:
        assert len(row) == len(lines[0]) == len(lines[1]), (name,row)
        lines.append([str(x) for x in row])
    Path(name + ".idt").write_bytes(("\r\n".join("\t".join(row) for row in lines)+"\r\n").encode("ascii"))
    call("DatabaseImportW", db, str(out), name + ".idt")

def stream(table, name, path):
    view = c_uint()
    rec = api.MsiCreateRecord(2)
    call("RecordSetStringW",rec,1,name)
    call("RecordSetStreamW",rec,2,str(path))
    call("DatabaseOpenViewW",db,"INSERT INTO "+chr(96)+table+chr(96)+" ("+chr(96)+"Name"+chr(96)+","+chr(96)+"Data"+chr(96)+") VALUES (?, ?)", byref(view))
    call("ViewExecute",view,rec)
    call("ViewClose",view)
    call("CloseHandle",view)
    call("CloseHandle",rec)

def build():
    system = Path(os.environ["WINDIR"])
    version = subprocess.check_output(["powershell.exe","-NoProfile","-NonInteractive","-Command",
        "(Get-Item -LiteralPath $env:WPP_PAYLOAD).VersionInfo.FileVersion"], env=dict(os.environ,WPP_PAYLOAD=str(exe)),text=True).strip()
    if version not in [S,V,V+".0"]:
        raise ValueError("Expected Wordpad++ "+S+", found " + version)
    msi = "Wordpad.msi"
    ddf = ['.OPTION EXPLICIT','.Set CabinetNameTemplate=Wordpad.cab','.Set DiskDirectoryTemplate=.',
           '.Set MaxDiskSize=0','.Set Cabinet=on','.Set Compress=on','.Set CompressionType=MSZIP',
           '"'+str(exe)+'" ProgramFile','"'+str(lic)+'" LicenseFile']
    Path("files.ddf").write_text("\n".join(ddf)+"\n",encoding="mbcs")
    subprocess.run([str(system/"System32/makecab.exe"),"/F","files.ddf"],check=True)
    call("OpenDatabaseW",msi,3,byref(db))
    summary = c_uint()
    call("GetSummaryInformationW",db,None,20,byref(summary))
    for prop,value in {1:1252,2:"Installation Database",3:"Wordpad++ "+S,4:"Wordpad++",
                       5:"Installer",7:"x64;1033",9:"{"+str(uuid.uuid4()).upper()+"}",14:500,15:10,18:"Wordpad++ Setup",19:2}.items():
        kind = 30 if isinstance(value,str) else (2 if prop==1 else 3)
        call("SummaryInfoSetPropertyW",summary,prop,kind,0 if kind==30 else value,None,value if kind==30 else None)
    call("SummaryInfoPersist",summary)
    call("CloseHandle",summary)
    table("Property","Property Value","s72 l0","Property",[
        ("ProductCode",product),("UpgradeCode",upgrade),("ProductLanguage",1033),("ProductVersion",V),
        ("Manufacturer","Wordpad++"),("ProductName","Wordpad++"),("ARPPRODUCTICON","Quill.ico"),
        ("ARPCOMMENTS","Edit documents, Markdown files and OneNote notebooks."),
        ("ARPCONTACT","joe@wordpad-plus-plus.com"),("ARPURLINFOABOUT",site),("ARPHELPLINK",site+"#readme"),
        ("ARPURLUPDATEINFO",site+"/releases"),
        ("ARPNOMODIFY",1),("ARPNOREPAIR",1),("INSTALLLEVEL",1),
        ("SecureCustomProperties","INSTALLDIR;WPPOLDER;WPPNEWER")])
    table("Directory","Directory Directory_Parent DefaultDir","s72 S72 l255","Directory",[
        ("TARGETDIR","","SourceDir"),("LocalAppDataFolder","TARGETDIR","."),
        ("UserPrograms","LocalAppDataFolder","Programs"),("INSTALLDIR","UserPrograms","WORDPADP|Wordpad++"),
        ("ProgramMenuFolder","TARGETDIR","."),("DesktopFolder","TARGETDIR",".")])
    features = {"Core":"Wordpad++","Start":"Start menu shortcut","Desktop":"Desktop shortcut",
                "Documents":"Documents","Notes":"OneNote notebooks and Markdown notes","Pdf":"PDF files"}
    table("Feature","Feature Feature_Parent Title Description Display Level Directory_ Attributes",
          "s38 S38 L64 L255 I2 i2 S72 i2","Feature",
          [(k,"",v,"",i+1,1 if k=="Core" else 2,"",0) for i,(k,v) in enumerate(features.items())])
    table("File","File Component_ FileName FileSize Version Language Attributes Sequence",
          "s72 s72 l255 i4 S72 S20 I2 i2","File",[
        ("ProgramFile","Core","WPP.EXE|Wordpad++.exe",exe.stat().st_size,V+".0","",512,1),
        ("LicenseFile","Core","LICENSE.txt",lic.stat().st_size,"","",512,2)])
    table("Media","DiskId LastSequence DiskPrompt Cabinet VolumeLabel Source","i2 i4 L64 S255 S32 S72","DiskId",
          [(1,2,"","#Wordpad.cab","","")])
    stream("_Streams","Wordpad.cab","Wordpad.cab")
    table("Icon","Name Data","s72 v0","Name",[])
    stream("Icon","Quill.ico",icon)
    reg = []
    app = r"Software\Arcana42\WordpadPlusPlus"
    cap = app + r"\Capabilities"
    classes = "Software\\Classes\\"
    def add(component, key, name, value):
        reg.append(("R"+str(len(reg)),1,key,name,value,component))
    for f in features:
        add(f,app,f,"[INSTALLDIR]" if f=="Core" else "#1")
    add("Core",r"Software\RegisteredApplications","Wordpad++",cap)
    add("Core",cap,"ApplicationName","Wordpad++")
    add("Core",cap,"ApplicationDescription","Edit documents, Markdown files and OneNote notebooks.")
    add("Core",cap,"ApplicationIcon",'"[#ProgramFile]",0')
    # These open in Wordpad++, also when Word, OneNote or LibreOffice has them
    # for everyone. A choice made in Windows itself wins, which only the user
    # can change: Setup tells about those at the end.
    # The icons in the program: 0 indigo, its own; 1 blue; 2 orange; 3 purple.
    for feature, extensions, idx, kind, label in [
        ("Documents",[".docx",".rtf",".odt"],1,"Document","Wordpad++ Document"),
        ("Notes",[".one",".onepkg",".onetoc2"],3,"Note","Wordpad++ OneNote notebook"),
        ("Notes",[".md"],3,"Markdown","Wordpad++ Markdown note"),
        ("Pdf",[".pdf"],2,"PDF","PDF document")]:
        prog = "Arcana42.WordpadPlusPlus." + kind
        add(feature, classes+prog, "", label)
        add(feature, classes+prog+r"\DefaultIcon","",'"[#ProgramFile]",'+str(idx))
        add(feature, classes+prog+r"\shell\open\command","",'"[#ProgramFile]" "%1"')
        for ext in extensions:
            add(feature,cap+r"\FileAssociations",ext,prog)
            # An unset private property formats to an empty REG_SZ.
            add(feature,classes+ext+r"\OpenWithProgids",prog,"[WordpadEmpty]")
            add(feature,classes+ext,"",prog)
    # Open with: every file type lists Wordpad++, which opens UTF-8 text
    # files (.log, .ini, .csv, ...) as plain text.
    text = "Arcana42.WordpadPlusPlus.Text"
    add("Documents", classes+text, "", "Wordpad++ Text")
    # They keep the look of a text file, also when the user chooses Wordpad++
    # for them: this is the icon that Windows has for those.
    add("Documents", classes+text+r"\DefaultIcon", "", r"#%%SystemRoot%\system32\imageres.dll,-102")
    add("Documents", classes+text+r"\shell\open\command", "", '"[#ProgramFile]" "%1"')
    add("Documents", classes+r"*\OpenWithProgids", text, "[WordpadEmpty]")
    # Named here so that Windows Default apps lists them for Wordpad++ too.
    for ext in (".txt",".log",".csv",".tsv",".ini",".json",".xml",".yaml",".yml",".toml"):
        add("Documents", cap+r"\FileAssociations", ext, text)
        add("Documents", classes+ext+r"\OpenWithProgids", text, "[WordpadEmpty]")
    application = classes+r"Applications\Wordpad++.exe"
    add("Documents", application, "FriendlyAppName", "Wordpad++")
    add("Documents", application+r"\shell\open\command", "", '"[#ProgramFile]" "%1"')
    table("Registry","Registry Root Key Name Value Component_","s72 i2 l255 L255 L0 s72","Registry",reg)
    # Earlier installers registered Markdown with the ProgIDs of OneNote files
    # and documents. Remove those entries when installing or repairing.
    table("RemoveRegistry","RemoveRegistry Root Key Name Component_","s72 i2 l255 L255 s72","RemoveRegistry",[
        ("LegacyMarkdown",1,classes+r".md\OpenWithProgids","Arcana42.WordpadPlusPlus.Note","Core"),
        ("LegacyMarkdown2",1,classes+r".md\OpenWithProgids","Arcana42.WordpadPlusPlus.Document","Core")])
    table("Component","Component ComponentId Directory_ Attributes Condition KeyPath",
          "s72 S38 s72 i2 S255 S72","Component",
          [(f,guid("Component-x64-"+f),"INSTALLDIR",260,"","R"+str(i)) for i,f in enumerate(features)])
    table("FeatureComponents","Feature_ Component_","s38 s72","Feature_ Component_",[(f,f) for f in features])
    table("Shortcut","Shortcut Directory_ Name Component_ Target Arguments Description Hotkey Icon_ IconIndex ShowCmd WkDir",
          "s72 s72 l128 s72 s72 S255 L255 I2 S72 I2 I2 S72","Shortcut",
          [(f+"Link",d,"WPPLUS|Wordpad++",f,"[#ProgramFile]","","Edit documents, Markdown files and OneNote notebooks.","","","","1","INSTALLDIR")
           for f,d in [("Start","ProgramMenuFolder"),("Desktop","DesktopFolder")]])
    table("Upgrade","UpgradeCode VersionMin VersionMax Language Attributes Remove ActionProperty",
          "s38 S20 S20 S255 i4 S255 s72","UpgradeCode VersionMin VersionMax Language Attributes",
          [(upgrade,"",V,"",1|512,"","WPPOLDER"),(upgrade,V,"","",2,"","WPPNEWER")])
    table("LaunchCondition","Condition Description","s255 l255","Condition",[
        ("VersionNT64","Wordpad++ requires 64-bit Windows."),("NOT WPPNEWER","A newer version is already installed.")])
    actions = [("FindRelatedProducts",25),("LaunchConditions",100),("ValidateProductID",700),
        ("CostInitialize",800),("FileCost",900),("CostFinalize",1000),("MigrateFeatureStates",1200),
        ("InstallValidate",1400),("InstallInitialize",1500),("RemoveExistingProducts",1550),
        ("ProcessComponents",1600),("UnpublishFeatures",1800),("RemoveRegistryValues",2600),
        ("RemoveShortcuts",3200),("RemoveFiles",3500),("RemoveFolders",3600),("CreateFolders",3700),
        ("InstallFiles",4000),("CreateShortcuts",4500),("WriteRegistryValues",5000),
        ("RegisterUser",6000),("RegisterProduct",6100),("PublishFeatures",6300),("PublishProduct",6400),
        ("InstallFinalize",6600)]
    table("InstallExecuteSequence","Action Condition Sequence","s72 S255 I2","Action",[(a,"",n) for a,n in actions])
    table("AdminExecuteSequence","Action Condition Sequence","s72 S255 I2","Action",
          [(a,"",n) for a,n in actions if a in ("CostInitialize","FileCost","CostFinalize","InstallValidate","InstallInitialize","InstallFiles","InstallFinalize")]+[("InstallAdminPackage","",3900)])
    call("DatabaseCommit",db)
    call("CloseHandle",db)
    digest = hashlib.sha256(Path(msi).read_bytes()).hexdigest()
    Path("Identity.cs").write_text('static class Identity { public const string Product="'+product+'", Upgrade="'+upgrade+'", Hash="'+digest+'"; }')
    csc = system/"Microsoft.NET/Framework64/v4.0.30319/csc.exe"
    subprocess.run([str(csc),"/nologo","/target:winexe","/platform:x64","/optimize+","/codepage:65001",
        "/out:Wordpad-plus-plus-"+S+"-installer.exe","/win32icon:"+str(icon),"/win32manifest:"+str(here/"Setup.manifest"),
        "/resource:Wordpad.msi,Package","/resource:"+str(lic)+",License","/resource:"+str(icon.with_suffix(".png"))+",Indigo",
        "/resource:"+str(root/"icons"/"Writer-Blue-Quill.png")+",Blue",
        "/resource:"+str(root/"icons"/"Writer-Purple-Quill.png")+",Purple","/resource:"+str(root/"icons"/"Writer-Orange-Quill.png")+",Orange",
        str(here/"Setup.cs"),str(here/"Syncthing.cs"),"Identity.cs"],check=True)
    print(product,digest)
db = c_uint()
if __name__ == "__main__":
    build()
