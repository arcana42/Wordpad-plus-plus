//! A self-contained PDF 1.7 writer. Pages look like the preview. Text is text:
//! its letters are drawn from shapes that come with the file, so it looks the
//! same everywhere, and can be searched, selected and copied.
pub mod object;
mod filter;
mod past;
mod spare;
pub mod face;
pub mod font;
mod color;
pub mod fax;
pub mod jpeg;
mod mq;
pub mod jbig2;
pub mod jp2;
mod image;
pub mod draw;
pub mod edit;
pub mod recovery;
pub mod view;
use crate::{
    crypt,
    files::Result,
    layout::Picture,
    odt::{Font, Text},
    outline::{self, Face, Outline, Outlines, Seg},
    pages::{paginate, Canvas, Kind, Op, Sheet},
};
use flate2::{write::ZlibEncoder, Compression};
use std::{collections::HashMap, fmt::Write as _, io::Write, sync::Arc};

struct Pdf {
    bytes: Vec<u8>,
    offsets: Vec<usize>,
    crypt: Option<crypt::Pdf>,
}
impl Pdf {
    /// A number for an object that is written later.
    fn reserve(&mut self) -> usize {
        self.offsets.push(0);
        self.offsets.len() - 1
    }
    fn object(&mut self, id: usize, body: &[u8]) {
        self.offsets[id] = self.bytes.len();
        writeln!(self.bytes, "{id} 0 obj").unwrap();
        self.bytes.extend_from_slice(body);
        self.bytes.extend_from_slice(b"\nendobj\n");
    }
    fn stream(&mut self, id: usize, fields: &str, data: &[u8]) -> Result<()> {
        let data = deflate(data)?;
        self.raw(id, &format!("{fields} /Filter /FlateDecode"), data)
    }
    /// A stream that is compressed already.
    fn raw(&mut self, id: usize, fields: &str, mut data: Vec<u8>) -> Result<()> {
        if let Some(crypt) = &self.crypt {
            data = crypt.stream(&data)?;
        }
        let mut stream = format!("<< {fields} /Length {} >>\nstream\n", data.len()).into_bytes();
        stream.append(&mut data);
        stream.extend_from_slice(b"\nendstream");
        self.object(id, &stream);
        if self.bytes.len() > 64 * 1024 * 1024 {
            return Err("PDF exceeds the 64 MiB file limit.".into());
        }
        Ok(())
    }
    fn finish(mut self) -> Vec<u8> {
        let mut secure = String::new();
        if let Some(crypt) = self.crypt.take() {
            let id = self.reserve();
            self.object(id, crypt.dictionary.as_bytes());
            secure = format!(" /Encrypt {id} 0 R /ID {}", crypt.id);
        }
        let xref = self.bytes.len();
        let size = self.offsets.len();
        writeln!(self.bytes, "xref\n0 {size}\n0000000000 65535 f ").unwrap();
        for offset in &self.offsets[1..] {
            writeln!(self.bytes, "{offset:010} 00000 n ").unwrap();
        }
        writeln!(
            self.bytes,
            "trailer\n<< /Size {size} /Root 1 0 R{secure} >>\nstartxref\n{xref}\n%%EOF"
        )
        .unwrap();
        self.bytes
    }
}
pub(crate) fn deflate(data: &[u8]) -> Result<Vec<u8>> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(data).map_err(|e| e.to_string())?;
    z.finish().map_err(|e| e.to_string())
}

