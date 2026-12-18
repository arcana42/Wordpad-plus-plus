//! Inspect Rich Edit object descriptors without activating the embedded server.
use super::*;
use std::{io::Cursor, path::Path};
use windows_sys::{
    core::GUID,
    Win32::System::Com::{CoTaskMemFree, ProgIDFromCLSID},
};

#[repr(C)]
struct ReObject {
    cb: u32,
    cp: i32,
    class: GUID,
    object: Raw,
    storage: Raw,
    site: Raw,
    size: SIZE,
    aspect: u32,
    flags: u32,
    user: u32,
}
pub struct EmbeddedObject {
    pub label: String,
    position: Option<i32>,
    details: String,
}
impl EmbeddedObject {
    pub unsafe fn show(&self, app: &App) {
        if let Some(at) = self.position {
            let e = app.edit.get();
            e.msg(EM_SETSEL, at as _, (at + 1) as _);
            e.msg(EM_SCROLLCARET, 0, 0);
            SetFocus(e.0);
        } else {
            app.message(&self.details, MB_ICONINFORMATION);
        }
    }
}
unsafe fn class_name(class: &GUID) -> String {
    let mut name = null_mut();
    if ProgIDFromCLSID(class, &mut name) >= 0 && !name.is_null() {
        let mut len = 0;
        while *name.add(len) != 0 {
            len += 1
        }
        let result = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        CoTaskMemFree(name.cast());
        result
    } else {
        "Embedded object".into()
    }
}
// Use the host document's display names, without loading any object servers.
fn package_names(
    zip: &mut zip::ZipArchive<Cursor<&Vec<u8>>>,
    word: bool,
) -> std::collections::HashMap<String, String> {
    use std::io::Read;
    let mut names = std::collections::HashMap::new();
    let mut read = |path: &str| {
        let mut xml = String::new();
        zip.by_name(path)
            .ok()?
            .take(16 * 1024 * 1024)
            .read_to_string(&mut xml)
            .ok()?;
        Some(xml)
    };
    let Some(xml) = read(if word {
        "word/document.xml"
    } else {
        "content.xml"
    }) else {
        return names;
    };
    if !xml.contains(if word { "OLEObject" } else { "object-ole" }) {
        return names;
    }
    let parse = || roxmltree::ParsingOptions {
        nodes_limit: 500_000,
        ..Default::default()
    };
    let Ok(doc) = roxmltree::Document::parse_with_options(&xml, parse()) else {
        return names;
    };
    let rels = if word {
        read("word/_rels/document.xml.rels")
    } else {
        None
    };
    let links = rels
        .as_deref()
        .and_then(|v| roxmltree::Document::parse_with_options(v, parse()).ok());
    let targets = links
        .iter()
        .flat_map(|d| d.descendants())
        .filter_map(|n| Some((n.attribute("Id")?, n.attribute("Target")?)))
        .collect::<std::collections::HashMap<_, _>>();
    for node in doc
        .descendants()
        .filter(|n| n.has_tag_name(if word { "OLEObject" } else { "object-ole" }))
    {
        let Some(host) = node.parent() else { continue };
        let Some(target) = node
            .attributes()
            .find(|a| a.name() == if word { "id" } else { "href" })
            .map(|a| a.value())
        else {
            continue;
        };
        let (path, title) = if word {
            let Some(path) = targets.get(target) else {
                continue;
            };
            let title = host
                .descendants()
                .find(|n| n.has_tag_name("imagedata"))
                .and_then(|n| {
                    n.attributes()
                        .find(|a| a.name() == "title")
                        .map(|a| a.value())
                });
            (
                match path.strip_prefix('/') {
                    Some(absolute) => absolute.into(),
                    None => format!("word/{path}"),
                },
                title,
            )
        } else {
            (
                target.trim_start_matches("./").replace("%20", " "),
                host.attribute((odt::DRAW, "name")),
            )
        };
        let title = title
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(&path))
            .to_string();
        names.insert(path, title);
    }
    names
}

