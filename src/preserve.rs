//! Preserve the original Office package on text edits. Only replace text in
//! existing runs. Any ambiguous mapping must go through the rebuild prompt.
use crate::{
    docx,
    odt::{self, Block, Paragraph, Text, OFFICE, TEXT},
};
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    io::{Cursor, Read, Write},
    ops::Range,
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

pub struct Source {
    pub ext: String,
    pub bytes: Vec<u8>,
    pub baseline: Option<Text>,
}

impl Source {
    pub fn save(&self, current: &Text) -> Option<Vec<u8>> {
        let old = self.baseline.as_ref()?;
        if old == current {
            return Some(self.bytes.clone());
        }
        if !same_shape(old, current) {
            return None;
        }
        let word = self.ext == "docx";
        let main = if word {
            "word/document.xml"
        } else {
            "content.xml"
        };
        let mut zip = ZipArchive::new(Cursor::new(&self.bytes)).ok()?;
        if zip.file_names().any(|name| {
            let Ok(name) = name else { return true };
            let key = name.to_ascii_lowercase();
            key.starts_with("_xmlsignatures/")
                || key.ends_with("signatures.xml")
                || key.ends_with("vbaproject.bin")
                || key.starts_with("basic/")
                || key.starts_with("scripts/")
        }) {
            return None;
        }
        let mut original = String::new();
        zip.by_name(main)
            .ok()?
            .take(64 * 1024 * 1024 + 1)
            .read_to_string(&mut original)
            .ok()?;
        let xml = patch(&original, old, current, word)?;
        let mut out = ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i).ok()?;
            if entry.enclosed_name().is_none() || entry.encrypted() {
                return None;
            }
            if entry.name().is_ok_and(|n| n == main) {
                out.start_file(main, SimpleFileOptions::default()).ok()?;
                out.write_all(xml.as_bytes()).ok()?;
            } else {
                out.raw_copy_file(entry).ok()?;
            }
        }
        let result = out.finish().ok()?.into_inner();
        // Reopen the candidate to catch normalization, repeated table cells,
        // unusual fields and XML whitespace that could change visible text.
        let decoded = if word {
            docx::decode(&result)
        } else {
            odt::decode(&result)
        }
        .ok()?;
        let mut paragraphs = flatten(current);
        for p in flatten(&decoded) {
            if plain(p) != plain(paragraphs.next()?) {
                return None;
            }
        }
        match paragraphs.next() {
            None => Some(result),
            Some(p) if p.runs.is_empty() && paragraphs.next().is_none() => Some(result),
            _ => None,
        }
    }
}

fn same_shape(old: &Text, new: &Text) -> bool {
    fn grid(a: &odt::Table, b: &odt::Table) -> bool {
        a.widths == b.widths
            && a.rows.len() == b.rows.len()
            && a.rows.iter().zip(&b.rows).all(|(r, s)| {
                r.len() == s.len()
                    && r.iter().zip(s).all(|(c, d)| {
                        c.len() == d.len()
                            && c.iter().zip(d).all(|(p, q)| {
                                match (&p.extra.nested, &q.extra.nested) {
                                    (Some(x), Some(y)) => {
                                        p.extra.columns == q.extra.columns
                                            && p.extra.images == q.extra.images
                                            && grid(x, y)
                                    }
                                    (None, None) => true,
                                    _ => false,
                                }
                            })
                    })
            })
    }
    old.len() == new.len()
        && old.iter().zip(new).all(|pair| match pair {
            (Block::Para(_), Block::Para(_)) => true,
            (Block::Table(a), Block::Table(b)) => grid(a, b),
            _ => false,
        })
}
fn flatten(doc: &Text) -> impl Iterator<Item = &Paragraph> {
    fn collect<'a>(t: &'a odt::Table, all: &mut Vec<&'a Paragraph>) {
        for p in t.rows.iter().flatten().flatten() {
            if let Some(inner) = &p.extra.nested {
                collect(inner, all)
            } else {
                all.push(p)
            }
        }
    }
    let mut all = vec![];
    for b in doc {
        match b {
            Block::Para(p) => all.push(p),
            Block::Table(t) => collect(t, &mut all),
        }
    }
    all.into_iter()
}
fn plain(p: &Paragraph) -> String {
    p.runs.iter().map(|(_, s)| s.as_str()).collect()
}