/// Fonts made of the shapes that a file needs, up to 256 in each.
#[derive(Default)]
pub(crate) struct Glyphs {
    at: HashMap<Face, HashMap<String, (usize, u8)>>,
    fonts: Vec<(Face, Vec<(String, Arc<Outline>)>)>,
}
impl Glyphs {
    /// Which font a part of a text is in, and its code there.
    pub fn code(&mut self, face: &Face, text: &str, shape: &Arc<Outline>) -> (usize, u8) {
        if let Some(at) = self.at.get(face).and_then(|m| m.get(text)) {
            return *at;
        }
        let font = self.fonts.iter().position(|f| f.0 == *face && f.1.len() < 256).unwrap_or_else(|| {
            self.fonts.push((face.clone(), vec![]));
            self.fonts.len() - 1
        });
        let list = &mut self.fonts[font].1;
        list.push((text.to_owned(), shape.clone()));
        let at = (font, (list.len() - 1) as u8);
        self.at.entry(face.clone()).or_default().insert(text.to_owned(), at);
        at
    }
    /// What the fonts consist of: `put` writes a stream and returns its
    /// number. Gives the dictionary of each font.
    pub fn write(&self, mut put: impl FnMut(Vec<u8>) -> Result<usize>) -> Result<Vec<String>> {
        let mut out = vec![];
        for ((face, bold, italic), list) in &self.fonts {
            let (mut procs, mut names, mut widths, mut map) = (String::new(), String::new(), String::new(), String::new());
            for (code, (text, shape)) in list.iter().enumerate() {
                let id = put(drawn(shape).into_bytes())?;
                write!(procs, "/g{code} {id} 0 R ").unwrap();
                write!(names, "/g{code} ").unwrap();
                write!(widths, "{} ", (shape.advance * 1000.).round()).unwrap();
                write!(map, "<{code:02X}> <").unwrap();
                text.encode_utf16().for_each(|u| write!(map, "{u:04X}").unwrap());
                map.push_str(">\n");
            }
            let entries: Vec<&str> = map.lines().collect();
            let mut cmap = String::from("/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /W def /CMapType 2 def\n1 begincodespacerange <00> <FF> endcodespacerange\n");
            for part in entries.chunks(100) {
                write!(cmap, "{} beginbfchar\n{}\nendbfchar\n", part.len(), part.join("\n")).unwrap();
            }
            cmap.push_str("endcmap CMapName currentdict /CMap defineresource pop end end");
            let unicode = put(cmap.into_bytes())?;
            // Which font the letters are of, for a program that changes the text.
            let name: String = face.chars().filter(char::is_ascii_alphanumeric).chain(if *bold { "-Bold" } else { "" }.chars()).collect();
            let flags = 4 | (*italic as u32) << 6 | (*bold as u32) << 18;
            out.push(format!(
                "<< /Type /Font /Subtype /Type3 /FontDescriptor << /Type /FontDescriptor /FontName /{name} /Flags {flags} /ItalicAngle {} /FontBBox [0 0 0 0] >> /FontBBox [0 0 0 0] /FontMatrix [0.001 0 0 0.001 0 0] /Resources << >> /FirstChar 0 /LastChar {} /Widths [{widths}] /CharProcs << {procs}>> /Encoding << /Type /Encoding /Differences [0 {names}] >> /ToUnicode {unicode} 0 R >>",
                if *italic { -12 } else { 0 },
                list.len() - 1
            ));
        }
        Ok(out)
    }
}
/// A letter as a PDF draws it, in thousandths of the font size.
fn drawn(shape: &Outline) -> String {
    let n = |v: f32| (v * 1000.).round() as i32;
    let (mut lo, mut hi) = ((0, 0), (0, 0));
    let mut path = String::new();
    let mut point = |out: &mut String, x: f32, y: f32| {
        let (x, y) = (n(x), n(y));
        (lo, hi) = ((lo.0.min(x), lo.1.min(y)), (hi.0.max(x), hi.1.max(y)));
        write!(out, "{x} {y} ").unwrap();
    };
    for s in &shape.segs {
        match *s {
            Seg::Move(x, y) => {
                point(&mut path, x, y);
                path.push_str("m ");
            }
            Seg::Line(x, y) => {
                point(&mut path, x, y);
                path.push_str("l ");
            }
            Seg::Curve(a, b, c, d, e, f) => {
                point(&mut path, a, b);
                point(&mut path, c, d);
                point(&mut path, e, f);
                path.push_str("c ");
            }
            Seg::Close => path.push_str("h "),
        }
    }
    if !path.is_empty() {
        path.push('f');
    }
    format!("{} 0 {} {} {} {} d1 {path}", n(shape.advance), lo.0, lo.1, hi.0, hi.1)
}