pub unsafe fn embedded_objects(app: &App) -> Vec<EmbeddedObject> {
    let mut out = Vec::new();
    for (at, class, storage) in storages(app.edit.get())
        .unwrap_or_default()
        .into_iter()
        .take(1000)
    {
        out.push(EmbeddedObject {
            label: label(&storage, &class),
            position: Some(at),
            details: String::new(),
        });
    }
    if let Some(src) = app.source.borrow().as_ref() {
        if let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(&src.bytes)) {
            let names = package_names(&mut zip, src.ext == "docx");
            for i in 0..zip.len() {
                let Ok(part) = zip.by_index_raw(i) else {
                    continue;
                };
                let name = part.name();
                if part.is_dir()
                    || !(names.contains_key(name)
                        || name.starts_with("word/embeddings/")
                        || name.starts_with("Object ") && !name.contains('/'))
                {
                    continue;
                }
                let label = names
                    .get(name)
                    .map(String::as_str)
                    .unwrap_or_else(|| name.rsplit('/').next().unwrap_or(name));
                out.push(EmbeddedObject {
                    label: label.chars().take(40).collect(),
                    position: None,
                    details: format!(
                        "Embedded in the original document\n\n{label}\n{name}\n{} bytes",
                        part.size()
                    ),
                });
                if out.len() >= 1000 {
                    break;
                }
            }
        }
    }
    out
}
pub unsafe fn browse_object(app: &App) -> Result<()> {
    let mut buf = [0u16; 32768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as _,
        hwndOwner: app.hwnd,
        lpstrTitle: w!("Embed file as OLE object"),
        lpstrFilter: w!("All files\0*.*\0\0"),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as _,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..zeroed()
    };
    if GetOpenFileNameW(&mut dialog) == 0 {
        return Ok(());
    }
    let len = buf.iter().position(|v| *v == 0).unwrap_or(buf.len());
    let path = PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]));
    insert(app.edit.get(), &path)
}

unsafe fn insert(e: Editor, path: &Path) -> Result<()> {
    // Package files as data instead of invoking an application for their extension.
    let raw = files::read(path)?;
    if raw.len() > 16 * 1024 * 1024 {
        return Err("Choose a file smaller than 16 MiB.".into());
    }
    let mut name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c as u8
            } else {
                b'_'
            }
        })
        .collect::<Vec<_>>();
    name.push(0);
    let mut native = vec![2, 0];
    native.extend(&name);
    native.extend(&name);
    native.extend(0x30000u32.to_le_bytes());
    native.extend((name.len() as u32).to_le_bytes());
    native.extend(&name);
    native.extend((raw.len() as u32).to_le_bytes());
    native.extend(raw);
    let mut data = Vec::new();
    for n in [0x501u32, 2, 8] {
        data.extend(n.to_le_bytes())
    }
    data.extend(b"Package\0");
    data.extend([0u8; 8]);
    data.extend((native.len() as u32).to_le_bytes());
    data.extend(native);
    data.extend(0x501u32.to_le_bytes());
    data.extend([0u8; 4]);
    let mut rtf =
        br"{\rtf1\ansi{\object\objemb\objw1440\objh720{\*\objclass Package}{\*\objdata ".to_vec();
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for b in data {
        rtf.extend([HEX[(b >> 4) as usize], HEX[(b & 15) as usize]])
    }
    rtf.extend(br"}{\result Embedded file}}}");
    let ole = interface(e)?;
    let count: unsafe extern "system" fn(Raw) -> i32 = std::mem::transmute(ole.slot(4));
    // Insert after a selection without deleting existing text or objects.
    let mut selection = edit::Range::default();
    e.msg(WM_USER + 52, 0, mut_ptr(&mut selection));
    if selection.start != selection.end {
        e.msg(EM_SETSEL, selection.end as _, selection.end as _);
    }
    let before = count(ole.0);
    if !e.stream_rtf(&rtf, true) || count(ole.0) <= before {
        return Err("Windows could not embed this file.".into());
    }
    e.msg(EM_SCROLLCARET, 0, 0);
    Ok(())
}

