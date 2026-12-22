"""Run in the output folder after CheckWizard.exe. Never installs anything."""
import ctypes as c
from pathlib import Path
import os, subprocess, sys, tempfile
from itertools import product
from hashlib import sha256

api=c.WinDLL("msi")
api.MsiSetInternalUI(2,None)
def call(name,*args):
    rc=getattr(api,"Msi"+name)(*args)
    if rc:
        raise OSError(rc,name)
def handle(name,*args):
    h=c.c_uint()
    call(name,*args,c.byref(h))
    return h
def string(name,*args):
    b=c.create_unicode_buffer(4096)
    n=c.c_uint(len(b))
    call(name,*args,b,c.byref(n))
    return b.value
def records(db,sql):
    v=handle("DatabaseOpenViewW",db,sql.replace("@",chr(96)))
    call("ViewExecute",v,0)
    rec=c.c_uint()
    while True:
        rc=api.MsiViewFetch(v,c.byref(rec))
        if rc==259:
            break
        assert rc==0
        yield rec
        call("CloseHandle",rec)
    call("ViewClose",v)
    call("CloseHandle",v)
def stream(db,query):
    data=bytearray()
    for rec in records(db,query):
        while True:
            buf=c.create_string_buffer(65536)
            n=c.c_uint(len(buf))
            call("RecordReadStream",rec,1,buf,c.byref(n))
            if n.value==0:
                break
            data.extend(buf.raw[:n.value])
    assert len(data)
    return data
def fmt(h,value):
    rec=api.MsiCreateRecord(0)
    call("RecordSetStringW",rec,0,value)
    result=string("FormatRecordW",h,rec)
    call("CloseHandle",rec)
    return result
def verify():
    msi=str(Path("CheckPayload.msi").resolve())
    assert Path(msi).read_bytes()==Path("Wordpad.msi").read_bytes()
    exe=Path(sys.argv[1]).resolve()
    root=Path(__file__).resolve().parents[1]
    db=handle("OpenDatabaseW",msi,0)
    assert [string("RecordGetStringW",r,1) for r in records(db,
        "SELECT @Value@ FROM @Property@ WHERE @Property@='Manufacturer'")] == ["Wordpad++"]
    summary=handle("GetSummaryInformationW",db,None,0)
    author=c.create_unicode_buffer(128)
    length=c.c_uint(len(author))
    kind=c.c_uint()
    call("SummaryInfoGetPropertyW",summary,4,c.byref(kind),None,None,author,c.byref(length))
    assert author.value=="Wordpad++"
    call("CloseHandle",summary)
    cabinet=stream(db,"SELECT @Data@ FROM @_Streams@ WHERE @Name@='Wordpad.cab'")
    assert stream(db,"SELECT @Data@ FROM @Icon@")== (root/"icons/Writer-Blue-Quill.ico").read_bytes()
    with tempfile.TemporaryDirectory(dir=".") as d:
        cab=Path(d)/"Test.cab"
        cab.write_bytes(cabinet)
        subprocess.run([str(Path(os.environ["WINDIR"])/"System32/expand.exe"),str(cab),"-F:*",d],check=True)
        assert (Path(d)/"ProgramFile").read_bytes()==exe.read_bytes()
        assert (Path(d)/"LicenseFile").read_bytes()==(root/"LICENSE").read_bytes()
    data=[tuple(string("RecordGetStringW",rec,i) for i in range(1,6))
          for rec in records(db,"SELECT @Root@, @Key@, @Name@, @Value@, @Component_@ FROM @Registry@")]
    cleanup=[tuple(string("RecordGetStringW",rec,i) for i in range(1,5))
             for rec in records(db,"SELECT @Root@, @Key@, @Name@, @Component_@ FROM @RemoveRegistry@")]
    assert cleanup==[("1",r"Software\Classes\.md\OpenWithProgids","Arcana42.WordpadPlusPlus.Note","Core")]
    call("CloseHandle",db)
    optional=["Start","Desktop","Documents","Notes"]
    folder=str(Path("Example Test Folder").resolve())+"\\"
    for combo in product([False,True],repeat=4):
        selected=["Core"]+[name for name,on in zip(optional,combo) if on]
        h=handle("OpenPackageExW",msi,1)
        call("SetPropertyW",h,"ADDLOCAL",",".join(selected))
        call("SetPropertyW",h,"INSTALLDIR",folder)
        for action in ["LaunchConditions","CostInitialize","FileCost","CostFinalize"]:
            call("DoActionW",h,action)
        assert string("GetPropertyW",h,"ALLUSERS")==""
        assert string("GetPropertyW",h,"INSTALLDIR")==folder
        for f in ["Core"]+optional:
            old=c.c_int()
            state=c.c_int()
            call("GetFeatureStateW",h,f,c.byref(old),c.byref(state))
            assert (state.value==3)==(f in selected),(f,state.value)
        expected=set()
        if "Documents" in selected: expected.update([".docx",".odt",".rtf",".md"])
        if "Notes" in selected: expected.update([".one",".onepkg",".onetoc2"])
        entries=[name for _,key,name,_,feature in data if key.endswith(r"\FileAssociations") and feature in selected]
        assert sorted(entries)==sorted(expected)
        if all(combo):
            reg={}
            for hive,key,name,value,feature in data:
                assert hive=="1" and "userchoice" not in key.lower()
                reg[(key,name)]=(fmt(h,value),feature)
            app='"'+folder+'Wordpad++.exe"'
            caps=reg[(r"Software\RegisteredApplications","Wordpad++")][0]
            assert "OneNote" in reg[(caps,"ApplicationDescription")][0]
            for f,idx,exts in [("Documents",0,[".docx",".odt",".rtf",".md"]),("Notes",3,[".one",".onepkg",".onetoc2"])]:
                for ext in exts:
                    prog,group=reg[(caps+r"\FileAssociations",ext)]
                    assert group==f
                    key="Software\\Classes\\"+prog
                    assert reg[(key+r"\DefaultIcon","")]==(app+","+str(idx),f),reg[(key+r"\DefaultIcon","")]
                    assert reg[(key+r"\shell\open\command","")]==(app+' "%1"',f)
                    assert reg[("Software\\Classes\\"+ext+r"\OpenWithProgids",prog)]==("",f)
            # Every file type offers Wordpad++ in Open with (UTF-8 text).
            text="Software\\Classes\\Arcana42.WordpadPlusPlus.Text"
            assert reg[(text+r"\shell\open\command","")]==(app+' "%1"',"Documents")
            assert reg[("Software\\Classes\\*\\OpenWithProgids","Arcana42.WordpadPlusPlus.Text")]==("","Documents")
            assert reg[(r"Software\Classes\Applications\Wordpad++.exe\shell\open\command","")]==(app+' "%1"',"Documents")
        call("CloseHandle",h)
    print("Verified cabinet, license, 16 component combinations, per-user scope, 7 Open With registrations plus Open with for all files and icon settings.")
    print("Setup SHA256",sha256(Path("Wordpad-plus-plus-0.7-installer.exe").read_bytes()).hexdigest())
if __name__=="__main__":
    verify()
