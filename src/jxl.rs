//! JPEG XL pictures. Wordpad++ shows pictures and saves most formats as PNG
//! or JPEG, so a JPEG XL picture is decoded to a PNG copy for that. The
//! original is kept alongside for ODT files and Obsidian notes, which store
//! it as it is.
use jxl_oxide::{AllocTracker, EnumColourEncoding, JxlImage, RenderingIntent};

/// A JPEG XL file: a bare codestream or the ISO BMFF container.
pub fn is_jxl(data: &[u8]) -> bool {
    data.starts_with(&[0xFF, 0x0A]) || data.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

/// The largest picture decoded, in pixels, and the memory the decoder may use.
const MAX_PIXELS: u64 = 64 << 20;
const MAX_MEMORY: usize = 1 << 30;

/// Decode the first frame of a JPEG XL picture, in sRGB, to PNG.
pub fn to_png(data: &[u8]) -> Result<Vec<u8>, String> {
    let fail = |e: &dyn std::fmt::Display| format!("Could not read the JPEG XL picture.\n\n{e}");
    let mut image = JxlImage::builder()
        .alloc_tracker(AllocTracker::with_limit(MAX_MEMORY))
        .read(data)
        .map_err(|e| fail(&e))?;
    let (w, h) = (image.width(), image.height());
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err("The JPEG XL picture is too large to insert.".into());
    }
    if image.num_loaded_frames() == 0 {
        return Err("The JPEG XL picture is incomplete.".into());
    }
    image.request_color_encoding(EnumColourEncoding::srgb(RenderingIntent::Relative));
    let render = image.render_frame(0).map_err(|e| fail(&e))?;
    let mut stream = render.stream();
    let (sw, sh, channels) = (stream.width(), stream.height(), stream.channels() as usize);
    if !(1..=4).contains(&channels) {
        return Err(fail(&"Unsupported channel layout."));
    }
    let mut samples = vec![0u8; sw as usize * sh as usize * channels];
    stream.write_to_buffer(&mut samples);
    // tiny-skia keeps premultiplied RGBA.
    let mut rgba = Vec::with_capacity(sw as usize * sh as usize * 4);
    for px in samples.chunks_exact(channels) {
        let (r, g, b, a) = match *px {
            [v] => (v, v, v, 255),
            [v, a] => (v, v, v, a),
            [r, g, b] => (r, g, b, 255),
            [r, g, b, a] => (r, g, b, a),
            _ => unreachable!(),
        };
        let pre = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        rgba.extend_from_slice(&[pre(r), pre(g), pre(b), a]);
    }
    let size = tiny_skia::IntSize::from_wh(sw, sh).ok_or("The JPEG XL picture is empty.")?;
    tiny_skia::Pixmap::from_vec(rgba, size)
        .ok_or("The JPEG XL picture could not be converted.")?
        .encode_png()
        .map_err(|e| fail(&e))
}

#[cfg(test)]
pub(crate) mod tests {
    /// An 8 by 6 picture: red at the top left, blue at the bottom right,
    /// half-transparent green between (cjxl -d 0, container form).
    pub const SAMPLE: &[u8] = include_bytes!("../tests/data/sample.jxl");

    #[test]
    fn decodes_to_png_with_colors_and_alpha() {
        assert!(super::is_jxl(SAMPLE));
        assert!(!super::is_jxl(b"\x89PNG\r\n\x1a\n"));
        let png = super::to_png(SAMPLE).unwrap();
        let pixmap = tiny_skia::Pixmap::decode_png(&png).unwrap();
        assert_eq!((pixmap.width(), pixmap.height()), (8, 6));
        let at = |x, y| pixmap.pixel(x, y).unwrap().demultiply();
        let c = at(0, 0);
        assert_eq!((c.red(), c.green(), c.blue(), c.alpha()), (255, 0, 0, 255));
        let c = at(7, 5);
        assert_eq!((c.red(), c.green(), c.blue(), c.alpha()), (0, 0, 255, 255));
        let c = at(4, 2);
        assert_eq!((c.green(), c.alpha()), (255, 128));
    }