#[test]
fn package_roundtrip() {
    unsafe {
        crate::scroll::with_editor(|app| {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("Example.txt");
            std::fs::write(&path, b"test-1234").unwrap();
            let e = app.edit.get();
            insert(e, &path).unwrap();
            let objects = embedded_objects(app);
            assert_eq!(objects.len(), 1);
            assert_eq!(objects[0].label, "Example.txt");
            objects[0].show(app);
            let Content::Document(doc) = app.capture("docx").unwrap() else {
                panic!()
            };
            let file = layout::head(&doc[0]).unwrap().runs[0]
                .0
                .attachment
                .as_ref()
                .unwrap();
            assert!(file.data.windows(9).any(|bytes| bytes == b"test-1234"));
            let Content::Rich(bytes) = e.export(false).unwrap() else {
                panic!()
            };
            let saved = String::from_utf8_lossy(&bytes)
                .to_ascii_lowercase()
                .replace(['\r', '\n'], "");
            assert!(
                saved.contains("746573742d31323334"),
                "{}",
                saved.chars().take(800).collect::<String>()
            );
            for (ext, part) in [
                ("docx", "word/embeddings/oleObject1.bin"),
                ("odt", "Object 1"),
            ] {
                use std::io::Read;
                let path = dir.path().join(format!("attachment.{ext}"));
                files::save(&path, Content::Document(doc.clone())).unwrap();
                let (Content::Document(opened), Some(bytes)) = files::open(&path).unwrap() else {
                    panic!()
                };
                assert!(format!("{opened:?}").contains("Example.txt"));
                let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
                let mut ole_data = Vec::new();
                archive
                    .by_name(part)
                    .unwrap()
                    .read_to_end(&mut ole_data)
                    .unwrap();
                assert_eq!(ole_data, file.data);
                assert!(ole_data.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]));
                drop(archive);
                app.source.replace(Some(Arc::new(preserve::Source {
                    ext: ext.into(),
                    bytes,
                    baseline: None,
                })));
                let reopened_objects = embedded_objects(app);
                assert_eq!(reopened_objects.len(), 2);
                assert_eq!(reopened_objects[1].label, "Example.txt");
                app.source.take();
            }
            let reopened = Editor::create(app.hwnd, Content::Rich(bytes)).unwrap();
            assert!(has_objects(reopened));
            DestroyWindow(reopened.0);
            insert(e, &path).unwrap();
            assert_eq!(embedded_objects(app).len(), 2);
            let Content::Document(two) = app.capture("odt").unwrap() else {
                panic!()
            };
            assert_eq!(
                layout::head(&two[0])
                    .unwrap()
                    .runs
                    .iter()
                    .filter(|r| r.0.attachment.is_some())
                    .count(),
                2
            );
        })
    }
}