fn rgb(c: u32) -> String {
    let part = |s: u32| (c >> s & 255) as f32 / 255.;
    format!("{:.3} {:.3} {:.3}", part(16), part(8), part(0))
}
/// The size and number of colors of a JPEG picture that a PDF can hold as it
/// is: not one that says it has to be turned, or has colors for printing.
fn jpeg(data: &[u8]) -> Option<(u16, u16, u8)> {
    let word = |at: usize| Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
    if word(0)? != 0xffd8 {
        return None;
    }
    let mut at = 2;
    loop {
        let (mark, len) = (word(at)?, word(at + 2)? as usize);
        match mark {
            0xffe1 if data.get(at + 4..at + 10)? == b"Exif\0\0" => {
                let exif = data.get(at + 10..at + 2 + len)?;
                let big = exif.starts_with(b"MM");
                let two = |i: usize| {
                    let b = [*exif.get(i)?, *exif.get(i + 1)?];
                    Some(if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) } as usize)
                };
                let dir = if big { two(6)? } else { two(4)? };
                let turned = (0..two(dir)?).any(|i| two(dir + 2 + i * 12) == Some(0x112) && two(dir + 10 + i * 12) != Some(1));
                if turned {
                    return None;
                }
            }
            0xffc0..=0xffc2 => {
                let colors = *data.get(at + 9)?;
                return (*data.get(at + 4)? == 8 && matches!(colors, 1 | 3)).then_some((word(at + 7)?, word(at + 5)?, colors));
            }
            0xff01..=0xffff => {}
            _ => return None,
        }
        at += 2 + len;
    }
}