    /// A document holding the sample picture, inserted the usual way.
    fn document() -> crate::odt::Text {
        let pic = crate::pages::picture(SAMPLE.to_vec(), false).unwrap();
        assert!(pic.data.starts_with(b"\x89PNG"), "shown as PNG");
        assert_eq!(pic.original.as_deref(), Some(SAMPLE));
        let mut p = crate::odt::Paragraph::default();
        p.runs.push((crate::odt::Font::default(), "Picture: ".into()));
        p.extra.images.push(pic);
        vec![crate::odt::Block::Para(p)]
    }
    fn pictures(doc: &crate::odt::Text) -> Vec<crate::layout::Picture> {
        doc.iter()
            .filter_map(|b| match b {
                crate::odt::Block::Para(p) => Some(p.extra.images.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    #[test]
    fn odt_keeps_the_jpeg_xl_and_docx_gets_png() {
        let doc = document();
        let odt = crate::odt::encode(&doc).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&odt[..])).unwrap();
        let mut stored = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_name("Pictures/image1.jxl").unwrap(), &mut stored).unwrap();
        assert_eq!(stored, SAMPLE);
        let mut manifest = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("META-INF/manifest.xml").unwrap(), &mut manifest).unwrap();
        assert!(manifest.contains(r#"Pictures/image1.jxl" manifest:media-type="image/jxl""#), "{manifest}");
        // Read back: shown as PNG, still the JPEG XL original underneath.
        let back = pictures(&crate::odt::decode(&odt).unwrap());
        assert_eq!(back.len(), 1);
        assert!(back[0].data.starts_with(b"\x89PNG"));
        assert_eq!(back[0].original.as_deref(), Some(SAMPLE));
        // Saved again it stays JPEG XL; Word gets the PNG copy.
        assert!(crate::odt::encode(&pictures_doc(back)).unwrap().windows(4).any(|w| w == b".jxl"));
        let docx = crate::docx::encode(&doc).unwrap();
        let zip = zip::ZipArchive::new(std::io::Cursor::new(&docx[..])).unwrap();
        let names: Vec<&str> = zip.file_names().collect();
        assert!(names.iter().any(|n| n.ends_with(".png")) && !names.iter().any(|n| n.ends_with(".jxl")), "{names:?}");
    }
    fn pictures_doc(pics: Vec<crate::layout::Picture>) -> crate::odt::Text {
        let mut p = crate::odt::Paragraph::default();
        p.extra.images = pics;
        vec![crate::odt::Block::Para(p)]
    }

    #[test]
    fn obsidian_notes_save_and_read_jpeg_xl_attachments() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".obsidian")).unwrap();
        std::fs::write(dir.path().join("Note.md"), "Text\n").unwrap();
        let (_, notes) = crate::obsidian::open_vault(dir.path()).unwrap();
        let md = crate::obsidian::write_note(&document(), &notes[0][0], dir.path()).unwrap();
        let link = md.split("![[").nth(1).and_then(|r| r.split("]]").next()).unwrap().to_string();
        assert!(link.ends_with(".jxl"), "{md}");
        let saved = walk(dir.path()).into_iter().find(|p| p.extension().is_some_and(|e| e == "jxl")).unwrap();
        assert_eq!(std::fs::read(&saved).unwrap(), SAMPLE);
        std::fs::write(dir.path().join("Note.md"), &md).unwrap();
        let (sections, _) = crate::obsidian::open_vault(dir.path()).unwrap();
        let back = pictures(&sections[0].pages[0].blocks);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].original.as_deref(), Some(SAMPLE));
    }
    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(walk(&e.path()));
            } else {
                out.push(e.path());
            }
        }
        out
    }

    #[test]
    fn rejects_damaged_and_huge_pictures() {
        assert!(super::to_png(&SAMPLE[..SAMPLE.len() / 2]).is_err());
        assert!(super::to_png(b"\xff\x0a").is_err());
    }
}