// IRichEditOleCallback, in the order defined by richole.h. The only state
// needed by this host is the static vtable, shared for the process lifetime.
#[repr(C)]
struct Callbacks {
    query: unsafe extern "system" fn(Raw, *const GUID, *mut Raw) -> i32,
    add: extern "system" fn(Raw) -> u32,
    release: extern "system" fn(Raw) -> u32,
    storage: unsafe extern "system" fn(Raw, *mut Raw) -> i32,
    context: extern "system" fn(Raw, Raw, Raw, Raw) -> i32,
    show: extern "system" fn(Raw, i32) -> i32,
    insert: extern "system" fn(Raw, Raw, Raw, i32) -> i32,
    delete: extern "system" fn(Raw, Raw) -> i32,
    accept: extern "system" fn(Raw, Raw, Raw, u32, i32, Raw) -> i32,
    help: extern "system" fn(Raw, i32) -> i32,
    clip: extern "system" fn(Raw, Raw, u32, Raw) -> i32,
    drag: extern "system" fn(Raw, i32, u32, Raw) -> i32,
    menu: extern "system" fn(Raw, u16, Raw, Raw, Raw) -> i32,
}
pub unsafe fn enable_storage(e: Editor) {
    unsafe extern "system" fn query(this: Raw, iid: *const GUID, out: *mut Raw) -> i32 {
        if out.is_null() || iid.is_null() {
            return E_POINTER;
        }
        *out = null_mut();
        let g = &*iid;
        if (g.data1 == 0 || g.data1 == 0x00020d03)
            && g.data2 == 0
            && g.data3 == 0
            && g.data4 == [0xc0, 0, 0, 0, 0, 0, 0, 0x46]
        {
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
    extern "system" fn keep(_: Raw) -> u32 {
        1
    }
    unsafe extern "system" fn storage(_: Raw, out: *mut Raw) -> i32 {
        use windows_sys::Win32::System::Com::{
            StructuredStorage::StgCreateDocfile, STGM_CREATE, STGM_DELETEONRELEASE, STGM_READWRITE,
            STGM_SHARE_EXCLUSIVE,
        };
        StgCreateDocfile(
            null(),
            STGM_CREATE | STGM_DELETEONRELEASE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE,
            0,
            out,
        )
    }
    extern "system" fn context(_: Raw, _: Raw, _: Raw, _: Raw) -> i32 {
        E_NOTIMPL
    }
    extern "system" fn show(_: Raw, _: i32) -> i32 {
        S_OK
    }
    extern "system" fn allow(_: Raw, _: Raw, _: Raw, _: i32) -> i32 {
        S_OK
    }
    extern "system" fn delete(_: Raw, _: Raw) -> i32 {
        S_OK
    }
    extern "system" fn accept(_: Raw, _: Raw, _: Raw, _: u32, _: i32, _: Raw) -> i32 {
        S_OK
    }
    extern "system" fn clip(_: Raw, _: Raw, _: u32, _: Raw) -> i32 {
        E_NOTIMPL
    }
    extern "system" fn drag(_: Raw, _: i32, _: u32, _: Raw) -> i32 {
        E_NOTIMPL
    }
    extern "system" fn menu(_: Raw, _: u16, _: Raw, _: Raw, _: Raw) -> i32 {
        E_NOTIMPL
    }
    static TABLE: Callbacks = Callbacks {
        query,
        add: keep,
        release: keep,
        storage,
        context,
        show,
        insert: allow,
        delete,
        accept,
        help: show,
        clip,
        drag,
        menu,
    };
    static CALLBACK: &Callbacks = &TABLE;
    e.msg(WM_USER + 70, 0, ptr(&CALLBACK));
}
/// Where each embedded object or picture is in the text.
pub unsafe fn object_positions(e: Editor) -> Vec<i32> {
    let Ok(ole) = interface(e) else { return vec![] };
    let count: unsafe extern "system" fn(Raw) -> i32 = std::mem::transmute(ole.slot(4));
    let get: unsafe extern "system" fn(Raw, i32, *mut ReObject, u32) -> i32 =
        std::mem::transmute(ole.slot(6));
    let mut out = vec![];
    for i in 0..count(ole.0) {
        let mut obj: ReObject = zeroed();
        obj.cb = size_of::<ReObject>() as _;
        // REO_GETOBJ_NO_INTERFACES: only the descriptor.
        if get(ole.0, i, &mut obj, 0) >= 0 {
            out.push(obj.cp);
        }
    }
    out
}
// GetObject returns an AddRef'd IStorage when REO_GETOBJ_PSTG is set.
// No IOleObject interface or activation is needed to inspect or copy data.
unsafe fn storages(e: Editor) -> Result<Vec<(i32, GUID, ComPtr)>> {
    let ole = interface(e)?;
    let count: unsafe extern "system" fn(Raw) -> i32 = std::mem::transmute(ole.slot(4));
    let get: unsafe extern "system" fn(Raw, i32, *mut ReObject, u32) -> i32 =
        std::mem::transmute(ole.slot(6));
    let mut objects = Vec::new();
    for i in 0..count(ole.0) {
        let mut obj: ReObject = zeroed();
        obj.cb = size_of::<ReObject>() as _;
        if get(ole.0, i, &mut obj, 2) < 0 {
            return Err("Could not read embedded object information.".into());
        }
        let storage = ComPtr(obj.storage);
        // REO_STATIC is a regular picture handled by the image renderer.
        // Wine does not mark its pictures so, but they have no storage.
        let picture = obj.flags & 0x40000000 != 0 || (crate::raster::wine() && storage.0.is_null());
        if !picture {
            objects.push((obj.cp, obj.class, storage));
        }
    }
    Ok(objects)
}
unsafe fn label(storage: &ComPtr, class: &GUID) -> String {
    if !storage.0.is_null() {
        let open: unsafe extern "system" fn(Raw, *const u16, Raw, u32, u32, *mut Raw) -> i32 =
            std::mem::transmute(storage.slot(4));
        let mut stream = ComPtr::default();
        if open(
            storage.0,
            w!("\u{1}Ole10Native"),
            null_mut(),
            16,
            0,
            &mut stream.0,
        ) >= 0
            && !stream.0.is_null()
        {
            let read: unsafe extern "system" fn(Raw, *mut u8, u32, *mut u32) -> i32 =
                std::mem::transmute(stream.slot(3));
            let mut data = [0u8; 512];
            let mut size = 0;
            if read(stream.0, data.as_mut_ptr(), data.len() as _, &mut size) >= 0
                && size > 6
                && data[4..6] == [2, 0]
            {
                let name = data[6..size as usize]
                    .split(|v| *v == 0)
                    .next()
                    .unwrap_or_default();
                if !name.is_empty() && name.iter().all(|b| *b >= 32) {
                    return String::from_utf8_lossy(name).into_owned();
                }
            }
        }
    }
    class_name(class)
}

unsafe fn compound_file(source: &ComPtr, class: &GUID) -> Result<Vec<u8>> {
    use windows_sys::Win32::System::Com::{
        StructuredStorage::{StgCreateDocfile, WriteClassStg},
        STGM_CREATE, STGM_READWRITE, STGM_SHARE_EXCLUSIVE,
    };
    let error = "Could not copy an embedded object. Save as RTF to keep it.";
    if source.0.is_null() {
        return Err(error.into());
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = dir.path().join("object.bin");
    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut dest = ComPtr::default();
    if StgCreateDocfile(
        wide_path.as_ptr(),
        STGM_CREATE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE,
        0,
        &mut dest.0,
    ) < 0
    {
        return Err(error.into());
    }
    // IStorage::CopyTo and IStorage::Commit.
    let copy: unsafe extern "system" fn(Raw, u32, Raw, Raw, Raw) -> i32 =
        std::mem::transmute(source.slot(7));
    let commit: unsafe extern "system" fn(Raw, u32) -> i32 = std::mem::transmute(dest.slot(9));
    if copy(source.0, 0, null_mut(), null_mut(), dest.0) < 0
        || WriteClassStg(dest.0, class) < 0
        || commit(dest.0, 0) < 0
    {
        return Err(error.into());
    }
    drop(dest);
    files::read(&path)
}

pub unsafe fn capture_objects(e: Editor, doc: &mut odt::Text) -> Result<()> {
    if !has_objects(e) {
        return Ok(());
    }
    let objects = storages(e)?;
    if objects.is_empty() {
        return Ok(());
    }
    let raw = e.raw_text()?;
    let mut positions = raw
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (*c == 0xfffc).then_some(i as i32));
    let mut objects = objects.into_iter().peekable();
    layout::each(doc, |p, _| {
        if !p.runs.iter().any(|(_, s)| s.contains('\u{fffc}')) {
            return Ok(());
        }
        let mut runs = Vec::new();
        for (font, text) in p.runs.drain(..) {
            let mut parts = text.split('\u{fffc}');
            if let Some(first) = parts.next().filter(|s| !s.is_empty()) {
                runs.push((font.clone(), first.to_owned()));
            }
            for part in parts {
                let at = positions.next();
                if objects.peek().is_some_and(|o| Some(o.0) == at) {
                    let (_, class, storage) = objects.next().unwrap();
                    let title = label(&storage, &class);
                    let mut style = font.clone();
                    style.attachment = Some(Arc::new(odt::Attachment {
                        class: class_name(&class),
                        data: compound_file(&storage, &class)?,
                    }));
                    runs.push((style, format!("[{title}]")));
                } else {
                    runs.push((font.clone(), "\u{fffc}".into()));
                }
                if !part.is_empty() {
                    runs.push((font.clone(), part.to_owned()));
                }
            }
        }
        p.runs = runs;
        Ok(())
    })?;
    if objects.peek().is_some() {
        return Err("Could not place an embedded object. Save as RTF to keep it.".into());
    }
    Ok(())
}