struct Writer {
    pdf: Pdf,
    canvas: Canvas,
    outlines: Outlines,
    glyphs: Glyphs,
    /// By where the picture's data is.
    pictures: HashMap<(usize, usize), usize>,
    /// Which page the canvas shows.
    shown: Option<usize>,
}
impl Writer {
    fn picture(&mut self, p: &Picture) -> Result<usize> {
        let key = (p.data.as_ptr() as usize, p.data.len());
        if let Some(id) = self.pictures.get(&key) {
            return Ok(*id);
        }
        let id = self.pdf.reserve();
        if let Some((w, h, colors)) = jpeg(&p.data) {
            let space = if colors == 1 { "Gray" } else { "RGB" };
            self.pdf.raw(id, &format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /Device{space} /BitsPerComponent 8 /Filter /DCTDecode"), p.data.to_vec())?;
        } else {
            // On white, as in the preview.
            let png = crate::pages::raster_image(&p.data, [0.; 4], 0.)?;
            let map = tiny_skia::Pixmap::decode_png(&png).map_err(|e| e.to_string())?;
            let data: Vec<u8> = map.data().chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]].map(|v| v.saturating_add(255 - c[3]))).collect();
            self.image(id, map.width() as i32, map.height() as i32, &data)?;
        }
        self.pictures.insert(key, id);
        Ok(id)
    }
    fn image(&mut self, id: usize, w: i32, h: i32, data: &[u8]) -> Result<()> {
        // Each row is written as what differs from the one above or from the
        // pixel before, as PNG does: that packs better.
        let row = w as usize * 3;
        let mut packed = Vec::with_capacity(data.len() + h as usize);
        let mut above = vec![0; row];
        for line in data.chunks_exact(row) {
            let up = || line.iter().zip(&above).map(|(a, b)| a.wrapping_sub(*b));
            let before = || (0..row).map(|i| if i < 3 { line[i] } else { line[i].wrapping_sub(line[i - 3]) });
            let cost = |d: &mut dyn Iterator<Item = u8>| d.map(|v| (v as i8).unsigned_abs() as usize).sum::<usize>();
            if cost(&mut up()) <= cost(&mut before()) {
                packed.push(2);
                packed.extend(up());
            } else {
                packed.push(1);
                packed.extend(before());
            }
            above.copy_from_slice(line);
        }
        self.pdf.stream(id, &format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /DecodeParms << /Predictor 15 /Colors 3 /Columns {w} >>"), &packed)
    }
    /// Text that has no shapes, such as emoji in color, as the preview shows it.
    fn pictured(&mut self, page: &Sheet, number: usize, op: &Op) -> Result<Option<(usize, [i32; 4])>> {
        if self.shown != Some(number) {
            self.canvas.render(page)?;
            self.shown = Some(number);
        }
        let (x, y) = (op.x.clamp(0, page.size.0), op.y.clamp(0, page.size.1));
        let (w, h) = ((op.x + op.w).min(page.size.0) - x, (op.y + op.h).min(page.size.1) - y);
        if w < 1 || h < 1 {
            return Ok(None);
        }
        let pixels = self.canvas.pixels();
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for row in y..y + h {
            let at = ((row * page.size.0 + x) * 3) as usize;
            data.extend(pixels[at..at + w as usize * 3].chunks_exact(3).flat_map(|c| [c[2], c[1], c[0]]));
        }
        let id = self.pdf.reserve();
        self.image(id, w, h, &data)?;
        Ok(Some((id, [x, y, w, h])))
    }
    fn text(&mut self, out: &mut String, f: &Font, s: &str, op: &Op, height: i32) {
        let face = outline::face(f);
        let size = ((f.size.clamp(-31000, 31000) * 3) / 20).clamp(6, 480) as f32 / 3.;
        let parts: Vec<_> = outline::clusters(s).into_iter().map(|c| (c, self.outlines.get(&face, c))).collect();
        let natural = parts.iter().map(|p| p.1.advance).sum::<f32>() * size;
        let wide = self.canvas.measure(f, s).0 as f32 / 3.;
        // Letters that stand closer together, or farther, than on their own.
        let fit = if natural > 0. { (wide / natural).clamp(0.5, 2.) } else { 1. };
        let (x, base) = (op.x as f32 / 3., (height - op.y - self.canvas.baseline(f, s)) as f32 / 3.);
        if let Some(back) = f.back {
            let h = self.canvas.measure(f, s).1;
            writeln!(out, "{} rg {x:.2} {:.2} {wide:.2} {:.2} re f", rgb(back), (height - op.y - h) as f32 / 3., h as f32 / 3.).unwrap();
        }
        writeln!(out, "{} rg", rgb(f.color.unwrap_or(0x172335))).unwrap();
        write!(out, "BT {fit:.4} 0 0 1 {x:.2} {base:.2} Tm ").unwrap();
        let mut now = None;
        for (text, shape) in &parts {
            let (font, code) = self.glyphs.code(&face, text, shape);
            if now != Some(font) {
                if now.is_some() {
                    out.push_str("> Tj ");
                }
                write!(out, "/F{font} {size:.2} Tf <").unwrap();
                now = Some(font);
            }
            write!(out, "{code:02X}").unwrap();
        }
        out.push_str(if now.is_some() { "> Tj ET\n" } else { "ET\n" });
        for (bit, at) in [(4, -0.12), (8, 0.26)] {
            if f.effects & bit != 0 {
                writeln!(out, "{x:.2} {:.2} {wide:.2} {:.2} re f", base + size * at, (size * 0.055).max(0.4)).unwrap();
            }
        }
    }
    fn page(&mut self, page: &Sheet, number: usize, images: &mut Vec<usize>) -> Result<String> {
        let height = page.size.1;
        let mut out = String::new();
        for op in page {
            let (x, y, w, h) = (op.x as f32 / 3., (height - op.y - op.h) as f32 / 3., op.w as f32 / 3., op.h as f32 / 3.);
            let mut show = |out: &mut String, id: usize, r: [f32; 4]| {
                if !images.contains(&id) {
                    images.push(id);
                }
                writeln!(out, "q {:.2} 0 0 {:.2} {:.2} {:.2} cm /I{id} Do Q", r[2], r[3], r[0], r[1]).unwrap();
            };
            match &op.kind {
                Kind::Text(f, s) => {
                    let face = outline::face(f);
                    let missing = outline::clusters(s).iter().any(|c| !c.trim().is_empty() && self.outlines.get(&face, c).segs.is_empty());
                    if missing {
                        if let Some((id, r)) = self.pictured(page, number, op)? {
                            show(&mut out, id, [r[0], height - r[1] - r[3], r[2], r[3]].map(|v| v as f32 / 3.));
                        }
                    }
                    // Also over a picture, for search and copying.
                    self.text(&mut out, f, s, op, height);
                }
                Kind::Rule => writeln!(out, "0 g {x:.2} {y:.2} {w:.2} {h:.2} re f").unwrap(),
                Kind::Fill(c) => writeln!(out, "{} rg {x:.2} {y:.2} {w:.2} {h:.2} re f", rgb(*c)).unwrap(),
                Kind::Border(c) => {
                    let line = if op.h > 3 { 2. / 3. } else { 1. / 3. };
                    writeln!(out, "{} RG {line:.2} w {:.2} {:.2} {:.2} {:.2} re S", rgb(*c), x + line / 2., y + line / 2., (w - line).max(0.), (h - line).max(0.)).unwrap();
                }
                Kind::Image(p) => {
                    let id = self.picture(p)?;
                    show(&mut out, id, [x, y, w, h]);
                }
                Kind::Shape(s) => {
                    let outline = s.outline.or_else(|| s.connector.then_some(0));
                    let paint = match (s.fill.filter(|_| !s.connector), outline) {
                        (Some(f), Some(l)) => {
                            write!(out, "{} rg {} RG 1 w ", rgb(f), rgb(l)).unwrap();
                            "B"
                        }
                        (Some(f), None) => {
                            write!(out, "{} rg ", rgb(f)).unwrap();
                            "f"
                        }
                        (None, Some(l)) => {
                            write!(out, "{} RG 1 w ", rgb(l)).unwrap();
                            "S"
                        }
                        _ => continue,
                    };
                    let (r, t) = (x + w, y + h);
                    // How far a curve's handles are from its corner.
                    let round = |rx: f32, ry: f32| {
                        let (a, b) = (rx * 0.4477, ry * 0.4477);
                        format!(
                            "{:.2} {y:.2} m {:.2} {y:.2} l {:.2} {y:.2} {r:.2} {:.2} {r:.2} {:.2} c {r:.2} {:.2} l {r:.2} {:.2} {:.2} {t:.2} {:.2} {t:.2} c {:.2} {t:.2} l {:.2} {t:.2} {x:.2} {:.2} {x:.2} {:.2} c {x:.2} {:.2} l {x:.2} {:.2} {:.2} {y:.2} {:.2} {y:.2} c h",
                            x + rx, r - rx, r - a, y + b, y + ry, t - ry, t - b, r - a, r - rx, x + rx, x + a, t - b, t - ry, y + ry, y + b, x + a, x + rx
                        )
                    };
                    let path = if s.connector {
                        format!("{x:.2} {t:.2} m {r:.2} {y:.2} l")
                    } else if s.ellipse {
                        round(w / 2., h / 2.)
                    } else if s.rounded {
                        round((8f32 / 3.).min(w / 2.), (8f32 / 3.).min(h / 2.))
                    } else {
                        format!("{x:.2} {y:.2} {w:.2} {h:.2} re")
                    };
                    writeln!(out, "{path} {paint}").unwrap();
                }
            }
        }
        Ok(out)
    }
}
/// A PDF of the document, encrypted with AES-256 when there is a password.
pub fn encode(doc: &Text, password: Option<&crypt::Password>) -> Result<Vec<u8>> {
    let mut canvas = Canvas::new()?;
    let pages = paginate(&mut canvas, doc)?;
    let mut w = Writer {
        pdf: Pdf {
            bytes: b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec(),
            offsets: vec![0; 4],
            crypt: password.map(crypt::Pdf::new).transpose()?,
        },
        canvas,
        outlines: Outlines::new()?,
        glyphs: Glyphs::default(),
        pictures: HashMap::new(),
        shown: None,
    };
    // AES-256 is part of PDF 2.0, or of 1.7 with Adobe's extension level 8.
    let level = if password.is_some() { " /Extensions << /ADBE << /BaseVersion /1.7 /ExtensionLevel 8 >> >>" } else { "" };
    w.pdf.object(1, format!("<< /Type /Catalog /Pages 2 0 R{level} >>").as_bytes());
    let mut kids = String::new();
    for (i, page) in pages.iter().enumerate() {
        let mut images = vec![];
        let content = w.page(page, i, &mut images)?;
        let (id, body) = (w.pdf.reserve(), w.pdf.reserve());
        write!(kids, "{id} 0 R ").unwrap();
        let images: String = images.iter().map(|i| format!("/I{i} {i} 0 R ")).collect();
        // Object 3 is the fonts, which all pages share.
        w.pdf.object(id, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /Font 3 0 R /XObject << {images}>> >> /Contents {body} 0 R >>", page.size.0 as f32 / 3., page.size.1 as f32 / 3.).as_bytes());
        w.pdf.stream(body, "", content.as_bytes())?;
    }
    w.pdf.object(2, format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()).as_bytes());
    let mut pdf = w.pdf;
    let fonts = w.glyphs.write(|data| {
        let id = pdf.reserve();
        pdf.stream(id, "", &data)?;
        Ok(id)
    })?;
    let mut list = String::new();
    for (i, font) in fonts.iter().enumerate() {
        let id = pdf.reserve();
        pdf.object(id, font.as_bytes());
        write!(list, "/F{i} {id} 0 R ").unwrap();
    }
    pdf.object(3, format!("<< {list}>>").as_bytes());
    Ok(pdf.finish())
}

