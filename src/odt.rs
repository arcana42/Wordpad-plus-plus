//! Native ODF text package support. Sizes and paragraph offsets are in twips.
use crate::{files::Result, margins};
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    collections::HashMap,
    fmt::Write as _,
    io::{Cursor, Read, Write},
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
pub(crate) const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const MIME: &str = "application/vnd.oasis.opendocument.text";
pub(crate) const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
pub(crate) const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
pub(crate) const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
pub(crate) const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
const LIMIT: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct Attachment {
    pub class: String,
    pub data: Vec<u8>,
}
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct Font {
    pub attachment: Option<std::sync::Arc<Attachment>>,
    pub face: String,
    pub size: i32,
    pub effects: u32,
    pub color: Option<u32>,
    pub back: Option<u32>,
    pub link: Option<String>,
}
impl Default for Font {
    fn default() -> Self {
        Self {
            face: "Calibri".into(),
            size: 240,
            effects: 0,
            color: None,
            back: None,
            link: None,
            attachment: None,
        }
    }
}
/// Relative spacing uses 240 units per line. Physical distances are twips.
#[derive(Debug, Clone, Copy, Default, Hash, PartialEq, Eq)]
pub enum Leading {
    #[default]
    Single,
    Multiple(i32),
    Exact(i32),
    Minimum(i32),
}
#[derive(Debug, Clone, Default, Hash, PartialEq, Eq)]
pub struct Layout {
    pub cell_fill: Option<u32>,
    pub align: u16,
    pub left: i32,
    pub right: i32,
    pub first: i32,
    pub before: i32,
    pub after: i32,
    pub leading: Leading,
    pub tabs: Vec<TabStop>,
    pub list: u16,
    pub list_start: u16, // zero continues the current run
    pub rule: u8,        // 1 = top border, 2 = bottom border
}
#[derive(Debug, Clone, Hash, PartialEq, Eq)]
pub struct TabStop {
    pub position: i32,
    pub align: TabAlign,
}
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
pub enum TabAlign {
    Left,
    Center,
    Right,
    Decimal,
}
#[derive(Debug, Default, PartialEq, Clone)]
pub struct Paragraph {
    pub extra: crate::layout::Extra,
    pub layout: Layout,
    pub runs: Vec<(Font, String)>,
}
/// Rows contain cells. Each cell owns its paragraphs, including empty ones.
#[derive(Debug, Default, PartialEq, Clone)]
pub struct Table {
    pub rows: Vec<Vec<Vec<Paragraph>>>,
    /// Nominal widths in twips, scaled together when fitting to a window.
    pub widths: Vec<usize>,
}
impl Table {
    /// How wide the table is where there is room for `room`: as wide as it was,
    /// or all of it if its widths only say how the columns compare.
    pub fn total(&self, room: usize) -> usize {
        let own = self.rows.first().and_then(|r| r.first()?.first()).map_or(0, |p| p.extra.placement.table_width);
        let sum: usize = self.widths.iter().sum();
        match own {
            1.. => own as usize,
            _ if self.widths.iter().all(|&w| w > 0) && (2001..=room).contains(&sum) => sum,
            _ => room,
        }
        .max(100)
    }
    pub fn columns(&self, count: usize, width: usize) -> Vec<usize> {
        if count == 0 {
            return vec![];
        }
        let valid =
            self.widths.len() == count && self.widths.iter().all(|&w| w > 0 && w <= 1_000_000);
        let mut remaining = width.max(count);
        let mut weight = if valid {
            self.widths.iter().sum()
        } else {
            count
        };
        (0..count)
            .map(|i| {
                let w = if valid { self.widths[i] } else { 1 };
                let actual =
                    ((remaining * w + weight / 2) / weight).clamp(1, remaining - (count - i - 1));
                remaining -= actual;
                weight -= w;
                actual
            })
            .collect()
    }
}
#[derive(Debug, PartialEq, Clone)]
pub enum Block {
    Para(Paragraph),
    Table(Table),
}
/// Plain text with tab-separated table cells.
#[cfg(not(windows))]
pub fn plain_text(doc: &[Block]) -> String {
    fn para(p: &Paragraph) -> String {
        if let Some(t) = &p.extra.nested {
            return table(t);
        }
        p.runs
            .iter()
            .map(|r| r.1.as_str())
            .collect::<String>()
            .replace('\u{b}', "\n")
    }
    fn table(t: &Table) -> String {
        t.rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.iter().map(para).collect::<Vec<_>>().join(" "))
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
    doc.iter()
        .map(|b| match b {
            Block::Para(p) => para(p),
            Block::Table(t) => table(t),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
pub type Text = Vec<Block>;

// The 32-pixel picture of the application icon, on its own: the whole icon is
// in the program's resources already.
pub(crate) fn attachment_icon() -> &'static [u8] {
    include_bytes!("attachment.png")
}
pub(crate) fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn escaped(s: &str, out: &mut String) -> Result<()> {
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            margins::PAGE => {
                out.push_str(r#"<text:page-number text:select-page="current">1</text:page-number>"#)
            }
            margins::TOTAL => out.push_str("<text:page-count>1</text:page-count>"),
            '\t' => out.push_str("<text:tab/>"),
            '\n' | '\u{b}' | '\u{2028}' => out.push_str("<text:line-break/>"),
            ' ' => {
                let mut n = 1;
                while chars.next_if_eq(&' ').is_some() {
                    n += 1;
                }
                if n == 1 && chars.peek().is_some() && !out.ends_with('>') {
                    out.push(' ');
                } else {
                    write!(out, "<text:s text:c=\"{n}\"/>").unwrap();
                }
            }
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => {
                return Err("Unsupported control character in document.".into())
            }
            _ => out.push(c),
        }
        if out.len() > LIMIT {
            return Err("ODT content exceeds 64 MiB.".into());
        }
    }
    Ok(())
}

/// Beside the text of a cell, as Word has it; none above and below.
const PADDING: &str = r#" fo:padding-top="0in" fo:padding-bottom="0in" fo:padding-left="0.075in" fo:padding-right="0.075in""#;
/// Where a list's marker stands. The indents of the paragraph count.
const LABEL: &str = r#"<style:list-level-properties text:list-level-position-and-space-mode="label-alignment"><style:list-level-label-alignment text:label-followed-by="listtab" fo:text-indent="-0.25in" fo:margin-left="0.25in"/></style:list-level-properties>"#;
pub fn encode(doc: &Text) -> Result<Vec<u8>> {
    let mut styles = String::new();
    let mut body = String::new();
    let mut fonts = HashMap::new();
    let mut paragraphs = HashMap::new();
    let mut columns = String::new();
    let mut pics = Vec::new();
    let mut attachments = Vec::new();
    let mut emit = |p: &Paragraph, body: &mut String, list: &mut u16| -> Result<()> {
        // A list item without indents gets the usual ones.
        let mut l = p.layout.clone();
        if l.list != 0 && l.left == 0 && l.first == 0 {
            (l.left, l.first) = (360, -360);
        }
        let l = &l;
        let id = paragraphs.len();
        let page = p.extra.page_before;
        let pid=paragraphs.entry((l.clone(), page)).or_insert_with(||{
            let page=if page{r#" fo:break-before="page""#}else{""};
            let align=match l.align{2=>"end",3=>"center",4=>"justify",_=>"start"};
            let top=if l.rule&1!=0{r##" fo:border-top="0.75pt solid #000000""##}else{""};
            let bottom=if l.rule&2!=0{r##" fo:border-bottom="0.75pt solid #000000""##}else{""};
            let pt=|n:i32|n as f64/20.;
            let leading=match l.leading {
                Leading::Single=>String::new(),
                Leading::Multiple(n)=>format!(r#" fo:line-height="{}%""#,n as f64/2.4),
                Leading::Exact(n)=>format!(r#" fo:line-height="{}pt""#,pt(n)),
                Leading::Minimum(n)=>format!(r#" style:line-height-at-least="{}pt""#,pt(n)),
            };
            write!(styles,r#"<style:style style:name="P{id}" style:family="paragraph"><style:paragraph-properties fo:text-align="{align}" fo:margin-left="{}pt" fo:margin-right="{}pt" fo:text-indent="{}pt" fo:margin-top="{}pt" fo:margin-bottom="{}pt"{page}{leading}{top}{bottom}>"#,pt(l.left),pt(l.right),pt(l.first),pt(l.before),pt(l.after)).unwrap();
            if !l.tabs.is_empty(){
                styles.push_str("<style:tab-stops>");
                for tab in &l.tabs {
                    let attr=match tab.align {
                        TabAlign::Center=>r#"style:type="center""#,
                        TabAlign::Right=>r#"style:type="right""#,
                        TabAlign::Decimal=>r#"style:type="char" style:char=".""#,
                        _=>r#"style:type="left""#,
                    };
                    write!(styles,r#"<style:tab-stop style:position="{}pt" {attr}/>"#,pt(tab.position)).unwrap();
                }
                styles.push_str("</style:tab-stops>");
            }
            styles.push_str("</style:paragraph-properties></style:style>");
            id
        });
        if *list != l.list {
            if *list != 0 {
                body.push_str("</text:list>");
            }
            if l.list != 0 {
                write!(body, r#"<text:list text:style-name="L{}">"#, l.list).unwrap();
            }
            *list = l.list;
        }
        if *list != 0 {
            if l.list_start > 0 {
                write!(
                    body,
                    r#"<text:list-item text:start-value="{}">"#,
                    l.list_start
                )
                .unwrap();
            } else {
                body.push_str("<text:list-item>");
            }
        }
        write!(body, r#"<text:p text:style-name="P{pid}">"#).unwrap();
        for picture in &p.extra.images {
            pics.push(picture.clone());
            let id = pics.len();
            let side = if picture.right { "right" } else { "left" };
            write!(styles,r#"<style:style style:name="Fig{id}" style:family="graphic"><style:graphic-properties style:wrap="parallel" style:horizontal-pos="{side}" style:horizontal-rel="paragraph" style:vertical-pos="from-top" style:vertical-rel="paragraph" fo:margin="4pt"/></style:style>"#).unwrap();
            write!(body,r#"<draw:frame draw:style-name="Fig{id}" draw:name="Image{id}" text:anchor-type="paragraph" svg:width="{}pt" svg:height="{}pt" svg:y="{}pt">"#,picture.width as f64/20.,picture.height as f64/20.,picture.y as f64/20.).unwrap();
            for (ext, ..) in picture.stored_as() {
                write!(body,r#"<draw:image xlink:href="Pictures/image{id}.{ext}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>"#).unwrap();
            }
            body.push_str("</draw:frame>");
        }
        for (f, value) in &p.runs {
            if let Some(object) = &f.attachment {
                attachments.push(object.clone());
                let id = attachments.len();
                let title = xml(value.trim_start_matches('[').trim_end_matches(']'));
                write!(body,r#"<draw:frame draw:name="{title}" text:anchor-type="as-char" svg:width="18pt" svg:height="18pt"><draw:object-ole xlink:href="./Object {id}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/><draw:image xlink:href="ObjectReplacements/file.png" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/></draw:frame>"#).unwrap();
            }
            let n = fonts.len();
            let id=fonts.entry(f.clone()).or_insert_with(||{
                // Asian and right-to-left text has its own.
                let size=f.size as f64/20.;
                write!(styles,r#"<style:style style:name="T{n}" style:family="text"><style:text-properties fo:font-family="{}" fo:font-size="{size}pt" style:font-size-asian="{size}pt" style:font-size-complex="{size}pt""#,xml(&f.face)).unwrap();
                if !crate::shared::latin(&f.face){write!(styles,r#" style:font-family-asian="{}""#,xml(&f.face)).unwrap();}
                for (bit,a) in [(1,r#" fo:font-weight="bold" style:font-weight-asian="bold" style:font-weight-complex="bold""#),(2,r#" fo:font-style="italic" style:font-style-asian="italic" style:font-style-complex="italic""#),(4,r#" style:text-underline-style="solid""#),(8,r#" style:text-line-through-style="solid""#)]{
                    if f.effects&bit!=0 {styles.push_str(a);}
                }
                for (attr,color) in [("color",f.color),("background-color",f.back)]{
                    if let Some(v)=color{write!(styles," fo:{attr}=\"#{v:06x}\"").unwrap();}
                }
                if f.effects&crate::edit::SUPERSCRIPT!=0{styles.push_str(r#" style:text-position="super 65%""#);}
                if f.effects&crate::edit::SUBSCRIPT!=0{styles.push_str(r#" style:text-position="sub 65%""#);}
                styles.push_str("/></style:style>");n
            });
            if let Some(url) = &f.link {
                write!(
                    body,
                    r#"<text:a xlink:type="simple" xlink:href="{}">"#,
                    xml(url)
                )
                .unwrap();
            }
            write!(body, r#"<text:span text:style-name="T{id}">"#).unwrap();
            escaped(value, body)?;
            body.push_str("</text:span>");
            if f.link.is_some() {
                body.push_str("</text:a>");
            }
        }
        body.push_str("</text:p>");
        if *list != 0 {
            body.push_str("</text:list-item>");
        }
        Ok(())
    };
    fn write_grid(
        table: &Table,
        total: usize,
        serial: &mut usize,
        columns: &mut String,
        body: &mut String,
        emit: &mut impl FnMut(&Paragraph, &mut String, &mut u16) -> Result<()>,
    ) -> Result<()> {
        *serial += 1;
        let idx = *serial;
        let rows = &table.rows;
        let width = rows.iter().map(Vec::len).max().unwrap_or(1);
        let total = table.total(total);
        let edges = crate::layout::edges(table);
        let mut looks = HashMap::<String, usize>::new();
        let align = if rows.first().and_then(|r| r.first()?.first()).is_some_and(|p| p.extra.placement.centered_table) { "center" } else { "left" };
        let left = rows.first().and_then(|r| r.first()?.first()).map_or(0, |p| p.extra.placement.table_left);
        write!(columns, r#"<style:style style:name="Grid{idx}" style:family="table"><style:table-properties style:width="{}pt" fo:margin-left="{}pt" table:align="{align}" table:border-model="collapsing"/></style:style>"#, total as f64 / 20., left as f64 / 20.).unwrap();
        write!(body, r#"<table:table table:name="Table{idx}" table:style-name="Grid{idx}">"#).unwrap();
        for (i, w) in table.columns(width, total).into_iter().enumerate() {
            write!(columns,r#"<style:style style:name="C{idx}_{i}" style:family="table-column"><style:table-column-properties style:column-width="{}pt" style:rel-column-width="{w}*"/></style:style>"#,w as f64/20.).unwrap();
            write!(
                body,
                r#"<table:table-column table:style-name="C{idx}_{i}"/>"#
            )
            .unwrap();
        }
        let mut list = 0;
        for (i, row) in rows.iter().enumerate() {
            body.push_str("<table:table-row>");
            for (j, (cell, w)) in row.iter().zip(table.columns(width, total)).enumerate() {
                let head = cell.first();
                let fill = head.and_then(|p| p.layout.cell_fill);
                let padding = head.and_then(|p| p.extra.placement.padding);
                let lines = edges.as_ref().map(|e| e[i][j]);
                let style = if fill.is_none() && padding.is_none() && lines.is_none() {
                    "GridCell".into()
                } else {
                    let mut look = String::new();
                    if let Some(fill) = fill { write!(look, r##" fo:background-color="#{fill:06x}""##).unwrap() }
                    for (name, line) in ["top", "left", "bottom", "right"].iter().zip(lines.unwrap_or([Some(crate::layout::GRID); 4])) {
                        match line {
                            Some((size, color)) => write!(look, r##" fo:border-{name}="{}pt solid #{color:06x}""##, size as f64 / 8.).unwrap(),
                            None => write!(look, r#" fo:border-{name}="none""#).unwrap(),
                        }
                    }
                    match padding {
                        Some(v) => write!(look, r#" fo:padding="{}pt""#, v as f64 / 20.).unwrap(),
                        None => look.push_str(PADDING),
                    }
                    // Cells that look the same share a style.
                    let n = looks.len();
                    let n = *looks.entry(look.clone()).or_insert_with(|| {
                        write!(columns, r#"<style:style style:name="Cell{idx}_{n}" style:family="table-cell"><style:table-cell-properties{look}/></style:style>"#).unwrap();
                        n
                    });
                    format!("Cell{idx}_{n}")
                };
                write!(
                    body,
                    r#"<table:table-cell table:style-name="{style}" office:value-type="string">"#
                )
                .unwrap();
                for p in cell {
                    if let Some(sub) = &p.extra.nested {
                        if list != 0 {
                            body.push_str("</text:list>");
                            list = 0;
                        }
                        write_grid(
                            sub,
                            w.saturating_sub(180).max(100),
                            serial,
                            columns,
                            body,
                            emit,
                        )?;
                    } else {
                        emit(p, body, &mut list)?;
                    }
                }
                if list != 0 {
                    body.push_str("</text:list>");
                    list = 0;
                }
                body.push_str("</table:table-cell>");
            }
            body.push_str("</table:table-row>");
        }

        body.push_str("</table:table>");
        Ok(())
    }
    let paper = doc
        .first()
        .and_then(crate::layout::head)
        .and_then(|p| p.extra.placement.paper)
        .unwrap_or_default();
    let mut list = 0;
    let mut serial = 0;
    let mut section = crate::layout::Columns::default();
    for (idx, block) in doc.iter().enumerate() {
        if let Some(c) = crate::layout::head(block).and_then(|p| p.extra.columns) {
            if list != 0 {
                body.push_str("</text:list>");
                list = 0;
            }
            if section.count > 1 {
                body.push_str("</text:section>")
            }
            section = c;
            if c.count > 1 {
                write!(columns,r#"<style:style style:name="Sect{idx}" style:family="section"><style:section-properties><style:columns fo:column-count="{}" fo:column-gap="{}pt"/></style:section-properties></style:style>"#,c.count,c.gap as f64/20.).unwrap();
                write!(
                    body,
                    r#"<text:section text:name="Section{idx}" text:style-name="Sect{idx}">"#
                )
                .unwrap();
            }
        }
        match block {
            Block::Para(p) => emit(p, &mut body, &mut list)?,
            Block::Table(t) => {
                if list != 0 {
                    body.push_str("</text:list>");
                    list = 0;
                }
                write_grid(
                    t,
                    paper.column(section),
                    &mut serial,
                    &mut columns,
                    &mut body,
                    &mut emit,
                )?;
            }
        }
    }
    if list != 0 {
        body.push_str("</text:list>");
    }
    if section.count > 1 {
        body.push_str("</text:section>");
    }
    let mut master = String::new();
    if let Some(parts) = doc
        .first()
        .and_then(crate::layout::head)
        .and_then(|p| p.extra.margins.as_deref())
    {
        {
            let (name, variants) = ("header", &parts.header);
            for (i, suffix) in [(0, ""), (2, "-left"), (1, "-first")] {
                let Some(part) = &variants[i] else { continue };
                write!(master, "<style:{name}{suffix}>").unwrap();
                let mut list = 0;
                for block in part.iter() {
                    match block {
                        Block::Para(p) => emit(p, &mut master, &mut list)?,
                        Block::Table(t) => {
                            if list != 0 {
                                master.push_str("</text:list>");
                                list = 0
                            }
                            write_grid(t, paper.column(Default::default()), &mut serial, &mut columns, &mut master, &mut emit)?;
                        }
                    }
                }
                if list != 0 {
                    master.push_str("</text:list>");
                }
                if part.is_empty() {
                    master.push_str("<text:p/>");
                }
                write!(master, "</style:{name}{suffix}>").unwrap();
            }
        }
    }
    let mut manifest_media = String::new();
    if !attachments.is_empty() {
        manifest_media.push_str(r#"<manifest:file-entry manifest:full-path="ObjectReplacements/file.png" manifest:media-type="image/png"/>"#);
        for id in 1..=attachments.len() {
            write!(manifest_media,r#"<manifest:file-entry manifest:full-path="Object {id}" manifest:media-type="application/vnd.sun.star.oleobject"/>"#).unwrap();
        }
    }
    for (i, p) in pics.iter().enumerate() {
        for (ext, mime, _) in p.stored_as() {
            write!(manifest_media,r#"<manifest:file-entry manifest:full-path="Pictures/image{}.{ext}" manifest:media-type="{mime}"/>"#,i+1).unwrap();
        }
    }
    for (i, fmt) in ["1", "a", "A", "i", "I"].iter().enumerate() {
        write!(styles,r#"<text:list-style style:name="L{}"><text:list-level-style-number text:level="1" style:num-format="{fmt}" style:num-suffix=".">{LABEL}</text:list-level-style-number></text:list-style>"#,i+2).unwrap();
    }
    let content = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:draw="{DRAW}" xmlns:svg="{SVG}" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:office="{OFFICE}" xmlns:table="{TABLE}" xmlns:text="{TEXT}" xmlns:style="{STYLE}" xmlns:fo="{FO}" office:version="1.4">
<office:automatic-styles><style:style style:name="GridCell" style:family="table-cell"><style:table-cell-properties fo:border="0.75pt solid #849abd"{PADDING}/></style:style><text:list-style style:name="L1"><text:list-level-style-bullet text:level="1" text:bullet-char="•">{LABEL}<style:text-properties fo:font-family="OpenSymbol"/></text:list-level-style-bullet></text:list-style>{columns}{styles}</office:automatic-styles>
<office:body><office:text>{body}</office:text></office:body></office:document-content>"#
    );
    if content.len() > LIMIT {
        return Err("ODT content exceeds 64 MiB.".into());
    }
    let style_part = {
        manifest_media.push_str(r#"<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>"#);
        // Only headers need these there too.
        if master.is_empty() {
            columns.clear();
            styles.clear();
        }
        let geometry = format!(
            r#"fo:page-width="{}pt" fo:page-height="{}pt" fo:margin-left="{}pt" fo:margin-right="{}pt" fo:margin-top="{}pt" fo:margin-bottom="{}pt""#,
            paper.width as f64 / 20.,
            paper.height as f64 / 20.,
            paper.left as f64 / 20.,
            paper.right as f64 / 20.,
            paper.top as f64 / 20.,
            paper.bottom as f64 / 20.
        );
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-styles xmlns:draw="{DRAW}" xmlns:svg="{SVG}" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:office="{OFFICE}" xmlns:table="{TABLE}" xmlns:text="{TEXT}" xmlns:style="{STYLE}" xmlns:fo="{FO}" office:version="1.4">
<office:automatic-styles><style:page-layout style:name="Letter"><style:page-layout-properties {geometry}/></style:page-layout>
<style:style style:name="GridCell" style:family="table-cell"><style:table-cell-properties fo:border="0.75pt solid #849abd"{PADDING}/></style:style>{columns}{styles}
</office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="Letter">{master}</style:master-page></office:master-styles></office:document-styles>"#
        )
    };
    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.4">
<manifest:file-entry manifest:full-path="/" manifest:version="1.4" manifest:media-type="{MIME}"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
{manifest_media}</manifest:manifest>"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (part, s, mode) in [
        ("mimetype", MIME, CompressionMethod::Stored),
        ("content.xml", content.as_str(), CompressionMethod::Deflated),
        ("styles.xml", style_part.as_str(), CompressionMethod::Deflated),
        (
            "META-INF/manifest.xml",
            manifest.as_str(),
            CompressionMethod::Deflated,
        ),
    ] {
        zip.start_file(part, SimpleFileOptions::default().compression_method(mode))
            .map_err(|e| e.to_string())?;
        zip.write_all(s.as_bytes()).map_err(|e| e.to_string())?;
    }
    for (i, p) in pics.iter().enumerate() {
        for (ext, _, data) in p.stored_as() {
            zip.start_file(format!("Pictures/image{}.{ext}", i + 1), SimpleFileOptions::default())
                .map_err(|e| e.to_string())?;
            zip.write_all(data).map_err(|e| e.to_string())?;
        }
    }
    if !attachments.is_empty() {
        zip.start_file("ObjectReplacements/file.png", SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        zip.write_all(attachment_icon())
            .map_err(|e| e.to_string())?;
        for (i, obj) in attachments.iter().enumerate() {
            zip.start_file(format!("Object {}", i + 1), SimpleFileOptions::default())
                .map_err(|e| e.to_string())?;
            zip.write_all(&obj.data).map_err(|e| e.to_string())?;
        }
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}

pub(crate) fn length(v: &str, base: i32) -> Option<i32> {
    for (unit, scale) in [
        ("pt", 20.),
        ("in", 1440.),
        ("cm", 1440. / 2.54),
        ("mm", 1440. / 25.4),
        ("px", 15.),
        ("%", base as f64 / 100.),
    ] {
        if let Some(n) = v.strip_suffix(unit) {
            return Some((n.parse::<f64>().ok()? * scale).round() as i32);
        }
    }
    None
}
fn color(s: &str) -> Option<u32> {
    s.strip_prefix('#')
        .filter(|h| h.len() == 6)
        .and_then(|h| u32::from_str_radix(h, 16).ok())
}
/// A level of a list: its marker (0 none, 1 bullet, 2 1., 3 a., 4 A., 5 i.,
/// 6 I.) and its indents.
#[derive(Clone, Copy)]
struct Level {
    kind: u16,
    left: i32,
    first: i32,
}
impl Level {
    fn read(n: Node) -> Self {
        let kind = match (n.tag_name().name(), n.attribute((STYLE, "num-format")).unwrap_or("")) {
            ("list-level-style-number", "") => 0,
            ("list-level-style-number", "a") => 3,
            ("list-level-style-number", "A") => 4,
            ("list-level-style-number", "i") => 5,
            ("list-level-style-number", "I") => 6,
            ("list-level-style-number", _) => 2,
            _ => 1,
        };
        let size = |n: Option<Node>, key: (&str, &str)| n.and_then(|n| n.attribute(key)).and_then(|v| length(v, 0)).unwrap_or(0).clamp(-30000, 30000);
        let props = n.children().find(|c| c.has_tag_name((STYLE, "list-level-properties")));
        let label = props.and_then(|p| p.children().find(|c| c.has_tag_name((STYLE, "list-level-label-alignment"))));
        let (left, first) = match label {
            Some(_) => (size(label, (FO, "margin-left")), size(label, (FO, "text-indent"))),
            None => {
                let width = size(props, (TEXT, "min-label-width"));
                (size(props, (TEXT, "space-before")) + width, -width)
            }
        };
        Self { kind, left, first: if kind == 0 { 0 } else { first } }
    }
}
#[derive(Default)]
struct Styles<'a> {
    media: crate::layout::Media,
    lists: HashMap<&'a str, [Option<Level>; 10]>,
    faces: HashMap<&'a str, &'a str>,
    nodes: HashMap<(&'a str, &'a str), Node<'a, 'a>>,
}
impl<'a> Styles<'a> {
    fn collect(&mut self, doc: &'a Document<'a>) {
        for el in doc
            .descendants()
            .filter(|e| e.has_tag_name((TEXT, "list-style")))
        {
            let Some(name) = el.attribute((STYLE, "name")) else { continue };
            let mut levels = [None; 10];
            for n in el.children().filter(|n| n.tag_name().name().starts_with("list-level-style-")) {
                let i = n.attribute((TEXT, "level")).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                if let Some(level) = levels.get_mut(i.wrapping_sub(1)) { *level = Some(Level::read(n)) }
            }
            self.lists.insert(name, levels);
        }
        for el in doc
            .descendants()
            .filter(|n| n.tag_name().namespace() == Some(STYLE))
        {
            let name = el.attribute((STYLE, "name")).unwrap_or("");
            match el.tag_name().name() {
                "font-face" => {
                    if let Some(f) = el.attribute((SVG, "font-family")) {
                        self.faces.insert(name, f);
                    }
                }
                "style" | "default-style" => {
                    if let Some(family) = el.attribute((STYLE, "family")) {
                        self.nodes.insert((family, name), el);
                    }
                }
                _ => {}
            }
        }
    }
    /// The list a paragraph's style, or one it is based on, puts it in.
    fn list_of(&self, mut name: &'a str) -> Option<&'a str> {
        for _ in 0..32 {
            let node = self.nodes.get(&("paragraph", name))?;
            if let Some(list) = node.attribute((STYLE, "list-style-name")) { return Some(list) }
            name = node.attribute((STYLE, "parent-style-name"))?;
        }
        None
    }
    /// Whether a paragraph's own style says where it begins.
    fn indented(&self, name: &str) -> bool {
        self.nodes.get(&("paragraph", name)).is_some_and(|n| {
            n.children().any(|c| c.has_tag_name((STYLE, "paragraph-properties")) && ["margin-left", "margin", "text-indent"].iter().any(|k| c.attribute((FO, *k)).is_some()))
        })
    }
    fn apply(&self, family: &str, name: &str, font: &mut Font, layout: &mut Layout) {
        let mut name = name;
        let mut chain = Vec::new();
        for _ in 0..32 {
            let Some(&node) = self.nodes.get(&(family, name)) else {
                break;
            };
            if chain.contains(&node) {
                break;
            }
            chain.push(node);
            let Some(parent) = node.attribute((STYLE, "parent-style-name")) else {
                break;
            };
            name = parent;
        }
        for node in chain.into_iter().rev() {
            for n in node.children().filter(Node::is_element) {
                if n.has_tag_name((STYLE, "paragraph-properties")) {
                    for (key, flag) in [("border-top", 1), ("border-bottom", 2)] {
                        if let Some(border) = n
                            .attribute((FO, key))
                            .or_else(|| n.attribute((FO, "border")))
                        {
                            if matches!(border, "none" | "hidden") {
                                layout.rule &= !flag;
                            } else {
                                layout.rule |= flag;
                            }
                        }
                    }
                    if let Some(a) = n.attribute((FO, "text-align")) {
                        layout.align = match a {
                            "end" | "right" => 2,
                            "center" => 3,
                            "justify" => 4,
                            _ => 1,
                        };
                    }
                    if let Some(group) = n.children().find(|c| c.has_tag_name((STYLE, "tab-stops")))
                    {
                        layout.tabs.clear();
                        for tab in group
                            .children()
                            .filter(|c| c.has_tag_name((STYLE, "tab-stop")))
                            .take(32)
                        {
                            if let Some(position) = tab
                                .attribute((STYLE, "position"))
                                .and_then(|v| length(v, 0))
                                .filter(|v| *v > 0 && *v <= 30000)
                            {
                                let align = match tab.attribute((STYLE, "type")) {
                                    Some("center") => TabAlign::Center,
                                    Some("right") => TabAlign::Right,
                                    Some("char") => TabAlign::Decimal,
                                    _ => TabAlign::Left,
                                };
                                layout.tabs.push(TabStop { position, align });
                            }
                        }
                        layout.tabs.sort_by_key(|t| t.position);
                    }
                    for (key, field, min) in [
                        ("margin-left", &mut layout.left, -30000),
                        ("margin-right", &mut layout.right, -30000),
                        ("text-indent", &mut layout.first, -30000),
                        ("margin-top", &mut layout.before, 0),
                        ("margin-bottom", &mut layout.after, 0),
                    ] {
                        if let Some(v) = n.attribute((FO, key)).and_then(|v| length(v, *field)) {
                            *field = v.clamp(min, 30000);
                        }
                    }
                    if let Some(value) = n.attribute((FO, "line-height")) {
                        if value == "normal" {
                            layout.leading = Leading::Single;
                        } else if let Some(v) = length(value, 240) {
                            layout.leading = if value.ends_with('%') {
                                Leading::Multiple(v.clamp(12, 2400))
                            } else {
                                Leading::Exact(v.clamp(1, 30000))
                            };
                        }
                    }
                    if let Some(v) = n
                        .attribute((STYLE, "line-height-at-least"))
                        .and_then(|v| length(v, 0))
                    {
                        layout.leading = Leading::Minimum(v.clamp(1, 30000));
                    }
                }
                if !n.has_tag_name((STYLE, "text-properties")) {
                    continue;
                }
                if let Some(s) = n.attribute((FO, "font-family")).or_else(|| {
                    n.attribute((STYLE, "font-name"))
                        .map(|s| self.faces.get(s).copied().unwrap_or(s))
                }) {
                    font.face = s.trim_matches(['\'', '"']).chars().take(31).collect();
                }
                if let Some(v) = n
                    .attribute((FO, "font-size"))
                    .and_then(|v| length(v, font.size))
                {
                    font.size = v.clamp(20, 32760);
                }
                for (attr, bit) in [
                    ((FO, "font-weight"), 1),
                    ((FO, "font-style"), 2),
                    ((STYLE, "text-underline-style"), 4),
                    ((STYLE, "text-line-through-style"), 8),
                ] {
                    if let Some(v) = n.attribute(attr) {
                        let enabled = match bit {
                            1 => v == "bold" || v.parse::<u16>().unwrap_or(0) >= 600,
                            2 => matches!(v, "italic" | "oblique"),
                            _ => v != "none",
                        };
                        if enabled {
                            font.effects |= bit;
                        } else {
                            font.effects &= !bit;
                        }
                    }
                }
                if let Some(value) = n.attribute((STYLE, "text-position")) {
                    font.effects &= !(crate::edit::SUBSCRIPT | crate::edit::SUPERSCRIPT);
                    font.effects |= match value.split_whitespace().next() {
                        Some("super") => crate::edit::SUPERSCRIPT,
                        Some("sub") => crate::edit::SUBSCRIPT,
                        _ => 0,
                    };
                }
                if let Some(v) = n.attribute((FO, "color")) {
                    font.color = color(v);
                }
                if let Some(v) = n.attribute((FO, "background-color")) {
                    font.back = color(v);
                }
            }
        }
    }
}

fn inline(
    node: Node,
    styles: &Styles,
    mut font: Font,
    p: &mut Paragraph,
    left: &mut usize,
    depth: u32,
) -> Result<()> {
    if depth > 96 {
        return Err("Excessive ODT nesting.".into());
    }
    if node.has_tag_name((TEXT, "a")) {
        font.link = node
            .attribute(("http://www.w3.org/1999/xlink", "href"))
            .filter(|u| crate::links::valid(u))
            .map(str::to_owned);
    }
    if let Some(name) = node.attribute((TEXT, "style-name")) {
        styles.apply("text", name, &mut font, &mut p.layout);
    }
    let margin = node
        .ancestors()
        .any(|a| a.has_tag_name((STYLE, "master-page")));
    for child in node.children() {
        if child.has_tag_name((DRAW, "frame"))
            && child.attribute((TEXT, "anchor-type")) == Some("as-char")
        {
            p.extra
                .placement
                .inline_at
                .push(p.runs.iter().map(|r| r.1.len()).sum());
        }
        if child.has_tag_name((TEXT, "soft-page-break")) {
            if child.prev_sibling_element().is_some_and(|s| {
                s.has_tag_name((DRAW, "frame"))
                    && s.attribute((TEXT, "anchor-type")) == Some("paragraph")
            }) {
                p.extra.placement.split_picture = true;
            }
            p.extra
                .placement
                .breaks
                .push(p.runs.iter().map(|r| r.1.len()).sum());
            continue;
        }
        let s = if margin && child.has_tag_name((TEXT, "page-number")) {
            margins::PAGE.to_string()
        } else if margin && child.has_tag_name((TEXT, "page-count")) {
            margins::TOTAL.to_string()
        } else if child.is_text() {
            child
                .text()
                .unwrap_or_default()
                .replace(['\t', '\n', '\r'], " ")
        } else if child.has_tag_name((TEXT, "s")) {
            let n = child
                .attribute((TEXT, "c"))
                .unwrap_or("1")
                .parse::<usize>()
                .map_err(|_| "Malformed ODT space count")?;
            if n > *left {
                return Err("Too many spaces in ODT.".into());
            }
            " ".repeat(n)
        } else if child.has_tag_name((TEXT, "note")) {
            child
                .children()
                .find(|c| c.has_tag_name((TEXT, "note-citation")))
                .and_then(|c| c.text())
                .map(|v| format!("[{v}]"))
                .unwrap_or_default()
        } else if child.has_tag_name((TEXT, "tab")) {
            "\t".into()
        } else if child.has_tag_name((TEXT, "line-break")) {
            "\u{b}".into()
        } else {
            if child.tag_name().namespace() == Some(TEXT)
                && !matches!(child.tag_name().name(), "note" | "p" | "h")
            {
                inline(child, styles, font.clone(), p, left, depth + 1)?;
            }
            continue;
        };
        *left = left.checked_sub(s.len()).ok_or("ODT text too large")?;
        if p.runs.last().is_some_and(|(f, _)| *f == font) {
            p.runs.last_mut().unwrap().1.push_str(&s);
        } else {
            p.runs.push((font.clone(), s));
        }
    }
    Ok(())
}

fn parse(s: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        s,
        ParsingOptions {
            nodes_limit: 1_000_000,
            ..Default::default()
        },
    )
    .map_err(|e| format!("Invalid ODT XML: {e}"))
}
pub fn decode(bytes: &[u8]) -> Result<Text> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let optional = zip.index_for_name("styles.xml").is_some();
    let has_mime = zip.index_for_name("mimetype").is_some();
    let mut part = |name: &str| -> Result<String> {
        let f = zip
            .by_name(name)
            .map_err(|_| format!("Could not open {name}. Encrypted documents are unsupported."))?;
        let mut s = String::new();
        f.take(LIMIT as u64 + 1)
            .read_to_string(&mut s)
            .map_err(|e| e.to_string())?;
        if s.len() > LIMIT {
            return Err("ODT XML exceeds 64 MiB.".into());
        }
        Ok(s)
    };
    if has_mime && part("mimetype")?.trim() != MIME {
        return Err("Expected an OpenDocument text file.".into());
    }
    let content = part("content.xml")?;
    let named = if optional {
        part("styles.xml")?
    } else {
        "<empty/>".into()
    };
    let doc = parse(&content)?;
    let names = parse(&named)?;
    let mut styles = Styles::default();
    styles.media = crate::layout::Media::read_odt(&mut zip, [&doc, &names])?;
    styles.collect(&names);
    styles.collect(&doc);
    let root = doc
        .descendants()
        .find(|n| n.has_tag_name((OFFICE, "text")))
        .ok_or("Missing ODT document body.")?;
    let mut result = Vec::new();
    let mut budget = Budget {
        bytes: LIMIT,
        // Merged cells count too: a long report with merged rows can have
        // tens of thousands. The limit stops repeat counts from blowing up.
        cells: 100_000,
    };
    let cols = |style: Node| {
        let n = style
            .descendants()
            .find(|n| n.has_tag_name((STYLE, "columns")))?;
        let count = n
            .attribute((FO, "column-count"))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| {
                n.children()
                    .filter(|n| n.has_tag_name((STYLE, "column")))
                    .count()
                    .max(1)
            });
        let gap = n
            .attribute((FO, "column-gap"))
            .and_then(|v| length(v, 0))
            .unwrap_or(360);
        Some(crate::layout::Columns::new(count, gap))
    };
    let mut page = names
        .descendants()
        .chain(doc.descendants())
        .filter(|n| n.has_tag_name((STYLE, "page-layout")))
        .find_map(cols)
        .unwrap_or_default();
    let masters: Vec<_> = names
        .descendants()
        .chain(doc.descendants())
        .filter(|e| e.has_tag_name((STYLE, "master-page")))
        .collect();
    let master_by_name = |name: &str| {
        masters
            .iter()
            .copied()
            .find(|m| m.attribute((STYLE, "name")) == Some(name))
    };
    let mut groups = 0;
    let mut selected_master = None;
    let mut previous = crate::layout::Columns::default();
    for n in root.descendants().filter(Node::is_element) {
        let index = result.len();
        if n.has_tag_name((TABLE, "table")) {
            if !excluded(n)? {
                result.push(Block::Table(read_table(n, &styles, &mut budget, 1)?));
            }
        } else if is_para(n)
            && !excluded(n)?
            && !(n.ancestors().any(|a| a.has_tag_name((DRAW, "g"))) && !n.has_children())
        {
            result.push(Block::Para(read_para(n, &styles, &mut budget.bytes)?));
        } else if groups < 32
            && n.has_tag_name((DRAW, "g"))
            && !excluded(n)?
            && !n.ancestors().skip(1).any(|a| a.has_tag_name((DRAW, "g")))
        {
            groups += 1;
            if let Some(image) = crate::shapes::group(n, &styles.nodes) {
                let mut para = Paragraph::default();
                para.extra.images.push(image);
                result.push(Block::Para(para));
            }
        } else if n.has_tag_name((DRAW, "frame"))
            && !excluded(n)?
            && !n.ancestors().any(is_para)
            && !n
                .ancestors()
                .skip(1)
                .any(|a| a.has_tag_name((DRAW, "frame")))
        {
            let mut para = Paragraph::default();
            para.extra.images = styles.media.odt(n, &styles.nodes);
            if n.attribute((TEXT, "anchor-type")) == Some("page") {
                let pos = |k| {
                    crate::layout::attr(n, k)
                        .and_then(|s| length(s, 0))
                        .unwrap_or(0)
                };
                let page = n
                    .attribute((TEXT, "anchor-page-number"))
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                para.extra.placement.page_image = Some((pos("x"), pos("y"), page));
            }
            if !para.extra.images.is_empty() {
                result.push(Block::Para(para));
            }
        } else if n.has_tag_name((DRAW, "line"))
            && horizontal(n)
            && !excluded(n)?
            && !n.ancestors().any(is_para)
        {
            let mut p = Paragraph::default();
            p.layout.align = 1;
            p.layout.rule = 2;
            result.push(Block::Para(p));
        }
        if let Some(p) = result.get_mut(index).and_then(crate::layout::head_mut) {
            // Follow named paragraph/table styles to the master page they use.
            let family = if is_para(n) { "paragraph" } else { "table" };
            let mut key = n.attribute((if is_para(n) { TEXT } else { TABLE }, "style-name"));
            let mut selected = None;
            let mut break_before = None;
            for _ in 0..32 {
                let Some(node) = key.and_then(|k| styles.nodes.get(&(family, k))) else {
                    break;
                };
                break_before = break_before.or_else(|| {
                    node.children()
                        .find_map(|c| c.attribute((FO, "break-before")))
                });
                if selected.is_none() {
                    selected = node
                        .attribute((STYLE, "master-page-name"))
                        .and_then(master_by_name);
                }
                key = node.attribute((STYLE, "parent-style-name"));
            }
            p.extra.placement.hard = break_before == Some("page");
            if let Some(master) = selected.or_else(|| {
                if index == 0 {
                    masters.first().copied()
                } else {
                    None
                }
            }) {
                if selected_master != Some(master) {
                    selected_master = Some(master);
                    let key = master.attribute((STYLE, "page-layout-name"));
                    if let Some(style) = names.descendants().chain(doc.descendants()).find(|s| {
                        s.has_tag_name((STYLE, "page-layout"))
                            && s.attribute((STYLE, "name")) == key
                    }) {
                        page = cols(style).unwrap_or_default();
                        if let Some(props) = style
                            .children()
                            .find(|n| n.has_tag_name((STYLE, "page-layout-properties")))
                        {
                            let mut paper = crate::layout::Paper::default();
                            let read = |k: &str, default| {
                                props
                                    .attribute((FO, k))
                                    .and_then(|s| length(s, 0))
                                    .unwrap_or(default)
                            };
                            let m = read("margin", 1080);
                            paper.width = read("page-width", paper.width);
                            paper.height = read("page-height", paper.height);
                            paper.left = read("margin-left", m);
                            paper.right = read("margin-right", m);
                            paper.top = read("margin-top", m);
                            paper.bottom = read("margin-bottom", m);
                            if paper != crate::layout::Paper::default() || index > 0 {
                                p.extra.placement.paper = Some(paper);
                            }
                        }
                    }
                    let next = master
                        .attribute((STYLE, "next-style-name"))
                        .and_then(master_by_name)
                        .filter(|n| *n != master);
                    let mut parts = margins::Parts::default();
                    {
                        let (name, set) = ("header", &mut parts.header);
                        for (i, suffix) in ["", "-first", "-left"].iter().enumerate() {
                            let source = if i == 1 {
                                master
                            } else {
                                next.unwrap_or(master)
                            };
                            let title = format!("{name}{suffix}");
                            let contents = source
                                .children()
                                .find(|a| a.has_tag_name((STYLE, title.as_str())))
                                .or_else(|| {
                                    if i == 1 && next.is_some() {
                                        master.children().find(|a| a.has_tag_name((STYLE, name)))
                                    } else {
                                        None
                                    }
                                });
                            let Some(node) = contents else {
                                if i == 1 && next.is_some() {
                                    set[i] = Some(Default::default())
                                }
                                continue;
                            };
                            if node.attribute((STYLE, "display")) == Some("false") {
                                continue;
                            }
                            let mut blocks = vec![];
                            for child in node.descendants().filter(Node::is_element) {
                                if !is_para(child) && !child.has_tag_name((TABLE, "table")) {
                                    continue;
                                }
                                if excluded(child)? {
                                    continue;
                                }
                                blocks.push(if is_para(child) {
                                    Block::Para(read_para(child, &styles, &mut budget.bytes)?)
                                } else {
                                    Block::Table(read_table(child, &styles, &mut budget, 1)?)
                                });
                            }
                            set[i] = Some(blocks.into());
                        }
                    }
                    if parts.present() || index != 0 {
                        p.extra.margins = Some(parts.into())
                    }
                }
            }
            let current = n
                .ancestors()
                .filter(|a| a.has_tag_name((TEXT, "section")))
                .find_map(|a| {
                    cols(
                        *styles
                            .nodes
                            .get(&("section", a.attribute((TEXT, "style-name"))?))?,
                    )
                })
                .unwrap_or(page);
            if current != previous {
                p.extra.placement.separator = n
                    .ancestors()
                    .find(|a| a.has_tag_name((TEXT, "section")))
                    .and_then(|a| {
                        styles
                            .nodes
                            .get(&("section", a.attribute((TEXT, "style-name"))?))
                    })
                    .is_some_and(|s| {
                        s.descendants()
                            .any(|n| n.has_tag_name((STYLE, "column-sep")))
                    });
                p.extra.columns = Some(current);
                previous = current
            }
        }
    }
    Ok(result)
}

struct Budget {
    bytes: usize,
    cells: usize,
}
pub(crate) fn is_para(n: Node) -> bool {
    n.has_tag_name((TEXT, "p")) || n.has_tag_name((TEXT, "h"))
}
fn horizontal(n: Node) -> bool {
    let y = |key| n.attribute((SVG, key)).and_then(|s| length(s, 0));
    matches!((y("y1"),y("y2")),(Some(a),Some(b)) if a.abs_diff(b)<=10)
}
fn excluded(n: Node) -> Result<bool> {
    for (i, a) in n.ancestors().skip(1).enumerate() {
        if i > 96 {
            return Err("Excessive ODT nesting.".into());
        }
        if (a.has_tag_name((TEXT, "section")) && a.attribute((TEXT, "display")) == Some("none"))
            || a.has_tag_name((TABLE, "table"))
            || a.has_tag_name((OFFICE, "annotation"))
            || a.has_tag_name((TEXT, "tracked-changes"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
fn read_para<'a>(n: Node<'a, 'a>, styles: &Styles<'a>, left: &mut usize) -> Result<Paragraph> {
    let mut p = Paragraph::default();
    // How deep in a list it is, and the list's style: of the list it is in, the
    // ones around that, or its own.
    let named = n.attribute((TEXT, "style-name")).unwrap_or("");
    let around = || n.ancestors().take_while(|a| !a.has_tag_name((TABLE, "table"))).filter(|a| a.has_tag_name((TEXT, "list")));
    let depth = around().count();
    let mut level = None;
    if depth > 0 {
        p.layout.list_start = n
            .parent_element()
            .filter(|a| a.has_tag_name((TEXT, "list-item")) && a.first_element_child() == Some(n))
            .and_then(|a| a.attribute((TEXT, "start-value")))
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        level = around()
            .find_map(|l| l.attribute((TEXT, "style-name")))
            .or_else(|| styles.list_of(named))
            .and_then(|name| styles.lists.get(name))
            .and_then(|levels| levels[depth.min(10) - 1]);
        p.layout.list = level.map_or(1, |l| l.kind);
    }
    p.layout.align = 1;
    let mut font = Font::default();
    styles.apply("paragraph", "", &mut font, &mut p.layout);
    if !named.is_empty() {
        styles.apply("paragraph", named, &mut font, &mut p.layout);
    }
    if let Some(level) = level.filter(|_| !styles.indented(named)) {
        (p.layout.left, p.layout.first) = (level.left, level.first);
    }

    if n.descendants()
        .any(|d| d.has_tag_name((DRAW, "line")) && horizontal(d))
    {
        p.layout.rule |= 2;
    }
    // Floating text frames have their own coordinate space. Their
    // paragraphs still enter the editable stream in reading order.
    for frame in n.children().filter(|c| c.has_tag_name((DRAW, "frame"))) {
        let Some(body) = frame
            .children()
            .find(|t| t.has_tag_name((DRAW, "text-box")))
        else {
            continue;
        };
        if frame.attribute((TEXT, "anchor-type")) != Some("paragraph")
            || body.descendants().any(|t| t.has_tag_name((TABLE, "table")))
        {
            continue;
        }
        let value = |node: Node, key: &str| {
            crate::layout::attr(node, key)
                .and_then(|v| length(v, 0))
                .unwrap_or(0)
                .clamp(-31000, 31000)
        };
        let x = value(frame, "x");
        let y = value(frame, "y");
        let w = value(frame, "width");
        let h = value(body, "min-height").max(value(frame, "height"));
        if w < 120 || h < 120 {
            continue;
        }
        let mut caption = 0;
        for shape in body
            .descendants()
            .filter(|t| t.has_tag_name((DRAW, "custom-shape")))
        {
            let sw = value(shape, "width");
            let sh = value(shape, "height");
            let ellipse = shape
                .descendants()
                .any(|d| matches!(crate::layout::attr(d, "type"), Some("ellipse" | "circle")));
            let fill = shape
                .attribute((DRAW, "style-name"))
                .and_then(|s| styles.nodes.get(&("graphic", s)))
                .and_then(|s| {
                    s.descendants()
                        .find_map(|d| d.attribute((DRAW, "fill-color")).and_then(color))
                });
            p.extra.placement.drawings.push(crate::layout::Drawing {
                x: x + value(shape, "x"),
                y: y + value(shape, "y"),
                w: sw,
                h: sh,
                ellipse,
                fill: Some(fill.unwrap_or(0x729fcf)),
                outline: Some(0x3465a4),
                ..Default::default()
            });
            caption = caption.max(sh);
        }
        let border = frame
            .attribute((DRAW, "style-name"))
            .and_then(|s| styles.nodes.get(&("graphic", s)))
            .is_some_and(|s| {
                s.descendants()
                    .any(|d| d.attribute((FO, "border")).is_some_and(|v| v != "none"))
            });
        p.extra.placement.drawings.push(crate::layout::Drawing {
            x,
            y: y + caption,
            w,
            h: (h - caption).max(350)
                + if body.descendants().any(|c| c.has_tag_name((DRAW, "image"))) {
                    450
                } else {
                    0
                },
            paragraphs: body.descendants().filter(|t| is_para(*t)).count(),
            outline: border.then_some(0),
            ..Default::default()
        });
    }
    p.extra.images = styles.media.odt(n, &styles.nodes);
    if let Some(note) = n
        .parent()
        .filter(|a| a.has_tag_name((TEXT, "note-body")))
        .and_then(|a| a.parent())
    {
        p.extra.placement.note = true;
        if let Some(citation) = note
            .children()
            .find(|c| c.has_tag_name((TEXT, "note-citation")))
            .and_then(|c| c.text())
        {
            p.runs.push((font.clone(), format!("[{citation}] ")));
        }
    }
    if p.extra.images.len() == 1 {
        if let Some(frame) = n.descendants().find(|d| {
            d.has_tag_name((DRAW, "frame"))
                && d.attribute((DRAW, "transform")).is_some()
                && d.attribute((TEXT, "anchor-type")) == Some("paragraph")
        }) {
            let x = frame
                .attribute((SVG, "x"))
                .and_then(|s| length(s, 0))
                .unwrap_or(0);
            let y = frame
                .attribute((SVG, "y"))
                .and_then(|s| length(s, 0))
                .unwrap_or(0);
            p.extra.placement.offsets.push((x, y));
        }
    }
    let size = font.size;
    inline(n, styles, font, &mut p, left, 0)?;
    if p.runs.is_empty() && size != 240 {
        p.extra.placement.empty_size = size;
    }
    if matches!(p.layout.leading,Leading::Multiple(v) if v>720) {
        p.extra.placement.leading = Some(p.layout.leading);
    }
    Ok(p)
}
/// The lines around a cell; `None` when they are Wordpad++'s own.
fn cell_edges(props: Node) -> Option<crate::layout::Edges> {
    let edges = ["border-top", "border-left", "border-bottom", "border-right"].map(|key| {
        let line = props.attribute((FO, key)).or_else(|| props.attribute((FO, "border")))?;
        let size = line.split_whitespace().find_map(|w| w.strip_suffix("pt").and_then(|n| n.parse::<f64>().ok()).or_else(|| length(w, 0).filter(|_| !w.ends_with('%')).map(|n| n as f64 / 20.)));
        if line.split_whitespace().any(|w| matches!(w, "none" | "hidden")) { return None }
        Some(((size.unwrap_or(0.5) * 8.).round().clamp(2., 96.) as u8, line.split_whitespace().find_map(color).unwrap_or(0)))
    });
    (edges != [Some(crate::layout::GRID); 4]).then_some(edges)
}
fn repeat(n: Node, attr: &str, max: usize) -> Result<usize> {
    n.attribute((TABLE, attr))
        .unwrap_or("1")
        .parse()
        .ok()
        .filter(|n| (1..=max).contains(n))
        .ok_or_else(|| "Invalid or excessive ODT table repetition.".into())
}
/// How deep tables may be nested. Real documents stay well inside this;
/// files nested deeper are refused rather than read at great cost.
const MAX_NESTING: u8 = 8;
fn read_table<'a>(n: Node<'a, 'a>, styles: &Styles<'a>, budget: &mut Budget, depth: u8) -> Result<Table> {
    if depth > MAX_NESTING {
        return Err("Tables can be nested up to eight levels.".into());
    }
    let direct = |c: &Node| {
        !c.ancestors()
            .skip(1)
            .take_while(|a| *a != n)
            .any(|a| a.has_tag_name((TABLE, "table")))
    };
    let mut table = Vec::new();
    for row in n
        .descendants()
        .filter(|a| a.has_tag_name((TABLE, "table-row")))
        .filter(direct)
    {
        let reps = repeat(row, "number-rows-repeated", 10000)?;
        let mut cells = Vec::new();
        for cell in row.children().filter(|c| {
            c.has_tag_name((TABLE, "table-cell")) || c.has_tag_name((TABLE, "covered-table-cell"))
        }) {
            let cols = repeat(cell, "number-columns-repeated", 63)?;
            if cells.len() + cols > 63 {
                return Err("Tables are limited to 63 columns.".into());
            }
            budget.cells = budget
                .cells
                .checked_sub(cols * reps)
                .ok_or("Too many table cells.")?;
            let mut paras = Vec::new();
            let before = budget.bytes;
            for child in cell.descendants().filter(Node::is_element).filter(direct) {
                if child.has_tag_name((TABLE, "table")) {
                    paras.push(crate::layout::nested(read_table(child, styles, budget, depth + 1)?));
                }
                if is_para(child)
                    && !child.ancestors().any(|a| {
                        a.has_tag_name((OFFICE, "annotation"))
                            || a.has_tag_name((TEXT, "note-body"))
                    })
                {
                    paras.push(read_para(child, styles, &mut budget.bytes)?);
                }
            }
            if paras.is_empty() {
                let mut p = Paragraph::default();
                p.layout.align = 1;
                paras.push(p);
            }
            paras[0].extra.placement.span = cell
                .attribute((TABLE, "number-columns-spanned"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 63)
                - 1;
            paras[0].layout.cell_fill = cell
                .attribute((TABLE, "style-name"))
                .and_then(|s| styles.nodes.get(&("table-cell", s)))
                .and_then(|st| {
                    st.children()
                        .find(|n| n.has_tag_name((STYLE, "table-cell-properties")))
                })
                .and_then(|props| props.attribute((FO, "background-color")))
                .and_then(color);
            paras[0].extra.placement.border = cell
                .attribute((TABLE, "style-name"))
                .and_then(|s| styles.nodes.get(&("table-cell", s)))
                .and_then(|st| {
                    st.descendants().find_map(|n| {
                        n.attributes().find_map(|a| {
                            if !a.name().starts_with("border") {
                                return None;
                            }
                            a.value().split_whitespace().find_map(color)
                        })
                    })
                })
                .filter(|&v| v != 0x849abd);
            paras[0].extra.placement.edges = cell
                .attribute((TABLE, "style-name"))
                .and_then(|s| styles.nodes.get(&("table-cell", s)))
                .and_then(|st| st.children().find(|n| n.has_tag_name((STYLE, "table-cell-properties"))))
                .and_then(cell_edges);
            paras[0].extra.placement.no_border = cell
                .attribute((TABLE, "style-name"))
                .and_then(|s| styles.nodes.get(&("table-cell", s)))
                .is_some_and(|st| {
                    st.descendants()
                        .any(|n| n.attribute((FO, "border")) == Some("none"))
                })
                || paras[0].extra.placement.edges == Some([None; 4]);
            paras[0].extra.placement.padding = cell
                .attribute((TABLE, "style-name"))
                .and_then(|s| styles.nodes.get(&("table-cell", s)))
                .and_then(|st| {
                    st.children()
                        .find(|n| n.has_tag_name((STYLE, "table-cell-properties")))
                })
                .and_then(|props| props.attribute((FO, "padding")))
                .and_then(|s| length(s, 0))
                .filter(|&v| v != 86);
            let charge =
                before - budget.bytes + paras.iter().map(|p| 64 + 96 * p.runs.len()).sum::<usize>();
            budget.bytes = budget
                .bytes
                .checked_sub(charge.saturating_mul(reps * cols - 1))
                .ok_or("Expanded ODT table is too large.")?;
            for _ in 1..cols {
                cells.push(paras.clone());
            }
            cells.push(paras);
        }
        if !cells.is_empty() {
            let placement = &mut cells[0][0].extra.placement;
            if let Some(style) = n
                .attribute((TABLE, "style-name"))
                .and_then(|s| styles.nodes.get(&("table", s)))
                .and_then(|s| {
                    s.descendants()
                        .find(|n| n.has_tag_name((STYLE, "table-properties")))
                })
            {
                if style.attribute((STYLE, "rel-width")).is_none() {
                    placement.table_width = style
                        .attribute((STYLE, "width"))
                        .and_then(|v| length(v, 0))
                        .unwrap_or(0);
                    placement.centered_table = style.attribute((TABLE, "align")) == Some("center");
                    if !placement.centered_table && style.attribute((TABLE, "align")) != Some("right") && depth == 1 {
                        placement.table_left = style.attribute((FO, "margin-left")).and_then(|v| length(v, 0)).unwrap_or(0).clamp(-10000, 10000);
                    }
                }
            }
            if row
                .prev_sibling_element()
                .is_some_and(|p| p.has_tag_name((TEXT, "soft-page-break")))
            {
                placement.breaks = vec![0];
            }
            if let Some(props) = row
                .attribute((TABLE, "style-name"))
                .and_then(|s| styles.nodes.get(&("table-row", s)))
                .and_then(|n| {
                    n.children()
                        .find(|c| c.has_tag_name((STYLE, "table-row-properties")))
                })
            {
                placement.exact = props.attribute((STYLE, "row-height")).is_some();
                placement.row_height = props
                    .attribute((STYLE, "row-height"))
                    .or_else(|| props.attribute((STYLE, "min-row-height")))
                    .and_then(|s| length(s, 0))
                    .unwrap_or(0);
            }
            for _ in 1..reps {
                table.push(cells.clone());
            }
            table.push(cells);
        }
    }
    if table.is_empty() {
        return Err("Table contains no cells.".into());
    }
    let mut widths = Vec::new();
    for col in n
        .descendants()
        .filter(|c| c.has_tag_name((TABLE, "table-column")))
        .filter(direct)
    {
        let name = col.attribute((TABLE, "style-name")).unwrap_or("");
        let w = styles
            .nodes
            .get(&("table-column", name))
            .and_then(|s| {
                s.children()
                    .find(|e| e.has_tag_name((STYLE, "table-column-properties")))
            })
            .and_then(|p| {
                p.attribute((STYLE, "column-width"))
                    .and_then(|s| length(s, 0))
                    .or_else(|| {
                        p.attribute((STYLE, "rel-column-width"))?
                            .strip_suffix('*')?
                            .parse()
                            .ok()
                    })
            })
            .unwrap_or(0)
            .clamp(0, 1_000_000) as usize;
        let count = repeat(col, "number-columns-repeated", 63).unwrap_or(64);
        if widths.len() + count > 63 {
            widths.clear();
            break;
        }
        widths.extend(std::iter::repeat_n(w, count));
    }
    table[0][0][0].extra.placement.fixed = !widths.is_empty() && !widths.contains(&0);
    Ok(Table {
        rows: table,
        widths,
    })
}
