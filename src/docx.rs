//! Native WordprocessingML import and export. Both Strict and Transitional input
//! share the same editing model as ODT. No external relationships are fetched.
use crate::{
    files::Result,
    margins,
    odt::{xml, Block, Font, Layout, Leading, Paragraph, TabAlign, TabStop, Text},
};
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    collections::HashMap,
    fmt::Write as _,
    io::{Cursor, Read, Write},
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
/// Office Math, for equations.
const MATH: &[&str] = &[
    "http://schemas.openxmlformats.org/officeDocument/2006/math",
    "http://purl.oclc.org/ooxml/officeDocument/math",
];
const STRICT: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const LIMIT: usize = 64 * 1024 * 1024;

// Each separate run has its own Word numbering instance. Reusing a style
// ID alone would join unrelated lists when the file is opened in Word.
#[derive(Default)]
struct ListWriter {
    runs: Vec<(u16, u16)>,
    active: u16,
}
impl ListWriter {
    fn paragraph(&mut self, layout: &Layout) -> usize {
        if layout.list != 0 && (self.active != layout.list || layout.list_start != 0) {
            self.runs.push((layout.list, layout.list_start.max(1)));
        }
        self.active = layout.list;
        self.runs.len()
    }
}

fn write_para<'a>(
    out: &mut String,
    p: &'a Paragraph,
    pics: &mut Vec<&'a crate::layout::Picture>,
    urls: &mut Vec<&'a str>,
    attachments: &mut Vec<&'a crate::odt::Attachment>,
    lists: &mut ListWriter,
) -> Result<()> {
    let layout = &p.layout;
    out.push_str("<w:p><w:pPr>");
    // pageBreakBefore precedes numPr in CT_PPr.
    if p.extra.page_before {
        out.push_str("<w:pageBreakBefore/>");
    }
    let id = lists.paragraph(layout);
    if layout.list != 0 {
        write!(
            out,
            r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{}"/></w:numPr>"#,
            id
        )
        .unwrap();
    }
    if layout.rule != 0 {
        out.push_str("<w:pBdr>");
        for (bit, edge) in [(1, "top"), (2, "bottom")] {
            if layout.rule & bit != 0 {
                write!(
                    out,
                    r#"<w:{edge} w:val="single" w:sz="6" w:space="1" w:color="000000"/>"#
                )
                .unwrap();
            }
        }
        out.push_str("</w:pBdr>");
    }
    let align = match layout.align {
        2 => "right",
        3 => "center",
        4 => "both",
        _ => "left",
    };
    if !layout.tabs.is_empty() {
        out.push_str("<w:tabs>");
        for tab in &layout.tabs {
            let value = match tab.align {
                TabAlign::Left => "left",
                TabAlign::Right => "right",
                TabAlign::Center => "center",
                TabAlign::Decimal => "decimal",
            };
            write!(out, r#"<w:tab w:val="{value}" w:pos="{}"/>"#, tab.position).unwrap();
        }
        out.push_str("</w:tabs>");
    }
    if layout.before != 0 || layout.after != 0 || layout.leading != Leading::Single {
        write!(
            out,
            r#"<w:spacing w:before="{}" w:after="{}""#,
            layout.before, layout.after
        )
        .unwrap();
        let (line, rule) = match layout.leading {
            Leading::Single => (240, "auto"),
            Leading::Multiple(n) => (n, "auto"),
            Leading::Exact(n) => (n, "exact"),
            Leading::Minimum(n) => (n, "atLeast"),
        };
        write!(out, r#" w:line="{line}" w:lineRule="{rule}"/>"#).unwrap();
    }
    if layout.left != 0 || layout.right != 0 || layout.first != 0 || layout.list != 0 {
        let attr = if layout.first < 0 {
            "hanging"
        } else {
            "firstLine"
        };
        write!(
            out,
            r#"<w:ind w:left="{}" w:right="{}" w:{attr}="{}"/>"#,
            layout.left,
            layout.right,
            layout.first.unsigned_abs()
        )
        .unwrap();
    }
    write!(out, r#"<w:jc w:val="{align}"/></w:pPr>"#).unwrap();
    for pic in &p.extra.images {
        pics.push(pic);
        let id = pics.len();
        let side = if pic.right { "right" } else { "left" };
        let x = pic.width * 635;
        let y = pic.height * 635;
        let offset = pic.y * 635;
        write!(out,r#"<w:r><w:drawing><wp:anchor distT="0" distB="63500" distL="63500" distR="63500" simplePos="0" relativeHeight="{id}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="0"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:align>{side}</wp:align></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>{offset}</wp:posOffset></wp:positionV><wp:extent cx="{x}" cy="{y}"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="{id}" name="Image {id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Picture {id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="img{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{x}" cy="{y}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#).unwrap();
    }
    for (font, s) in &p.runs {
        if let Some(object) = &font.attachment {
            attachments.push(object);
            let id = attachments.len();
            let class = xml(&object.class);
            let title = xml(s.trim_start_matches('[').trim_end_matches(']'));
            let shape = 1024 + id;
            write!(out,r##"<w:r><w:object xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" w:dxaOrig="360" w:dyaOrig="360"><v:shape id="_x0000_i{shape}" type="#_x0000_t75" style="width:18pt;height:18pt" o:ole=""><v:imagedata r:id="oleIcon" o:title="{title}"/></v:shape><o:OLEObject Type="Embed" ProgID="{class}" ShapeID="_x0000_i{shape}" DrawAspect="Icon" ObjectID="_{shape}" r:id="ole{id}"/></w:object></w:r>"##).unwrap();
        }
        if let Some(url) = &font.link {
            urls.push(url);
            write!(out, r#"<w:hyperlink r:id="url{}">"#, urls.len()).unwrap();
        }
        let face = xml(&font.face);
        let sz = ((font.size + 5) / 10).clamp(2, 1638);
        write!(out,r#"<w:r><w:rPr><w:rFonts w:ascii="{face}" w:hAnsi="{face}" w:eastAsia="{face}" w:cs="{face}"/>"#).unwrap();
        for (bit, tag) in [(1, "b"), (1, "bCs"), (2, "i"), (2, "iCs"), (8, "strike")] {
            if font.effects & bit != 0 {
                write!(out, "<w:{tag}/>").unwrap();
            }
        }
        if let Some(c) = font.color {
            write!(out, r#"<w:color w:val="{c:06X}"/>"#).unwrap();
        }
        write!(out, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>"#).unwrap();
        if font.effects & 4 != 0 {
            out.push_str(r#"<w:u w:val="single"/>"#);
        }
        if let Some(bg) = font.back {
            write!(out, r#"<w:shd w:val="clear" w:fill="{bg:06X}"/>"#).unwrap();
        }
        if font.effects & crate::edit::SUBSCRIPT != 0 {
            out.push_str(r#"<w:vertAlign w:val="subscript"/>"#);
        }
        if font.effects & crate::edit::SUPERSCRIPT != 0 {
            out.push_str(r#"<w:vertAlign w:val="superscript"/>"#);
        }
        out.push_str("</w:rPr>");
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if matches!(
                c,
                '\t' | '\n' | '\r' | '\u{b}' | '\u{2028}' | margins::PAGE | margins::TOTAL
            ) {
                if i > start {
                    write!(
                        out,
                        r#"<w:t xml:space="preserve">{}</w:t>"#,
                        xml(&s[start..i])
                    )
                    .unwrap();
                }
                if matches!(c, margins::PAGE | margins::TOTAL) {
                    let name = if c == margins::PAGE {
                        "PAGE"
                    } else {
                        "NUMPAGES"
                    };
                    write!(out,r#"<w:fldChar w:fldCharType="begin"/><w:instrText xml:space="preserve"> {name} </w:instrText><w:fldChar w:fldCharType="separate"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/>"#).unwrap();
                } else {
                    out.push_str(if c == '\t' { "<w:tab/>" } else { "<w:br/>" });
                }
                start = i + c.len_utf8();
            } else if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') {
                return Err("Invalid control character in DOCX text.".into());
            }
        }
        if start < s.len() {
            write!(
                out,
                r#"<w:t xml:space="preserve">{}</w:t>"#,
                xml(&s[start..])
            )
            .unwrap();
        }
        out.push_str("</w:r>");
        if font.link.is_some() {
            out.push_str("</w:hyperlink>");
        }
        if out.len() > LIMIT {
            return Err("DOCX document exceeds 64 MiB.".into());
        }
    }
    out.push_str("</w:p>");
    Ok(())
}

fn write_table<'a>(
    body: &mut String,
    table: &'a crate::odt::Table,
    total: usize,
    pics: &mut Vec<&'a crate::layout::Picture>,
    urls: &mut Vec<&'a str>,
    attachments: &mut Vec<&'a crate::odt::Attachment>,
    lists: &mut ListWriter,
) -> Result<()> {
    lists.active = 0;
    let rows = &table.rows;
    let count = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let widths = table.columns(count, total);
    write!(
        body,
        r#"<w:tbl><w:tblPr><w:tblW w:w="{total}" w:type="dxa"/><w:tblBorders>"#
    )
    .unwrap();
    for edge in ["top", "left", "bottom", "right", "insideH", "insideV"] {
        write!(
            body,
            r#"<w:{edge} w:val="single" w:sz="6" w:color="849ABD"/>"#
        )
        .unwrap();
    }
    body.push_str("</w:tblBorders></w:tblPr><w:tblGrid>");
    for width in &widths {
        write!(body, r#"<w:gridCol w:w="{width}"/>"#).unwrap();
    }
    body.push_str("</w:tblGrid>");
    for row in rows {
        body.push_str("<w:tr>");
        for (cell, width) in row.iter().zip(&widths) {
            lists.active = 0;
            write!(body, r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>"#).unwrap();
            if let Some(fill) = cell.first().and_then(|p| p.layout.cell_fill) {
                write!(body, r#"<w:shd w:val="clear" w:fill="{fill:06X}"/>"#).unwrap();
            }
            body.push_str("</w:tcPr>");
            for p in cell {
                if let Some(sub) = &p.extra.nested {
                    write_table(
                        body,
                        sub,
                        (*width).saturating_sub(200).max(100),
                        pics,
                        urls,
                        attachments,
                        lists,
                    )?;
                } else {
                    write_para(body, p, pics, urls, attachments, lists)?;
                }
            }
            if cell.is_empty() || cell.last().is_some_and(|p| p.extra.nested.is_some()) {
                body.push_str("<w:p/>");
            }
            body.push_str("</w:tc>");
        }
        body.push_str("</w:tr>");
    }

    lists.active = 0;
    body.push_str("</w:tbl>");
    Ok(())
}

pub fn encode(doc: &Text) -> Result<Vec<u8>> {
    let mut body = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><w:document xmlns:w="{W}" xmlns:r="{REL}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>"#
    );
    let mut pics = Vec::new();
    let mut urls = vec![];
    let mut attachments = Vec::new();
    let mut lists = ListWriter::default();
    let mut section = crate::layout::Columns::default();
    let mut extra_files = Vec::<(String, String)>::new();
    let mut overrides = String::new();
    let mut rels_extra = String::new();
    let mut refs = String::new();
    let mut flags = String::new();
    let mut first = false;
    let mut even = false;
    let mut serial = 0;
    let mut paper = crate::layout::Paper::default();
    let sect = |paper: crate::layout::Paper,
                c: crate::layout::Columns,
                refs: &str,
                flags: &str,
                first: bool| {
        let title = if first { "<w:titlePg/>" } else { "" };
        format!(
            r#"<w:sectPr>{refs}<w:type w:val="continuous"/><w:pgSz w:w="{}" w:h="{}"/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="720" w:gutter="0"/>{flags}<w:cols w:num="{}" w:space="{}"/>{title}</w:sectPr>"#,
            paper.width,
            paper.height,
            paper.top,
            paper.right,
            paper.bottom,
            paper.left,
            c.count,
            c.gap
        )
    };
    for (i, block) in doc.iter().enumerate() {
        let running = crate::layout::head(block).and_then(|p| p.extra.margins.as_deref());
        let c = crate::layout::head(block)
            .and_then(|p| p.extra.columns)
            .unwrap_or(section);
        let next = crate::layout::head(block)
            .and_then(|p| p.extra.placement.paper)
            .unwrap_or(paper);
        if i > 0 && (running.is_some() || c != section || next != paper) {
            if body.ends_with("</w:p>") {
                if let Some(idx) = body.rfind("</w:pPr>") {
                    body.insert_str(idx, &sect(paper, section, &refs, &flags, first));
                }
            } else {
                write!(
                    body,
                    "<w:p><w:pPr>{}</w:pPr></w:p>",
                    sect(paper, section, &refs, &flags, first)
                )
                .unwrap();
            }
        }
        paper = next;
        section = c;
        if let Some(parts) = running {
            refs.clear();
            flags.clear();
            if let Some(n) = parts.start {
                write!(flags, r#"<w:pgNumType w:start="{n}"/>"#).unwrap();
            }
            first = parts.header[1].is_some();
            even |= parts.header[2].is_some();
            {
                let (kind, root, variants) = ("header", "hdr", &parts.header);
                for (variant, part) in ["default", "first", "even"].iter().zip(variants) {
                    let Some(part) = part else { continue };
                    serial += 1;
                    let file = format!("{kind}{serial}.xml");
                    write!(
                        refs,
                        r#"<w:{kind}Reference w:type="{variant}" r:id="margin{serial}"/>"#
                    )
                    .unwrap();
                    write!(
                        rels_extra,
                        r#"<Relationship Id="margin{serial}" Type="{REL}/{kind}" Target="{file}"/>"#
                    )
                    .unwrap();
                    write!(overrides,r#"<Override PartName="/word/{file}" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{kind}+xml"/>"#).unwrap();
                    let mut xml = format!(
                        r#"<w:{root} xmlns:w="{W}" xmlns:r="{REL}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">"#
                    );
                    let (pic_start, url_start) = (pics.len(), urls.len());

                    lists.active = 0;
                    for b in part.iter() {
                        match b {
                            Block::Para(p) => write_para(
                                &mut xml,
                                p,
                                &mut pics,
                                &mut urls,
                                &mut attachments,
                                &mut lists,
                            )?,
                            Block::Table(t) => write_table(
                                &mut xml,
                                t,
                                9000,
                                &mut pics,
                                &mut urls,
                                &mut attachments,
                                &mut lists,
                            )?,
                        }
                    }
                    lists.active = 0;
                    if part.is_empty() {
                        xml.push_str("<w:p/>");
                    }
                    write!(xml, "</w:{root}>").unwrap();
                    extra_files.push((format!("word/{file}"), xml));
                    if pics.len() > pic_start || urls.len() > url_start {
                        let mut rel = format!(r#"<Relationships xmlns="{PKG}">"#);
                        for i in pic_start..pics.len() {
                            let id = i + 1;
                            write!(rel,r#"<Relationship Id="img{id}" Type="{REL}/image" Target="media/image{id}.{}"/>"#,pics[i].ext()).unwrap();
                        }
                        for i in url_start..urls.len() {
                            write!(rel,r#"<Relationship Id="url{}" Type="{REL}/hyperlink" Target="{}" TargetMode="External"/>"#,i+1,crate::odt::xml(urls[i])).unwrap();
                        }
                        rel.push_str("</Relationships>");
                        extra_files.push((format!("word/_rels/{file}.rels"), rel));
                    }
                }
            }
        }
        match block {
            Block::Para(p) => write_para(
                &mut body,
                p,
                &mut pics,
                &mut urls,
                &mut attachments,
                &mut lists,
            )?,
            Block::Table(t) => write_table(
                &mut body,
                t,
                (9000usize.saturating_sub((section.count - 1) * section.gap as usize)
                    / section.count)
                    .max(300),
                &mut pics,
                &mut urls,
                &mut attachments,
                &mut lists,
            )?,
        }
    }
    if !matches!(doc.last(), Some(Block::Para(_))) {
        body.push_str("<w:p/>");
    }
    body.push_str(&sect(paper, section, &refs, &flags, first));
    body.push_str("</w:body></w:document>");
    if body.len() > LIMIT {
        return Err("DOCX document exceeds 64 MiB.".into());
    }
    if even {
        overrides.push_str(r#"<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>"#);
        write!(
            rels_extra,
            r#"<Relationship Id="settings" Type="{REL}/settings" Target="settings.xml"/>"#
        )
        .unwrap();
        extra_files.push((
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{W}"><w:evenAndOddHeaders/></w:settings>"#),
        ));
    }
    if !attachments.is_empty() {
        rels_extra.push_str(&format!(
            r#"<Relationship Id="oleIcon" Type="{REL}/image" Target="media/file.png"/>"#
        ));
        for id in 1..=attachments.len() {
            write!(overrides,r#"<Override PartName="/word/embeddings/oleObject{id}.bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/>"#).unwrap();
            write!(rels_extra,r#"<Relationship Id="ole{id}" Type="{REL}/oleObject" Target="embeddings/oleObject{id}.bin"/>"#).unwrap();
        }
    }
    let types = format!(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpg" ContentType="image/jpeg"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>
{overrides}</Types>"#
    );
    let root = format!(
        r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/></Relationships>"#
    );
    let mut links = rels_extra;
    for (n, url) in urls.iter().enumerate() {
        write!(links,r#"<Relationship Id="url{}" Type="{REL}/hyperlink" Target="{}" TargetMode="External"/>"#,n+1,xml(url)).unwrap();
    }
    for (i, p) in pics.iter().enumerate() {
        let id = i + 1;
        write!(
            links,
            r#"<Relationship Id="img{id}" Type="{REL}/image" Target="media/image{id}.{}"/>"#,
            p.ext()
        )
        .unwrap();
    }
    let rels = format!(
        r#"<Relationships xmlns="{PKG}"><Relationship Id="rId1" Type="{REL}/numbering" Target="numbering.xml"/>{links}</Relationships>"#
    );
    let mut numbering = format!(r#"<w:numbering xmlns:w="{W}">"#);
    for (i, kind) in NUMBER_STYLES.iter().enumerate() {
        let text = if i == 0 { "•" } else { "%1." };
        write!(numbering,r#"<w:abstractNum w:abstractNumId="{i}"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="{kind}"/><w:lvlText w:val="{text}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="360" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum>"#).unwrap();
    }
    for (index, (style, start)) in lists.runs.into_iter().enumerate() {
        write!(numbering,r#"<w:num w:numId="{}"><w:abstractNumId w:val="{}"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="{start}"/></w:lvlOverride></w:num>"#,index+1,style-1).unwrap();
    }
    numbering.push_str("</w:numbering>");
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("[Content_Types].xml", &types),
        ("_rels/.rels", &root),
        ("word/document.xml", &body),
        ("word/_rels/document.xml.rels", &rels),
        ("word/numbering.xml", &numbering),
    ] {
        zip.start_file(name, SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        zip.write_all(data.as_bytes()).map_err(|e| e.to_string())?;
    }
    for (name, xml) in extra_files {
        zip.start_file(name, SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        zip.write_all(xml.as_bytes()).map_err(|e| e.to_string())?;
    }
    for (i, p) in pics.iter().enumerate() {
        zip.start_file(
            format!("word/media/image{}.{}", i + 1, p.ext()),
            SimpleFileOptions::default(),
        )
        .map_err(|e| e.to_string())?;
        zip.write_all(&p.data).map_err(|e| e.to_string())?;
    }
    if !attachments.is_empty() {
        zip.start_file("word/media/file.png", SimpleFileOptions::default())
            .map_err(|e| e.to_string())?;
        zip.write_all(crate::odt::attachment_icon())
            .map_err(|e| e.to_string())?;
        for (i, obj) in attachments.iter().enumerate() {
            zip.start_file(
                format!("word/embeddings/oleObject{}.bin", i + 1),
                SimpleFileOptions::default(),
            )
            .map_err(|e| e.to_string())?;
            zip.write_all(&obj.data).map_err(|e| e.to_string())?;
        }
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}

/// An Office Math element's name, or "" for any other element.
fn math_tag<'a>(n: Node<'a, '_>) -> &'a str {
    match n.tag_name().namespace() {
        Some(ns) if MATH.contains(&ns) => n.tag_name().name(),
        _ => "",
    }
}
/// An equation as a line of text: x², a/b, √x, ∑ with its limits. Wordpad
/// has no equation editor, so this keeps what an equation says.
fn linear_math(n: Node) -> String {
    let part = |name: &str| n.children().find(|c| math_tag(*c) == name).map(linear_math).unwrap_or_default();
    let prop = |props: &str, name: &str| {
        n.children()
            .find(|c| math_tag(*c) == props)
            .and_then(|p| p.children().find(|c| math_tag(*c) == name))
            .and_then(|c| c.attributes().find(|a| a.name() == "val").map(|a| a.value().to_owned()))
    };
    // Grouped when more than one character, so "a+b/c" reads right.
    let group = |s: String| if s.chars().count() > 1 { format!("({s})") } else { s };
    let script = |s: &str, sup: bool| {
        let map = |c: char| {
            let (from, to) = if sup {
                ("0123456789+-=()n", "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿ")
            } else {
                ("0123456789+-=()", "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎")
            };
            from.chars().position(|f| f == c).and_then(|i| to.chars().nth(i))
        };
        match s.chars().map(map).collect::<Option<String>>() {
            Some(small) if !s.is_empty() => small,
            _ if s.is_empty() => String::new(),
            _ => format!("{}{}", if sup { "^" } else { "_" }, group(s.to_owned())),
        }
    };
    match math_tag(n) {
        "t" => n.text().unwrap_or_default().to_owned(),
        "sSup" => format!("{}{}", part("e"), script(&part("sup"), true)),
        "sSub" => format!("{}{}", part("e"), script(&part("sub"), false)),
        "sSubSup" => format!("{}{}{}", part("e"), script(&part("sub"), false), script(&part("sup"), true)),
        "f" => format!("{}/{}", group(part("num")), group(part("den"))),
        "rad" => {
            let degree = part("deg");
            let sign = match degree.as_str() {
                "" | "2" => "√",
                "3" => "∛",
                "4" => "∜",
                _ => "√",
            };
            let lead = if matches!(degree.as_str(), "" | "2" | "3" | "4") { String::new() } else { script(&degree, true) };
            format!("{lead}{sign}{}", group(part("e")))
        }
        "nary" => {
            let sign = prop("naryPr", "chr").unwrap_or_else(|| "∫".into());
            format!("{sign}{}{} {}", script(&part("sub"), false), script(&part("sup"), true), part("e"))
        }
        "d" => {
            let open = prop("dPr", "begChr").unwrap_or_else(|| "(".into());
            let close = prop("dPr", "endChr").unwrap_or_else(|| ")".into());
            let sep = prop("dPr", "sepChr").unwrap_or_else(|| "|".into());
            let inside: Vec<String> = n.children().filter(|c| math_tag(*c) == "e").map(linear_math).collect();
            format!("{open}{}{close}", inside.join(&sep))
        }
        "acc" => format!("{}{}", part("e"), prop("accPr", "chr").unwrap_or_else(|| "\u{302}".into())),
        "bar" => format!("{}\u{305}", part("e")),
        "func" => format!("{} {}", part("fName"), part("e")),
        "limLow" => format!("{}{}", part("e"), script(&part("lim"), false)),
        "limUpp" => format!("{}{}", part("e"), script(&part("lim"), true)),
        // Properties hold no text.
        name if name.ends_with("Pr") => String::new(),
        _ => n.children().map(linear_math).collect(),
    }
}
fn word(n: Node) -> bool {
    matches!(n.tag_name().namespace(), Some(W | STRICT))
}
pub(crate) fn tag<'a>(n: Node<'a, '_>) -> &'a str {
    if word(n) {
        n.tag_name().name()
    } else {
        ""
    }
}
fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attribute((W, name))
        .or_else(|| n.attribute((STRICT, name)))
}
// Content controls and custom XML can wrap rows and cells. Stop at the
// nearest containing table or row so nested tables are not read twice.
fn members<'a, 'i>(parent: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    parent.descendants().filter(move |n| {
        tag(*n) == name
            && n.ancestors()
                .skip(1)
                .take_while(|a| *a != parent)
                .all(|a| !matches!(tag(a), "tbl" | "tr" | "tc" | "del" | "moveFrom"))
    })
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| tag(*c) == name)
}
fn val<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(n, name).and_then(|c| attr(c, "val"))
}
fn color(s: &str) -> Option<u32> {
    Some(match s {
        "black" => 0,
        "blue" => 0x0000ff,
        "cyan" => 0xffff,
        "green" => 0xff00,
        "magenta" => 0xff00ff,
        "red" => 0xff0000,
        "yellow" => 0xffff00,
        "white" => 0xffffff,
        "darkBlue" => 0x80,
        "darkCyan" => 0x8080,
        "darkGreen" => 0x8000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xc0c0c0,
        s if s.len() == 6 => u32::from_str_radix(s, 16).ok()?,
        _ => return None,
    })
}
const NUMBER_STYLES: [&str; 6] = [
    "bullet",
    "decimal",
    "lowerLetter",
    "upperLetter",
    "lowerRoman",
    "upperRoman",
];
fn run_props(node: Node, f: &mut Font) {
    if let Some(v) = val(node, "vertAlign") {
        f.effects &= !(crate::edit::SUBSCRIPT | crate::edit::SUPERSCRIPT);
        f.effects |= match v {
            "superscript" => crate::edit::SUPERSCRIPT,
            "subscript" => crate::edit::SUBSCRIPT,
            _ => 0,
        };
    }
    for c in node.children() {
        let v = attr(c, "val").unwrap_or("1");
        match tag(c) {
            "rFonts" => {
                if let Some(s) = attr(c, "ascii")
                    .or_else(|| attr(c, "hAnsi"))
                    .or_else(|| attr(c, "eastAsia"))
                {
                    f.face = s.chars().take(31).collect();
                }
            }
            "b" | "i" | "u" | "strike" | "dstrike" => {
                let bit = match tag(c) {
                    "b" => 1,
                    "i" => 2,
                    "u" => 4,
                    _ => 8,
                };
                if matches!(v, "0" | "false" | "off" | "none") {
                    f.effects &= !bit;
                } else {
                    f.effects |= bit;
                }
            }
            "sz" => {
                if let Ok(size) = v.parse::<i32>() {
                    f.size = size.clamp(2, 1638) * 10;
                }
            }
            "color" => f.color = color(v),
            "highlight" => f.back = color(v),
            "shd" => {
                if let Some(s) = attr(c, "fill") {
                    f.back = color(s);
                }
            }
            _ => {}
        }
    }
}
fn para_props(node: Node, l: &mut Layout) {
    if let Some(a) = val(node, "jc") {
        l.align = match a {
            "right" | "end" => 2,
            "center" => 3,
            "both" | "distribute" => 4,
            _ => 1,
        };
    }
    if let Some(num) = child(node, "numPr") {
        if let Some(id) = val(num, "numId") {
            l.list = if id == "0" { 0 } else { l.list.max(1) };
        }
    }
    let number = |node: Node, key: &str| {
        attr(node, key)
            .and_then(|s| s.parse::<i32>().ok())
            .map(|n| n.clamp(-30000, 30000))
    };
    if let Some(tabs) = child(node, "tabs") {
        for t in tabs.children().filter(|c| tag(*c) == "tab") {
            let Some(position) = number(t, "pos").filter(|&n| n > 0) else {
                continue;
            };
            l.tabs.retain(|tab| tab.position != position);
            let align = match attr(t, "val") {
                Some("center") => TabAlign::Center,
                Some("right" | "end") => TabAlign::Right,
                Some("decimal") => TabAlign::Decimal,
                Some("left" | "start") => TabAlign::Left,
                _ => continue,
            };
            if l.tabs.len() < 32 {
                l.tabs.push(TabStop { position, align });
            }
        }
        l.tabs.sort_by_key(|t| t.position);
    }
    if let Some(ind) = child(node, "ind") {
        if let Some(v) = number(ind, "left").or_else(|| number(ind, "start")) {
            l.left = v;
        }
        if let Some(v) = number(ind, "right").or_else(|| number(ind, "end")) {
            l.right = v;
        }
        if let Some(v) = number(ind, "hanging") {
            l.first = -v;
        } else if let Some(v) = number(ind, "firstLine") {
            l.first = v;
        }
    }
    if let Some(sp) = child(node, "spacing") {
        if let Some(v) = number(sp, "before") {
            l.before = v.max(0);
        }
        if let Some(v) = number(sp, "after") {
            l.after = v.max(0);
        }
        if let Some(v) = number(sp, "line") {
            l.leading = match attr(sp, "lineRule") {
                Some("exact") => Leading::Exact(v.max(1)),
                Some("atLeast") => Leading::Minimum(v.max(1)),
                _ if v == 240 => Leading::Single,
                _ => Leading::Multiple(v.clamp(12, 2400)),
            };
        }
    }
    if let Some(borders) = child(node, "pBdr") {
        for (edge, bit) in [("top", 1), ("bottom", 2)] {
            if let Some(v) = val(borders, edge) {
                if matches!(v, "nil" | "none") {
                    l.rule &= !bit;
                } else {
                    l.rule |= bit;
                }
            }
        }
    }
}

// Word identifies a list by its instance, not its marker format. Preserve
// counters across ordinary paragraphs and tables, even for interleaved lists.
#[derive(Clone, Copy, Default)]
struct Level {
    style: u16,
    start: u16,
    indent: Option<(i32, i32)>,
}
impl Level {
    fn apply(&mut self, node: Node) {
        if let Some(kind) = val(node, "numFmt") {
            self.style = NUMBER_STYLES.iter().position(|s| *s == kind).unwrap_or(0) as u16 + 1;
        }
        if let Some(start) = val(node, "start").and_then(|s| s.parse().ok()) {
            self.start = start;
        }
        if let Some(props) = child(node, "pPr").filter(|p| child(*p, "ind").is_some()) {
            let mut layout = Layout::default();
            para_props(props, &mut layout);
            self.indent = Some((layout.left, layout.first));
        }
    }
}
fn level_index(n: Node) -> usize {
    attr(n, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0)
}
fn numbering(root: Node) -> HashMap<u32, [Level; 9]> {
    let mut definitions = HashMap::new();
    for n in root.children().filter(|n| tag(*n) == "abstractNum") {
        let Some(id) = attr(n, "abstractNumId") else {
            continue;
        };
        let mut levels = [Level::default(); 9];
        for lvl in n.children().filter(|c| tag(*c) == "lvl") {
            if let Some(level) = levels.get_mut(level_index(lvl)) {
                level.apply(lvl)
            }
        }
        definitions.insert(id, levels);
    }
    let mut lists = HashMap::new();
    for n in root.children().filter(|n| tag(*n) == "num") {
        let Some(id) = attr(n, "numId").and_then(|s| s.parse().ok()) else {
            continue;
        };
        let Some(mut levels) = val(n, "abstractNumId")
            .and_then(|s| definitions.get(s))
            .copied()
        else {
            continue;
        };
        for ov in n.children().filter(|c| tag(*c) == "lvlOverride") {
            let Some(level) = levels.get_mut(level_index(ov)) else {
                continue;
            };
            if let Some(lvl) = child(ov, "lvl") {
                level.apply(lvl)
            }
            if let Some(start) = val(ov, "startOverride").and_then(|s| s.parse().ok()) {
                level.start = start
            }
        }
        lists.insert(id, levels);
    }
    lists
}

#[derive(Default)]
struct Counters {
    values: HashMap<u32, [u16; 9]>,
    previous: Option<(u32, usize)>,
}
impl Counters {
    fn apply(&mut self, lists: &HashMap<u32, [Level; 9]>, key: (u32, usize), layout: &mut Layout) {
        let (id, depth) = key;
        let Some(level) = lists
            .get(&id)
            .and_then(|levels| levels.get(depth))
            .filter(|_| id != 0)
        else {
            self.previous = None;
            return;
        };
        layout.list = level.style.max(1);
        if let Some((left, first)) = level.indent {
            layout.left = left;
            layout.first = first;
        }
        let counts = self.values.entry(id).or_default();
        counts[depth + 1..].fill(0);
        let value = &mut counts[depth];
        *value = if *value == 0 {
            level.start.max(1)
        } else {
            value.saturating_add(1)
        };
        // Consecutive items stay a single editable Rich Edit list.
        if layout.list >= 2 && self.previous != Some(key) && (*value > 1 || self.previous.is_some())
        {
            layout.list_start = *value;
        }
        self.previous = Some(key);
    }
}

fn list_key(pr: Node, mut key: (u32, usize)) -> (u32, usize) {
    if let Some(num) = child(pr, "numPr") {
        if let Some(id) = val(num, "numId").and_then(|v| v.parse().ok()) {
            key.0 = id
        }
        if let Some(depth) = val(num, "ilvl").and_then(|v| v.parse().ok()) {
            key.1 = depth
        }
    }
    key
}

struct Styles<'a> {
    lists: HashMap<u32, [Level; 9]>,
    map: HashMap<&'a str, Node<'a, 'a>>,
    default: Option<&'a str>,
    font: Font,
    layout: Layout,
}
impl<'a> Styles<'a> {
    fn new(doc: &'a Document<'a>) -> Self {
        let mut styles = Self {
            lists: HashMap::new(),
            map: HashMap::new(),
            default: None,
            font: Font::default(),
            layout: Layout {
                align: 1,
                ..Default::default()
            },
        };
        for n in doc.root_element().children() {
            match tag(n) {
                "docDefaults" => {
                    for p in n.descendants() {
                        match tag(p) {
                            "rPr" => run_props(p, &mut styles.font),
                            "pPr" => para_props(p, &mut styles.layout),
                            _ => {}
                        }
                    }
                }
                "style" => {
                    if let Some(id) = attr(n, "styleId") {
                        if attr(n, "type") == Some("paragraph")
                            && matches!(attr(n, "default"), Some("1" | "true"))
                        {
                            styles.default = Some(id);
                        }
                        styles.map.insert(id, n);
                    }
                }
                _ => {}
            }
        }
        styles
    }
    fn apply(
        &self,
        id: Option<&str>,
        font: &mut Font,
        mut layout: Option<&mut Layout>,
    ) -> (u32, usize) {
        let mut key = (0, 0);
        let mut chain = vec![];
        let mut current = id;
        while let Some(style) = current.and_then(|s| self.map.get(s)).copied() {
            if chain.len() == 32 || chain.contains(&style) {
                break;
            }
            chain.push(style);
            current = val(style, "basedOn");
        }
        for n in chain.into_iter().rev() {
            if let Some(p) = child(n, "pPr") {
                if let Some(l) = layout.as_deref_mut() {
                    para_props(p, l);
                    key = list_key(p, key);
                }
            }
            if let Some(r) = child(n, "rPr") {
                run_props(r, font);
            }
        }
        key
    }
    fn paragraph(&self, n: Node, media: &crate::layout::Media, counts: &mut Counters) -> Paragraph {
        let mut font = self.font.clone();
        let mut p = Paragraph {
            extra: Default::default(),
            layout: self.layout.clone(),
            runs: vec![],
        };
        p.extra.images = media.word(n);
        if !p.extra.images.is_empty() && n.ancestors().any(|a| tag(a) == "tc") {
            for a in n.descendants().filter(|n| {
                n.tag_name().name() == "anchor"
                    && n.children().any(|v| v.tag_name().name() == "wrapNone")
            }) {
                let mut coords = a
                    .descendants()
                    .filter(|v| v.tag_name().name() == "posOffset")
                    .filter_map(|v| v.text()?.parse::<i32>().ok())
                    .map(|v| v / 635);
                if let (Some(x), Some(y)) = (coords.next(), coords.next()) {
                    p.extra.placement.offsets.push((x, y));
                }
            }
        }
        let props = child(n, "pPr");
        p.extra.placement.inline = p.extra.images.len() == 1
            && n.descendants().any(|x| x.tag_name().name() == "inline")
            && n.ancestors().all(|a| tag(a) != "tc");
        p.extra.placement.tracking = props
            .and_then(|v| child(v, "rPr"))
            .and_then(|v| val(v, "spacing"))
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0)
            .clamp(-60, 240);
        let mut key = self.apply(
            props.and_then(|node| val(node, "pStyle")).or(self.default),
            &mut font,
            Some(&mut p.layout),
        );
        if let Some(pr) = props {
            key = list_key(pr, key);
        }
        counts.apply(&self.lists, key, &mut p.layout);
        if let Some(node) = props {
            para_props(node, &mut p.layout);
        }
        p.extra.placement.word_spacing = p.layout.before > 0;
        let mut mark = font.clone();
        if let Some(pr) = props.and_then(|v| child(v, "rPr")) {
            run_props(pr, &mut mark);
        }
        let margin = tag(n.document().root_element()) == "hdr";
        let mut instruction = String::new();
        let mut cached = false;
        for run in n
            .descendants()
            .filter(|r| tag(*r) == "r" || margin && tag(*r) == "fldSimple" || math_tag(*r) == "oMath")
        {
            if run
                .ancestors()
                .skip(1)
                .take_while(|a| *a != n)
                // Ruby's reading ("rt") is left out: its base text is the word.
                .any(|a| matches!(tag(a), "del" | "moveFrom" | "p" | "drawing" | "pict" | "rt") || math_tag(a) == "oMath")
            {
                continue;
            }
            // An equation reads as a line of italic math text.
            if math_tag(run) == "oMath" {
                let line = linear_math(run);
                if !line.is_empty() {
                    let mut f = font.clone();
                    f.face = "Cambria Math".into();
                    f.effects |= 2;
                    p.runs.push((f, line));
                }
                continue;
            }
            if tag(run) == "fldSimple" {
                if !run.descendants().any(|c| tag(c) == "r") {
                    if let Some(field) = attr(run, "instr").and_then(margins::field) {
                        p.runs.push((font.clone(), field.to_string()));
                    }
                }
                continue;
            }
            let mut f = font.clone();
            if let Some(rpr) = child(run, "rPr") {
                self.apply(val(rpr, "rStyle"), &mut f, None);
                run_props(rpr, &mut f);
            }
            if child(run, "rPr")
                .is_some_and(|pr| child(pr, "rtl").is_some() || child(pr, "cs").is_some())
            {
                let mut chain = vec![];
                let mut id = props.and_then(|pr| val(pr, "pStyle")).or(self.default);
                while let Some(style) = id.and_then(|k| self.map.get(k)).copied() {
                    if chain.len() >= 32 {
                        break;
                    }
                    chain.push(style);
                    id = val(style, "basedOn");
                }
                for pr in chain
                    .into_iter()
                    .rev()
                    .filter_map(|s| child(s, "rPr"))
                    .chain(child(run, "rPr"))
                {
                    if let Some(size) = val(pr, "szCs").and_then(|v| v.parse::<i32>().ok()) {
                        f.size = size.clamp(2, 1638) * 10;
                    }
                    if let Some(face) = child(pr, "rFonts").and_then(|n| attr(n, "cs")) {
                        f.face = face.chars().take(31).collect();
                    }
                    for (key, mask) in [("bCs", 1), ("iCs", 2)] {
                        if let Some(n) = child(pr, key) {
                            if matches!(attr(n, "val"), Some("0" | "false")) {
                                f.effects &= !mask
                            } else {
                                f.effects |= mask
                            }
                        }
                    }
                }
            }
            f.link = run
                .ancestors()
                .find(|a| tag(*a) == "hyperlink")
                .and_then(|a| crate::layout::attr(a, "id"))
                .and_then(|id| media.urls.get(id))
                .cloned();
            let mut text = String::new();
            if margin {
                if let Some(simple) = run.ancestors().find(|a| tag(*a) == "fldSimple") {
                    if let Some(token) = attr(simple, "instr").and_then(margins::field) {
                        if simple.descendants().find(|a| tag(*a) == "r") == Some(run) {
                            p.runs.push((f, token.to_string()));
                        }
                        continue;
                    }
                }
            }
            for c in run.children() {
                if margin {
                    match tag(c) {
                        "fldChar" => {
                            match attr(c, "fldCharType") {
                                Some("begin") => {
                                    cached = false;
                                    instruction.clear();
                                }
                                Some("separate" | "end") => {
                                    if !cached {
                                        if let Some(token) = margins::field(&instruction) {
                                            text.push(token);
                                            cached = true;
                                        }
                                    }
                                    if attr(c, "fldCharType") == Some("end") {
                                        cached = false;
                                        instruction.clear();
                                    }
                                }
                                _ => {}
                            }
                            continue;
                        }
                        "instrText" => {
                            instruction.push_str(c.text().unwrap_or_default());
                            continue;
                        }
                        _ if cached => continue,
                        _ => {}
                    }
                }
                match tag(c) {
                    "t" => text.push_str(c.text().unwrap_or("")),
                    "tab" | "ptab" => text.push('\t'),
                    "br" | "cr" => text.push('\u{b}'),
                    "noBreakHyphen" => text.push('\u{2011}'),
                    "softHyphen" => text.push('\u{ad}'),
                    _ => {}
                }
            }
            if text.is_empty() {
                continue;
            }
            if let Some((prev, s)) = p.runs.last_mut() {
                if *prev == f {
                    s.push_str(&text);
                    continue;
                }
            }
            p.runs.push((f, text));
        }
        if p.runs.is_empty() && mark.size != 240 {
            p.extra.placement.empty_size = mark.size;
        }
        p
    }
    fn table(
        &self,
        n: Node,
        media: &crate::layout::Media,
        depth: u8,
        counts: &mut Counters,
    ) -> Result<crate::odt::Table> {
        if depth > MAX_NESTING {
            return Err("Tables can be nested up to eight levels.".into());
        }
        let props = child(n, "tblPr");
        let table_width = props
            .and_then(|n| child(n, "tblW"))
            .filter(|n| attr(*n, "type") == Some("dxa"))
            .and_then(|n| attr(n, "w"))
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or_default();
        let borderless = props.and_then(|n| child(n, "tblBorders")).is_some_and(|b| {
            b.children()
                .filter(|c| c.is_element())
                .all(|c| matches!(attr(c, "val"), Some("nil" | "none")))
        });
        let mut rows = vec![];
        for row in members(n, "tr") {
            let mut cells = vec![];
            for cell in members(row, "tc") {
                if cells.len() >= 63 {
                    return Err("Tables are limited to 63 columns.".into());
                }
                counts.previous = None;
                let mut paras = vec![];
                for c in cell
                    .descendants()
                    .filter(|c| matches!(tag(*c), "p" | "tbl"))
                {
                    if c.ancestors()
                        .skip(1)
                        .take_while(|a| *a != cell)
                        .any(|a| matches!(tag(a), "tbl" | "p" | "del"))
                    {
                        continue;
                    }
                    if tag(c) == "tbl" {
                        paras.push(crate::layout::nested(self.table(c, media, depth + 1, counts)?));
                    } else {
                        let mut p = self.paragraph(c, media, counts);
                        // Word's table style overrides document default after-
                        // spacing unless the paragraph has its own spacing.
                        if props.and_then(|pr| child(pr, "tblStyle")).is_some()
                            && child(c, "pPr").is_none_or(|pr| {
                                child(pr, "spacing").is_none() && child(pr, "pStyle").is_none()
                            })
                        {
                            p.layout.after = 0;
                        }
                        paras.push(p);
                    }
                }
                if paras.is_empty() {
                    paras.push(Paragraph::default());
                }
                if let Some(m) = child(cell, "tcPr").and_then(|pr| child(pr, "vMerge")) {
                    paras[0].extra.placement.vertical_merge = if attr(m, "val") == Some("restart") {
                        1
                    } else {
                        -1
                    };
                }
                if let Some(w) = child(cell, "tcPr")
                    .and_then(|pr| child(pr, "tcW"))
                    .filter(|w| attr(*w, "type") == Some("dxa"))
                {
                    paras[0].extra.placement.cell_width =
                        attr(w, "w").and_then(|v| v.parse().ok()).unwrap_or(0);
                }
                let borders = child(cell, "tcPr").and_then(|c| child(c, "tcBorders"));
                let visible = borders.and_then(|b| {
                    b.children().find(|n| {
                        n.is_element() && !matches!(attr(*n, "val"), Some("none" | "nil"))
                    })
                });
                paras[0].extra.placement.no_border =
                    (borderless || borders.is_some()) && visible.is_none();
                if let Some(edge) = visible {
                    paras[0].extra.placement.border =
                        Some(attr(edge, "color").and_then(color).unwrap_or(0));
                }
                paras[0].layout.cell_fill = child(cell, "tcPr")
                    .and_then(|pr| child(pr, "shd"))
                    .and_then(|n| attr(n, "fill"))
                    .and_then(color);
                cells.push(paras);
            }
            if !cells.is_empty() {
                if table_width > 0 {
                    cells[0][0].extra.placement.table_width = table_width;
                }
                if let Some(height) = child(row, "trPr").and_then(|pr| child(pr, "trHeight")) {
                    let meta = &mut cells[0][0].extra.placement;
                    meta.row_height = attr(height, "val")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    meta.exact = attr(height, "hRule") == Some("exact");
                }
                rows.push(cells);
            }
        }
        if rows.is_empty() {
            return Err("No readable rows in DOCX table.".into());
        }
        let mut widths = Vec::new();
        if let Some(grid) = child(n, "tblGrid") {
            for col in grid.children().filter(|c| tag(*c) == "gridCol").take(64) {
                widths.push(attr(col, "w").and_then(|s| s.parse().ok()).unwrap_or(0));
            }
        }
        if widths.is_empty() || widths.contains(&0) {
            if let Some(row) = members(n, "tr").next() {
                widths = members(row, "tc")
                    .map(|c| {
                        child(c, "tcPr")
                            .and_then(|p| child(p, "tcW"))
                            .and_then(|p| attr(p, "w"))
                            .and_then(|s| s.parse().ok())
                            .unwrap_or(0)
                    })
                    .collect();
            }
        }
        for row in &mut rows {
            if widths.len() == row.len()
                && row
                    .iter()
                    .zip(&widths)
                    .all(|(c, w)| c[0].extra.placement.cell_width == *w)
            {
                for cell in row {
                    cell[0].extra.placement.cell_width = 0;
                }
            }
        }
        Ok(crate::odt::Table { rows, widths })
    }
}
fn parse(xml: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 1_000_000,
            ..Default::default()
        },
    )
    .map_err(|e| format!("Invalid DOCX XML: {e}"))
}
fn drawing(anchor: Node) -> Option<crate::layout::Drawing> {
    let find = |name: &str| anchor.descendants().find(|n| n.tag_name().name() == name);
    let shape = find("spPr")?;
    let geom = find("prstGeom")?.attribute("prst")?;
    if find("blip").is_some()
        || !matches!(
            geom,
            "rect" | "roundRect" | "straightConnector1" | "line" | "ellipse"
        )
    {
        return None;
    }
    let dim = |s: &str| {
        s.trim()
            .parse::<i64>()
            .ok()
            .map(|v| (v / 635).clamp(-31000, 31000) as i32)
    };
    let coord = |name: &str| {
        let node = find(name)?;
        let v = node
            .children()
            .find(|c| c.tag_name().name() == "posOffset")?
            .text()?;
        Some((dim(v)?, node.attribute("relativeFrom") == Some("page")))
    };
    let (x, page_x) = coord("positionH")?;
    let (y, page_y) = coord("positionV")?;
    let extent = find("extent")?;
    let solid = |n: Node| {
        let fill = n.children().find(|c| c.tag_name().name() == "solidFill")?;
        let rgb = fill.children().find(|c| c.tag_name().name() == "srgbClr")?;
        color(rgb.attribute("val")?)
    };
    let outline = shape
        .children()
        .find(|n| n.tag_name().name() == "ln")
        .and_then(solid);
    let linked = find("linkedTxbx");
    let id = linked
        .or_else(|| find("txbx"))
        .and_then(|n| n.attribute("id"))
        .and_then(|s| s.parse().ok());
    Some(crate::layout::Drawing {
        x,
        y,
        page_x,
        page_y,
        w: dim(extent.attribute("cx")?)?.max(1),
        h: dim(extent.attribute("cy")?)?.max(1),
        fill: solid(shape),
        outline,
        ellipse: geom == "ellipse",
        rounded: geom == "roundRect",
        connector: matches!(geom, "straightConnector1" | "line"),
        centered: find("bodyPr").is_some_and(|n| n.attribute("anchor") == Some("ctr")),
        chain: id,
        seq: linked
            .and_then(|n| n.attribute("seq"))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        paragraphs: anchor.descendants().filter(|n| tag(*n) == "p").count(),
    })
}
/// Gives the main document part its usual name, word/document.xml, when the
/// package keeps it elsewhere (its relationships say where), so every reader
/// and writer finds it. Other packages come back unchanged.
/// How deep tables may be nested. Real documents stay well inside this;
/// files nested deeper are refused rather than read at great cost.
const MAX_NESTING: u8 = 8;

pub fn standard_names(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let Ok(mut zip) = ZipArchive::new(Cursor::new(&bytes[..])) else { return Ok(bytes) };
    if zip.index_for_name("word/document.xml").is_some() {
        return Ok(bytes);
    }
    let mut read = |name: &str| -> Option<String> {
        let mut text = String::new();
        zip.by_name(name).ok()?.take(LIMIT as u64).read_to_string(&mut text).ok()?;
        Some(text)
    };
    let Some(rels) = read("_rels/.rels") else { return Ok(bytes) };
    let types = read("[Content_Types].xml").unwrap_or_default();
    let tree = parse(&rels)?;
    let Some(target) = tree
        .descendants()
        .filter(|n| n.tag_name().name() == "Relationship")
        .find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/officeDocument")))
        .and_then(|n| n.attribute("Target"))
        .map(|t| t.trim_start_matches('/').to_owned())
    else {
        return Ok(bytes);
    };
    if zip.index_for_name(&target).is_none() {
        return Ok(bytes);
    }
    let (dir, file) = target.rsplit_once('/').unwrap_or(("", &target));
    let old_rels = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let item = zip.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = item.name().to_owned();
        let renamed = if name == target {
            "word/document.xml".to_owned()
        } else if name == old_rels {
            "word/_rels/document.xml.rels".to_owned()
        } else {
            name.clone()
        };
        // The two lists that name the main part are written anew.
        let rewritten = match name.as_str() {
            "_rels/.rels" => Some(rels.replace(&format!("\"/{target}\""), "\"/word/document.xml\"").replace(
                &format!("\"{target}\""),
                "\"word/document.xml\"",
            )),
            "[Content_Types].xml" => Some(types.replace(&format!("\"/{target}\""), "\"/word/document.xml\"")),
            _ => None,
        };
        match rewritten {
            Some(text) => {
                drop(item);
                out.start_file(renamed, SimpleFileOptions::default()).map_err(|e| e.to_string())?;
                out.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            }
            None => out.raw_copy_file_rename(item, renamed).map_err(|e| e.to_string())?,
        }
    }
    Ok(out.finish().map_err(|e| e.to_string())?.into_inner())
}
pub fn decode(bytes: &[u8]) -> Result<Text> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let has_notes = zip.index_for_name("word/footnotes.xml").is_some();
    let has_settings = zip.index_for_name("word/settings.xml").is_some();
    let numbered = zip.index_for_name("word/numbering.xml").is_some();
    let styles_present = zip.index_for_name("word/styles.xml").is_some();
    let mut part = |path: &str| -> Result<String> {
        let mut xml = String::new();
        zip.by_name(path)
            .map_err(|e| e.to_string())?
            .take(LIMIT as u64 + 1)
            .read_to_string(&mut xml)
            .map_err(|e| e.to_string())?;
        if xml.len() > LIMIT {
            return Err("DOCX XML exceeds 64 MiB.".into());
        }
        Ok(xml)
    };
    let main = part("word/document.xml")?;
    let styles_xml = if styles_present {
        part("word/styles.xml")?
    } else {
        "<empty/>".into()
    };
    let mut notes = HashMap::new();
    if has_notes {
        let xml = part("word/footnotes.xml")?;
        let tree = parse(&xml)?;
        for item in tree
            .root_element()
            .children()
            .filter(|x| tag(*x) == "footnote")
        {
            if attr(item, "type").is_some_and(|t| t != "normal") {
                continue;
            }
            if let Some(id) = attr(item, "id") {
                let value: String = item
                    .descendants()
                    .filter(|n| tag(*n) == "t")
                    .filter_map(|n| n.text())
                    .collect();
                notes.insert(id.to_owned(), std::sync::Arc::<str>::from(value));
            }
        }
    }
    let mut note_number = 0;
    let named = parse(&styles_xml)?;
    let mut styles = Styles::new(&named);
    if numbered {
        let xml = part("word/numbering.xml")?;
        let nums = parse(&xml)?;
        styles.lists = numbering(nums.root_element());
    }
    let doc = parse(&main)?;
    let body =
        child(doc.root_element(), "body").ok_or("Missing WordprocessingML document body.")?;
    let media = crate::layout::Media::read_word(bytes)?;
    let mut text = Vec::new();
    let mut start = 0;
    let enabled = |n: Node| !matches!(attr(n, "val"), Some("0" | "false" | "off"));
    let even = has_settings
        && parse(&part("word/settings.xml")?)?
            .descendants()
            .any(|n| tag(n) == "evenAndOddHeaders" && enabled(n));
    let mut inherit = margins::Parts::default();
    let mut cache: HashMap<String, std::sync::Arc<Text>> = HashMap::new();
    let mut apply_section = |doc: &mut Text, start: usize, section: Node| -> Result<()> {
        for reference in section.children().filter(|n| tag(*n) == "headerReference") {
            let index = match attr(reference, "type") {
                Some("even") => 2,
                Some("first") => 1,
                _ => 0,
            };
            let Some(path) =
                crate::layout::attr(reference, "id").and_then(|id| media.links.get(id))
            else {
                continue;
            };
            if !cache.contains_key(path) {
                let xml = part(path)?;
                let file = parse(&xml)?;
                let local = media.scoped(path);
                let mut blocks = vec![];
                let mut local_counts = Counters::default();
                for node in file
                    .root_element()
                    .descendants()
                    .filter(|n| matches!(tag(*n), "p" | "tbl"))
                {
                    if node
                        .ancestors()
                        .skip(1)
                        .any(|a| matches!(tag(a), "tbl" | "p" | "del" | "moveFrom"))
                    {
                        continue;
                    }
                    blocks.push(if tag(node) == "tbl" {
                        Block::Table(styles.table(node, &local, 1, &mut local_counts)?)
                    } else {
                        Block::Para(styles.paragraph(node, &local, &mut local_counts))
                    });
                }
                cache.insert(path.clone(), std::sync::Arc::new(blocks));
            }
            inherit.header[index] = cache.get(path).cloned();
        }
        if inherit.present() {
            let mut parts = inherit.clone();
            let first = child(section, "titlePg").is_some_and(enabled);
            {
                let v = &mut parts.header;
                if first {
                    v[1].get_or_insert_with(Default::default);
                } else {
                    v[1] = None;
                }
                if even {
                    v[2].get_or_insert_with(Default::default);
                } else {
                    v[2] = None;
                }
            }
            parts.start = child(section, "pgNumType")
                .and_then(|n| attr(n, "start"))
                .and_then(|v| v.parse::<u32>().ok())
                .map(|v| v as usize);
            if let Some(p) = doc.get_mut(start).and_then(crate::layout::head_mut) {
                p.extra.margins = Some(parts.into());
            }
        }
        if let Some(p) = doc.get_mut(start).and_then(crate::layout::head_mut) {
            let mut paper = crate::layout::Paper::default();
            let dim = |n: Node, k: &str, default| {
                attr(n, k)
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(default)
            };
            if let Some(size) = child(section, "pgSz") {
                paper.width = dim(size, "w", paper.width);
                paper.height = dim(size, "h", paper.height);
            }
            if let Some(m) = child(section, "pgMar") {
                paper.left = dim(m, "left", 1440);
                paper.right = dim(m, "right", 1440);
                paper.top = dim(m, "top", 1440).saturating_abs();
                paper.bottom = dim(m, "bottom", 1440).saturating_abs();
            }
            if start > 0 || paper != crate::layout::Paper::default() {
                p.extra.placement.paper = Some(paper);
            }
            p.extra.placement.hard =
                start > 0 && !matches!(val(section, "type"), Some("continuous" | "nextColumn"));
        }
        let cols = child(section, "cols");
        let count = cols
            .and_then(|n| attr(n, "num"))
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| {
                cols.map_or(1, |n| {
                    n.children().filter(|n| tag(*n) == "col").count().max(1)
                })
            });
        let gap = cols
            .and_then(|n| attr(n, "space"))
            .and_then(|s| s.parse().ok())
            .unwrap_or(360);
        if count > 1 || start > 0 {
            if let Some(p) = doc.get_mut(start).and_then(crate::layout::head_mut) {
                p.extra.columns = Some(crate::layout::Columns::new(count, gap));
                p.extra.placement.separator = cols
                    .and_then(|c| attr(c, "sep"))
                    .is_some_and(|v| matches!(v, "1" | "true"));
            }
        }
        Ok(())
    };
    let mut counts = Counters::default();
    let mut page_break = false;
    let mut drop_cap: Option<Paragraph> = None;
    for n in body
        .descendants()
        .filter(|n| matches!(tag(*n), "p" | "tbl"))
    {
        let mut skip = false;
        for (i, a) in n.ancestors().skip(1).take_while(|a| *a != body).enumerate() {
            if i > 96 {
                return Err("Excessive DOCX nesting.".into());
            }
            if matches!(tag(a), "p" | "tbl" | "del" | "moveFrom") {
                skip = true;
                break;
            }
        }
        if skip {
            continue;
        }
        // A drop cap is a frame holding the first letter of the paragraph
        // after it; the letter goes back into that paragraph, at its size.
        let drops = tag(n) == "p"
            && child(n, "pPr")
                .and_then(|p| child(p, "framePr"))
                .is_some_and(|f| matches!(attr(f, "dropCap"), Some("drop" | "margin")));
        if drops {
            drop_cap = Some(styles.paragraph(n, &media, &mut counts));
            continue;
        }
        if tag(n) == "tbl" {
            // A letter with no paragraph to join stays on its own.
            if let Some(cap) = drop_cap.take() {
                text.push(Block::Para(cap));
            }
        }
        text.push(if tag(n) == "tbl" {
            Block::Table(styles.table(n, &media, 1, &mut counts)?)
        } else {
            let mut p = styles.paragraph(n, &media, &mut counts);
            if let Some(cap) = drop_cap.take() {
                let size = p.runs.first().map(|(f, _)| f.size);
                let mut runs: Vec<_> = cap
                    .runs
                    .into_iter()
                    .map(|(mut f, s)| {
                        f.size = size.unwrap_or(f.size);
                        (f, s)
                    })
                    .collect();
                runs.append(&mut p.runs);
                p.runs = runs;
            }
            Block::Para(p)
        });
        if tag(n) == "p" {
            if let Some(Block::Para(p)) = text.last_mut() {
                for node in n.descendants().filter(|v| tag(*v) == "footnoteReference") {
                    if let Some(body) = attr(node, "id").and_then(|id| notes.get(id)) {
                        note_number += 1;
                        p.extra
                            .placement
                            .footnotes
                            .push((note_number, body.clone()));
                    }
                }
            }
            let before = child(n, "pPr")
                .and_then(|p| child(p, "pageBreakBefore"))
                .is_some_and(enabled);
            let mut starts = false;
            let mut ends = false;
            let mut has_text = false;
            for node in n.descendants().filter(|v| matches!(tag(*v), "br" | "t")) {
                if tag(node) == "br" && attr(node, "type") == Some("page") {
                    ends = true;
                }
                if tag(node) == "t" && node.text().is_some_and(|t| !t.trim().is_empty()) {
                    if ends && !has_text {
                        starts = true;
                        ends = false;
                    }
                    has_text = true;
                }
            }
            if (page_break || before || starts) && text.len() > 1 {
                if let Some(p) = text.last_mut().and_then(crate::layout::head_mut) {
                    p.extra.page_before = true;
                }
            }
            page_break = ends;
        } else {
            page_break = false;
        }
        // Preserve editable text in DrawingML and legacy VML text boxes.
        // AlternateContent commonly stores two representations of each box.
        if tag(n) == "p" {
            let parent = text.len() - 1;
            for inner in n.descendants().filter(|a| tag(*a) == "p" && *a != n) {
                let mut textbox = false;
                let mut omit = false;
                for a in inner.ancestors().skip(1).take_while(|a| *a != n) {
                    textbox |= tag(a) == "txbxContent";
                    omit |= matches!(tag(a), "del" | "moveFrom")
                        || (a.tag_name().name() == "Fallback"
                            && a.parent().is_some_and(|alt| {
                                alt.children().any(|c| {
                                    c.tag_name().name() == "Choice"
                                        && c.descendants().any(|t| tag(t) == "txbxContent")
                                })
                            }));
                }
                if textbox && !omit {
                    text.push(Block::Para(styles.paragraph(inner, &media, &mut counts)));
                }
            }
            let shapes: Vec<_> = n
                .descendants()
                .filter(|a| a.tag_name().name() == "anchor")
                .filter_map(drawing)
                .collect();
            if !shapes.is_empty()
                && shapes.iter().map(|d| d.paragraphs).sum::<usize>() == text.len() - parent - 1
            {
                if let Block::Para(p) = &mut text[parent] {
                    p.extra.placement.drawings = shapes;
                }
            }
        }
        if let Some(sect) = child(n, "pPr").and_then(|p| child(p, "sectPr")) {
            apply_section(&mut text, start, sect)?;
            start = text.len();
        }
    }
    if let Some(cap) = drop_cap {
        text.push(Block::Para(cap));
    }
    if text.is_empty() && child(body, "sectPr").is_some() {
        text.push(Block::Para(Paragraph::default()));
    }
    if let Some(sect) = child(body, "sectPr") {
        apply_section(&mut text, start, sect)?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equations_ruby_and_drop_caps_read_as_text() {
        let m = MATH[0];
        let body = format!(
            r#"<w:document xmlns:w="{W}" xmlns:m="{m}"><w:body>
            <w:p><w:r><w:t xml:space="preserve">a </w:t></w:r><m:oMath><m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup><m:r><m:t>+</m:t></m:r><m:f><m:num><m:r><m:t>1</m:t></m:r></m:num><m:den><m:r><m:t>n+1</m:t></m:r></m:den></m:f><m:r><m:t>+</m:t></m:r><m:rad><m:deg/><m:e><m:r><m:t>y</m:t></m:r></m:e></m:rad></m:oMath><w:r><w:t xml:space="preserve"> b</w:t></w:r></w:p>
            <w:p><w:r><w:t xml:space="preserve">Read </w:t></w:r><w:r><w:ruby><w:rt><w:r><w:t>ji</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>Base</w:t></w:r></w:rubyBase></w:ruby></w:r></w:p>
            <w:p><w:pPr><w:framePr w:dropCap="drop" w:lines="3"/></w:pPr><w:r><w:rPr><w:sz w:val="120"/></w:rPr><w:t>D</w:t></w:r></w:p>
            <w:p><w:r><w:t>rop cap.</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("word/document.xml", SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
        let doc = decode(&zip.finish().unwrap().into_inner()).unwrap();
        let lines: Vec<String> = doc
            .iter()
            .map(|b| match b {
                Block::Para(p) => p.runs.iter().map(|r| r.1.as_str()).collect(),
                Block::Table(_) => String::new(),
            })
            .collect();
        assert_eq!(lines, ["a x²+1/(n+1)+√y b", "Read Base", "Drop cap."]);
        let Block::Para(first) = &doc[0] else { panic!() };
        assert_eq!(first.runs[1].0.face, "Cambria Math");
        // The dropped letter takes the size of the text it starts.
        let Block::Para(cap) = &doc[2] else { panic!() };
        assert_eq!(cap.runs[0].0.size, cap.runs[1].0.size);
    }

    #[test]
    fn a_main_part_kept_elsewhere_is_found() {
        let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let pkg = "http://schemas.openxmlformats.org/package/2006/relationships";
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in [
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document2.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.to_owned(),
            ),
            // With a byte order mark, as some writers leave.
            (
                "_rels/.rels",
                format!("\u{feff}<?xml version=\"1.0\"?><Relationships xmlns=\"{pkg}\"><Relationship Type=\"{rel}/officeDocument\" Target=\"/word/document2.xml\" Id=\"rId1\"/></Relationships>"),
            ),
            (
                "word/document2.xml",
                format!(r#"<w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t>Found it</w:t></w:r></w:p></w:body></w:document>"#),
            ),
            ("word/_rels/document2.xml.rels", format!(r#"<Relationships xmlns="{pkg}"/>"#)),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        let (content, package) = crate::files::decode(bytes, "docx").unwrap();
        let crate::files::Content::Document(doc) = content else { panic!() };
        let Block::Para(p) = &doc[0] else { panic!() };
        assert_eq!(p.runs[0].1, "Found it");
        // The package kept for saving uses the usual names throughout.
        let mut kept = ZipArchive::new(Cursor::new(package.unwrap())).unwrap();
        assert!(kept.by_name("word/_rels/document.xml.rels").is_ok());
        let mut rels = String::new();
        kept.by_name("_rels/.rels").unwrap().read_to_string(&mut rels).unwrap();
        assert!(rels.contains("\"/word/document.xml\""), "{rels}");
    }

    #[test]
    fn lists_continue_across_breaks_and_restart_independently() {
        let defs = format!(
            r#"<w:numbering xmlns:w="{W}">
          <w:abstractNum w:abstractNumId="7"><w:lvl w:ilvl="0">
            <w:start w:val="1"/><w:numFmt w:val="decimal"/>
            <w:pPr><w:ind w:left="837" w:hanging="705"/></w:pPr>
          </w:lvl></w:abstractNum>
          <w:num w:numId="2"><w:abstractNumId w:val="7"/></w:num>
          <w:num w:numId="3"><w:abstractNumId w:val="7"/>
            <w:lvlOverride w:ilvl="0"><w:startOverride w:val="8"/></w:lvlOverride>
          </w:num>
          <w:num w:numId="4"><w:abstractNumId w:val="7"/></w:num>
        </w:numbering>"#
        );
        let xml=format!(r#"<w:body xmlns:w="{W}">{}</w:body>"#,[2,0,2,3,3,4,2,0,4].map(|id|format!(r#"<w:p><w:pPr><w:numPr><w:numId w:val="{id}"/></w:numPr></w:pPr><w:r><w:t>Item</w:t></w:r></w:p>"#)).join(""));
        let body = parse(&xml).unwrap();
        let empty = parse("<styles/>").unwrap();
        let mut styles = Styles::new(&empty);
        styles.lists = numbering(parse(&defs).unwrap().root_element());
        let mut counts = Counters::default();
        let media = crate::layout::Media::default();
        let doc: Text = body
            .root_element()
            .children()
            .map(|n| Block::Para(styles.paragraph(n, &media, &mut counts)))
            .collect();
        let check = |doc: &Text| {
            let mut value = 0;
            let labels: Vec<_> = doc
                .iter()
                .map(|b| {
                    let Block::Para(p) = b else { panic!() };
                    let l = &p.layout;
                    if l.list == 0 {
                        value = 0;
                    } else {
                        assert_eq!((l.list, l.left, l.first), (2, 837, -705));
                        value = if l.list_start != 0 {
                            l.list_start
                        } else {
                            value + 1
                        };
                    }
                    value
                })
                .collect();
            assert_eq!(labels, [1, 0, 2, 8, 9, 1, 3, 0, 2]);
        };
        check(&doc);
        check(&decode(&encode(&doc).unwrap()).unwrap());
        #[cfg(windows)]
        unsafe {
            crate::scroll::with_editor(|app| {
                app.install(None, crate::Content::Document(doc), None);
                let crate::Content::Document(got) = app.capture("docx").unwrap() else {
                    panic!()
                };
                check(&got);
                let crate::Content::Rich(rtf) = app.edit.get().export(false).unwrap() else {
                    panic!()
                };
                assert_eq!(
                    crate::layout_tests::editor_markers(&rtf),
                    ["1.", "2.", "8.", "9.", "1.", "3.", "2."]
                );
            });
        }
    }
    #[test]
    fn docx_native_round_trip() {
        let mut doc = crate::structure::sample();
        let p = Paragraph {
            extra: Default::default(),
            layout: Layout {
                list: 1,
                align: 3,
                left: 240,
                rule: 1,
                ..Default::default()
            },
            runs: vec![(
                Font {
                    link: None,
                    attachment: None,
                    face: "Georgia".into(),
                    size: 310,
                    effects: 15,
                    color: Some(0x1254b8),
                    back: Some(0xffee00),
                },
                "   Tokyo 東京 😀  & < >\tTwo\u{b}three ".into(),
            )],
        };
        doc.push(Block::Para(p));
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("Test 📘.docx");
        crate::files::save(&path, crate::Content::Document(doc)).unwrap();
        let crate::Content::Document(text) = crate::files::load(&path).unwrap() else {
            panic!()
        };
        let Block::Table(rows) = &text[3] else {
            panic!()
        };
        assert_eq!(rows.rows[1][0][0].runs[0].1, "Cedar ridge");
        let Block::Para(p) = text.last().unwrap() else {
            panic!()
        };
        assert_eq!(
            p.layout,
            Layout {
                list: 1,
                align: 3,
                left: 240,
                rule: 1,
                ..Default::default()
            }
        );
        assert_eq!(p.runs[0].0.effects, 15);
        assert_eq!(p.runs[0].0.back, Some(0xffee00));
        assert_eq!(p.runs[0].1, "   Tokyo 東京 😀  & < >\tTwo\u{b}three ");
        assert_eq!(text, decode(&encode(&text).unwrap()).unwrap());
    }
    #[test]
    #[ignore = "Independent Writer interoperability check"]
    fn writer_docx_exchange() {
        let bytes = encode(&crate::structure::sample()).unwrap();
        let rtf = crate::files::convert(&bytes, "docx", "rtf").unwrap();
        let s = String::from_utf8_lossy(&rtf);
        assert!(s.contains("Field notes") && s.contains("Lake trail") && s.contains("\\trowd"));
        let word = crate::files::convert(&rtf, "rtf", "docx").unwrap();
        let text = decode(&word).unwrap();
        assert!(text
            .iter()
            .any(|b| matches!(b,Block::Table(t) if t.rows.len()==3 && t.rows[0].len()==3)));
    }
}

#[test]
fn inherited_styles_and_inline_overrides() {
    let common = format!(
        r#"<w:styles xmlns:w="{W}">
      <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="26"/></w:rPr></w:rPrDefault></w:docDefaults>
      <w:style w:type="paragraph" w:styleId="Base"><w:rPr><w:b/><w:color w:val="1234AB"/></w:rPr></w:style>
      <w:style w:type="paragraph" w:styleId="Title"><w:basedOn w:val="Base"/><w:pPr><w:jc w:val="center"/></w:pPr></w:style>
      </w:styles>"#
    );
    let body = format!(
        r#"<w:p xmlns:w="{W}"><w:pPr><w:pStyle w:val="Title"/></w:pPr>
      <w:r><w:t>Heading</w:t></w:r><w:del><w:r><w:t>Removed</w:t></w:r></w:del>
      <w:hyperlink><w:r><w:rPr><w:b w:val="0"/><w:i/></w:rPr><w:t>linked text</w:t></w:r></w:hyperlink></w:p>"#
    );
    let named = parse(&common).unwrap();
    let p = parse(&body).unwrap();
    let content = Styles::new(&named).paragraph(
        p.root_element(),
        &crate::layout::Media::default(),
        &mut Counters::default(),
    );
    assert_eq!(content.layout.align, 3);
    assert_eq!(content.runs.len(), 2);
    assert_eq!(content.runs[0].0.size, 260);
    assert_eq!(content.runs[0].0.effects, 1);
    assert_eq!(content.runs[1].0.color, Some(0x1234ab));
    assert_eq!(content.runs[1].0.effects, 2);
}