/// Whether a file is a PDF, whatever its name says. A text can have the words
/// that one starts with, so another name takes more than those.
pub fn is_pdf(path: &std::path::Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let ext = crate::files::extension(path);
    if ext == "txt" {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut start = vec![];
    if Read::by_ref(&mut file).take(1024).read_to_end(&mut start).is_err() {
        return false;
    }
    // Some have other bytes before it.
    let Some(at) = start.windows(5).position(|w| w == b"%PDF-") else { return false };
    if ext == "pdf" {
        return true;
    }
    // Its version is all there is on that line.
    let line = start[at + 5..].split(|b| matches!(b, b'\r' | b'\n')).next().unwrap_or_default().trim_ascii_end();
    let version = matches!(line, [a, b'.', b] if a.is_ascii_digit() && b.is_ascii_digit());
    if !version || at > 0 && !matches!(start[at - 1], b'\r' | b'\n') && start[..at].is_ascii() {
        return false;
    }
    let mut end = vec![];
    let size = file.metadata().map_or(0, |m| m.len());
    let _ = file.seek(SeekFrom::Start(size.saturating_sub(2048))).and_then(|_| file.take(2048).read_to_end(&mut end));
    let has = |data: &[u8], what: &[u8]| data.windows(what.len()).any(|w| w == what);
    // A text that shows a whole one starts with something else.
    has(&end, b"startxref") && (at == 0 || !start.is_ascii()) || at == 0 && has(&start, b" obj")
}
