//! A self-contained PDF 1.7 writer. The page image matches the preview,
//! with an invisible, positioned text layer for search and selection.
use crate::{
    crypt,
    files::Result,
    odt::Text,
    pages::{paginate, Canvas, Kind},
};
use flate2::{write::ZlibEncoder, Compression};
use std::io::Write;

struct Pdf {
    bytes: Vec<u8>,
    offsets: Vec<usize>,
    crypt: Option<crypt::Pdf>,
}
impl Pdf {
    fn object(&mut self, id: usize, body: &[u8]) {
        self.offsets[id] = self.bytes.len();
        writeln!(self.bytes, "{id} 0 obj").unwrap();
        self.bytes.extend_from_slice(body);
        self.bytes.extend_from_slice(b"\nendobj\n");
    }
    fn stream(&mut self, id: usize, fields: &str, data: &[u8]) -> Result<()> {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        z.write_all(data).map_err(|e| e.to_string())?;
        let mut data = z.finish().map_err(|e| e.to_string())?;
        if let Some(crypt) = &self.crypt {
            data = crypt.stream(&data)?;
        }
        let mut stream = format!(
            "<< {fields} /Filter /FlateDecode /Length {} >>\nstream\n",
            data.len()
        )
        .into_bytes();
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
            let id = self.offsets.len();
            self.offsets.push(0);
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
/// A PDF of the document, encrypted with AES-256 when there is a password.
pub fn encode(doc: &Text, password: Option<&crypt::Password>) -> Result<Vec<u8>> {
    let mut canvas = Canvas::new()?;
    let pages = paginate(&mut canvas, doc)?;
    let mut pdf = Pdf {
        bytes: b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec(),
        offsets: vec![0; 4 + 3 * pages.len()],
        crypt: password.map(crypt::Pdf::new).transpose()?,
    };
    // AES-256 is part of PDF 2.0, or of 1.7 with Adobe's extension level 8.
    let level = if password.is_some() { " /Extensions << /ADBE << /BaseVersion /1.7 /ExtensionLevel 8 >> >>" } else { "" };
    pdf.object(1, format!("<< /Type /Catalog /Pages 2 0 R{level} >>").as_bytes());
    let kids = (0..pages.len())
        .map(|i| format!("{} 0 R ", 4 + 3 * i))
        .collect::<String>();
    pdf.object(
        2,
        format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", pages.len()).as_bytes(),
    );
    pdf.object(
        3,
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>",
    );
    for (i, page) in pages.iter().enumerate() {
        canvas.render(page)?;
        let (w, h) = page.size;
        let (pw, ph) = (w as f64 / 3., h as f64 / 3.);
        let id = 4 + 3 * i;
        pdf.object(id,format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /Font << /F 3 0 R >> /XObject << /Im {} 0 R >> >> /Contents {} 0 R >>",id+1,id+2).as_bytes());
        let mut image = canvas.pixels().to_vec();
        for p in image.chunks_exact_mut(3) {
            p.swap(0, 2);
        }
        pdf.stream(id+1,&format!("/Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8"),&image)?;
        let mut ops = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im Do Q\nBT 3 Tr\n").into_bytes();
        for op in page {
            if let Kind::Text(font, text) = &op.kind {
                if text.is_empty() {
                    continue;
                }
                let size = (font.size as f32 / 20.).clamp(2., 160.);
                let x = op.x as f32 / 3.;
                let y = (h - op.y) as f32 / 3. - size;
                let scale = (op.w as f32 / 3.) / (size * 0.556 * text.chars().count() as f32);
                write!(ops, "/Span << /ActualText <FEFF").unwrap();
                for u in text.encode_utf16() {
                    write!(ops, "{u:04X}").unwrap();
                }
                write!(
                    ops,
                    "> >> BDC /F {size:.2} Tf {scale:.4} 0 0 1 {x:.2} {y:.2} Tm <"
                )
                .unwrap();
                for ch in text.chars() {
                    write!(ops, "{:02X}", if ch.is_ascii() { ch as u8 } else { b'?' }).unwrap();
                }
                ops.extend_from_slice(b"> Tj EMC\n");
            }
        }
        ops.extend_from_slice(b"ET\n");
        pdf.stream(id + 2, "", &ops)?;
    }
    Ok(pdf.finish())
}