fn patch(xml: &str, old: &Text, current: &Text, word: bool) -> Option<String> {
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 2_000_000,
            ..Default::default()
        },
    )
    .ok()?;
    let body = doc.descendants().find(|&n| {
        if word {
            docx::tag(n) == "body"
        } else {
            n.has_tag_name((OFFICE, "text"))
        }
    })?;
    let mut elements = body.descendants().filter(|&n| {
        if word {
            docx::tag(n) == "p"
                && !n
                    .ancestors()
                    .skip(1)
                    .any(|a| matches!(docx::tag(a), "p" | "del" | "moveFrom"))
        } else {
            odt::is_para(n)
                && !n.ancestors().skip(1).any(|a| {
                    a.has_tag_name((OFFICE, "annotation"))
                        || a.has_tag_name((TEXT, "tracked-changes"))
                        || a.has_tag_name((TEXT, "note-body"))
                })
        }
    });
    let mut edits = Vec::new();
    for (before, after) in flatten(old).zip(flatten(current)) {
        let node = elements.next();
        if before == after {
            continue;
        }
        if before.extra != after.extra
            || before.layout != after.layout
            || before.runs.len() != after.runs.len()
        {
            return None;
        }
        let node = node?;
        let parts = segments(node, word)?;
        let expected = plain(before);
        let mut offset = 0;
        for ((a, from), (b, to)) in before.runs.iter().zip(&after.runs) {
            if a != b {
                return None;
            }
            if from != to {
                let prefix = from
                    .chars()
                    .zip(to.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(a, _)| a.len_utf8())
                    .sum::<usize>();
                let suffix = from[prefix..]
                    .chars()
                    .rev()
                    .zip(to[prefix..].chars().rev())
                    .take_while(|(a, b)| a == b)
                    .map(|(a, _)| a.len_utf8())
                    .sum::<usize>();
                let change = offset + prefix..offset + from.len() - suffix;
                let replacement = &to[prefix..to.len() - suffix];
                if replacement.chars().any(char::is_control) {
                    return None;
                }
                let mut found = false;
                for (range, n) in &parts {
                    let start = change.start.max(range.start);
                    let end = change.end.min(range.end);
                    if start > end || (start == end && (!change.is_empty() || found)) {
                        continue;
                    }
                    if start == end && (range.end <= offset || range.start >= offset + from.len()) {
                        continue;
                    }
                    let text = n.text()?;
                    if expected.get(range.clone())? != text {
                        return None;
                    }
                    let mut value = text.to_owned();
                    value.replace_range(
                        start - range.start..end - range.start,
                        if found { "" } else { replacement },
                    );
                    found = true;
                    let mut escaped = odt::xml(&value);
                    if word && (value.starts_with(' ') || value.ends_with(' ')) {
                        let t = n.parent()?;
                        if t.attribute(("http://www.w3.org/XML/1998/namespace", "space"))
                            != Some("preserve")
                        {
                            if t.attribute(("http://www.w3.org/XML/1998/namespace", "space"))
                                .is_some()
                            {
                                return None;
                            }
                            let at = n.range().start.checked_sub(1)?;
                            if xml.as_bytes().get(at) != Some(&b'>') {
                                return None;
                            }
                            edits.push((at..at, r#" xml:space="preserve""#.to_owned()));
                        }
                    } else if !word
                        && (value.starts_with(' ') || value.ends_with(' ') || value.contains("  "))
                    {
                        if n.lookup_namespace_uri(Some("text")) != Some(TEXT) {
                            return None;
                        }
                        escaped = escaped.replace(' ', "<text:s/>");
                    }
                    edits.push((n.range(), escaped));
                }
                if !found {
                    return None;
                }
            }
            offset += from.len();
        }
    }
    if edits.is_empty() {
        return None;
    }
    let mut result = String::new();
    let mut cursor = 0;
    for (range, value) in edits {
        result.push_str(xml.get(cursor..range.start)?);
        result.push_str(&value);
        cursor = range.end;
    }
    result.push_str(xml.get(cursor..)?);
    Some(result)
}

// Map UTF-8 offsets to editable XML character data. Keep explicit spaces,
// tabs and break elements in place. A changed control triggers a rebuild.
fn segments<'a>(para: Node<'a, 'a>, word: bool) -> Option<Vec<(Range<usize>, Node<'a, 'a>)>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for n in para.descendants().skip(1) {
        if n.ancestors().take(98).count() > 97 {
            return None;
        }
        if word {
            if n.ancestors()
                .take_while(|a| *a != para)
                .any(|a| matches!(docx::tag(a), "drawing" | "del" | "pict" | "moveFrom"))
            {
                continue;
            }
            if matches!(docx::tag(n), "fldChar" | "instrText" | "fldSimple") {
                return None;
            }
            if !n.is_text() || docx::tag(n.parent()?) != "t" {
                pos += match docx::tag(n) {
                    "tab" | "ptab" | "br" | "cr" => 1,
                    "noBreakHyphen" => 3,
                    "softHyphen" => 2,
                    _ => 0,
                };
                continue;
            }
        } else {
            if n.ancestors()
                .skip(1)
                .take_while(|a| *a != para)
                .any(|a| a.tag_name().namespace() != Some(TEXT) || a.has_tag_name((TEXT, "note")))
            {
                continue;
            }
            if !n.is_text() {
                if n.has_tag_name((TEXT, "s")) {
                    pos = pos.checked_add(n.attribute((TEXT, "c")).unwrap_or("1").parse().ok()?)?;
                }
                if n.has_tag_name((TEXT, "tab")) || n.has_tag_name((TEXT, "line-break")) {
                    pos += 1;
                }
                continue;
            }
        }
        let end = pos.checked_add(n.text()?.len())?;
        out.push((pos..end, n));
        pos = end;
    }
    Some(out)
}
