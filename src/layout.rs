//! Layout objects are attached to paragraphs. Rich Edit keeps a small style
//! index through ordinary text edits and undo. Original media stays available for export.
use super::*;
use files::Result;
use odt::{Block, Font, Paragraph, Table, Text};
use roxmltree::Node;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    pub count: usize,
    pub gap: i32,
}
impl Default for Columns {
    fn default() -> Self {
        Self { count: 1, gap: 360 }
    }
}
impl Columns {
    pub fn new(count: usize, gap: i32) -> Self {
        Self {
            count: count.clamp(1, 8),
            gap: gap.clamp(0, 1440),
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub data: Arc<[u8]>,
    pub width: i32,
    pub height: i32,
    pub right: bool,
    pub y: i32,
    /// Where a picture placed freely on a OneNote page sits, in twips from
    /// the top left of the page's text; such a picture is not in the text.
    pub at: Option<(i32, i32)>,
    /// The JPEG XL file a picture came from. `data` is its PNG copy, which is
    /// shown and saved by default; ODT and Obsidian keep this instead.
    pub original: Option<Arc<[u8]>>,
}
impl Picture {
    pub fn display_size(&self) -> (i32, i32) {
        let w = self
            .width
            .min(9000)
            .min(12000 * self.width / self.height.max(1))
            .max(1);
        (w, (w * self.height / self.width.max(1)).max(1))
    }
    /// Scales the picture, keeping its shape, to three quarters of `space`
    /// twips across (and no taller than a page): how a Screen Clipping goes in.
    pub fn fill_three_quarters(&mut self, space: i32) {
        let (w0, h0) = (self.width.max(1) as i64, self.height.max(1) as i64);
        let mut w = (space.max(80) as i64 * 3 / 4).clamp(60, 9000);
        let mut h = w * h0 / w0;
        if h > 12000 {
            h = 12000;
            w = (h * w0 / h0).max(60);
        }
        self.width = w as i32;
        self.height = h.max(60) as i32;
    }
    /// The picture's size scaled by `s`, keeping its shape.
    pub fn scaled(&self, s: f64) -> (i32, i32) {
        let (w, h) = self.display_size();
        let w2 = ((w as f64 * s).round() as i32).clamp(60, 31000);
        (w2, ((w2 as f64 * h as f64 / w as f64).round() as i32).clamp(60, 31000))
    }
    pub fn ext(&self) -> &'static str {
        if self.data.starts_with(b"\x89PNG") {
            "png"
        } else {
            "jpg"
        }
    }
    pub fn mime(&self) -> &'static str {
        if self.ext() == "png" {
            "image/png"
        } else {
            "image/jpeg"
        }
    }
    /// What a note stores: the JPEG XL original when there is one, otherwise
    /// the picture as usual.
    pub fn stored(&self) -> &[u8] {
        self.original.as_deref().unwrap_or(&self.data)
    }
    /// The files an ODT stores for it, each with its extension and type. A
    /// JPEG XL original comes after the usual copy: LibreOffice shows the
    /// first one, and nothing if it can't read that.
    pub fn stored_as(&self) -> impl Iterator<Item = (&'static str, &'static str, &[u8])> {
        let original = self.original.as_deref().map(|data| ("jxl", "image/jxl", data));
        std::iter::once((self.ext(), self.mime(), &self.data[..])).chain(original)
    }
}
// Source pagination data is not text and must never show up in a table
// cell as an editor marker. All distances here are in twips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paper {
    pub width: i32,
    pub height: i32,
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}
impl Paper {
    /// How wide a column of text is.
    pub fn column(&self, c: Columns) -> usize {
        let text = (self.width - self.left - self.right).max(1440) as usize;
        (text.saturating_sub((c.count - 1) * c.gap.max(0) as usize) / c.count).max(300)
    }
}
impl Default for Paper {
    fn default() -> Self {
        Self {
            width: 12240,
            height: 15840,
            left: 1080,
            right: 1080,
            top: 1080,
            bottom: 1080,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawing {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub page_x: bool,
    pub page_y: bool,
    pub fill: Option<u32>,
    pub outline: Option<u32>,
    pub ellipse: bool,
    pub rounded: bool,
    pub centered: bool,
    pub connector: bool,
    pub paragraphs: usize,
    pub chain: Option<u32>,
    pub seq: usize,
}
/// The lines at the top, left, bottom and right of a table cell: how thick, in
/// eighths of a point, and the color.
pub type Edges = [Option<(u8, u32)>; 4];
/// The lines Wordpad++ draws when a table has none of its own.
pub const GRID: (u8, u32) = (6, 0x849abd);
/// The lines around each cell of a table; `None` when all are Wordpad++'s own.
/// Cells that were added get the lines of the others.
pub fn edges(t: &odt::Table) -> Option<Vec<Vec<Edges>>> {
    let own = |c: &Vec<odt::Paragraph>| c.first().and_then(|p| p.extra.placement.edges);
    let first = t.rows.iter().flatten().find_map(own)?;
    let new = [first.iter().flatten().next().copied(); 4];
    Some(t.rows.iter().map(|r| r.iter().map(|c| own(c).unwrap_or(new)).collect()).collect())
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Placement {
    pub drawings: Vec<Drawing>,
    pub inline_at: Vec<usize>,
    pub note: bool,
    pub footnotes: Vec<(usize, Arc<str>)>,
    pub vertical_merge: i8,
    pub table_width: i32,
    pub centered_table: bool,
    /// Where a table's left line is, from the edge of the text.
    pub table_left: i32,
    pub no_border: bool,
    pub border: Option<u32>,
    /// The lines around a table cell, if they aren't Wordpad++'s own.
    pub edges: Option<Edges>,
    pub leading: Option<odt::Leading>,
    pub offsets: Vec<(i32, i32)>,
    pub page_image: Option<(i32, i32, usize)>,
    pub separator: bool,
    pub paper: Option<Paper>,
    pub breaks: Vec<usize>,
    pub hard: bool,
    pub row_height: i32,
    pub exact: bool,
    pub padding: Option<i32>,
    pub empty_size: i32,
    pub cell_width: usize,
    /// On a table's first cell: its columns keep their width, whatever is in
    /// them. Without it, OneNote fits them to the text.
    pub fixed: bool,
    pub tracking: i32,
    pub inline: bool,
    pub split_picture: bool,
    pub span: usize,
    pub word_spacing: bool,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extra {
    /// Origin of a paragraph in a separate OneNote text outline, in twips.
    pub note_at: Option<(i32, i32)>,
    /// Original OneNote page creation time in Unix seconds, on its heading.
    pub note_created: Option<i64>,
    /// The objects a OneNote paragraph came from, and those of the pictures
    /// placed freely on the page beside it, while a section is being changed.
    pub note_ids: Vec<u32>,
    pub note_placed: Vec<u32>,
    pub placement: Placement,
    pub page_before: bool,
    pub margins: Option<Arc<margins::Parts>>,
    pub slot: i16,
    pub columns: Option<Columns>,
    pub images: Vec<Picture>,
    pub nested: Option<Box<Table>>,
}
/// What a text file can't have of these paragraphs: a number for each thing,
/// which others don't have. The font and its size aren't looked at.
pub fn losses(blocks: &[Block]) -> Vec<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    fn of(what: impl Hash) -> u64 {
        let mut h = DefaultHasher::new();
        what.hash(&mut h);
        h.finish()
    }
    fn table(t: &Table, out: &mut Vec<u64>) {
        let text: Vec<Vec<Vec<String>>> = t.rows.iter().map(|r| r.iter().map(|c| c.iter().map(|p| p.runs.iter().map(|r| r.1.as_str()).collect()).collect()).collect()).collect();
        out.push(of(("table", text)));
        t.rows.iter().flatten().flatten().for_each(|p| para(p, out));
    }
    fn para(p: &Paragraph, out: &mut Vec<u64>) {
        // How a program cuts a text up doesn't matter.
        let mut runs: Vec<(Font, String)> = vec![];
        for (font, text) in &p.runs {
            let font = Font { face: String::new(), size: 0, ..font.clone() };
            match runs.last_mut() {
                Some(last) if last.0 == font => last.1.push_str(text),
                _ => runs.push((font, text.clone())),
            }
        }
        let plain = Font { face: String::new(), size: 0, ..Font::default() };
        out.extend(runs.iter().filter(|r| r.0 != plain).map(of));
        let text = || p.runs.iter().map(|r| r.1.as_str()).collect::<String>();
        if p.layout.list != 0 || p.layout.align > 1 {
            out.push(of((&p.layout, text())));
        } else if p.layout != odt::Layout::default() {
            out.push(of(&p.layout));
        }
        out.extend(p.extra.images.iter().map(|i| of(("picture", &i.data))));
        if let Some(t) = &p.extra.nested {
            table(t, out);
        }
    }
    let mut out = vec![];
    for b in blocks {
        match b {
            Block::Para(p) => para(p, &mut out),
            Block::Table(t) => table(t, &mut out),
        }
    }
    out.sort_unstable();
    out
}
/// Whether there is something in `now` that isn't in `agreed`, or more often.
/// Both are in order.
pub fn loses_more(agreed: &[u64], now: &[u64]) -> bool {
    let mut agreed = agreed.iter();
    now.iter().any(|n| !agreed.by_ref().any(|a| a == n))
}
pub fn nested(table: Table) -> Paragraph {
    Paragraph {
        extra: Extra {
            nested: Some(Box::new(table)),
            ..Default::default()
        },
        ..Default::default()
    }
}
/// Whether the paragraph's picture `index` comes after all of its text.
pub fn trails(p: &Paragraph, index: usize) -> bool {
    p.extra
        .placement
        .inline_at
        .get(index)
        .is_some_and(|&i| i > 0 && i >= p.runs.iter().map(|r| r.1.len()).sum())
}

pub fn head(b: &Block) -> Option<&Paragraph> {
    match b {
        Block::Para(p) => Some(p),
        Block::Table(t) => t.rows.first()?.first()?.first(),
    }
}
pub fn head_mut(b: &mut Block) -> Option<&mut Paragraph> {
    match b {
        Block::Para(p) => Some(p),
        Block::Table(t) => t.rows.first_mut()?.first_mut()?.first_mut(),
    }
}
pub(crate) fn each(
    doc: &mut Text,
    mut f: impl FnMut(&mut Paragraph, bool) -> Result<()>,
) -> Result<()> {
    for b in doc {
        match b {
            Block::Para(p) => f(p, false)?,
            Block::Table(t) => {
                for p in t.rows.iter_mut().flatten().flatten() {
                    f(p, true)?
                }
            }
        }
    }
    Ok(())
}
fn cells(t: &Table, out: &mut Vec<(char, String)>) {
    for (i, row) in t.rows.iter().enumerate() {
        for (j, cell) in row.iter().enumerate() {
            for (k, p) in cell.iter().enumerate() {
                if let Some(sub) = &p.extra.nested {
                    cells(sub, out)
                } else {
                    let text = p.runs.iter().map(|(_, s)| s.as_str()).collect();
                    out.push((
                        if k > 0 || j == 0 && i > 0 {
                            '\u{b}'
                        } else {
                            '\t'
                        },
                        text,
                    ));
                }
            }
        }
    }
}
fn projection(t: &Table) -> String {
    let mut values = vec![];
    cells(t, &mut values);
    let mut s = String::new();
    for (separator, value) in values {
        if !s.is_empty() {
            s.push(separator)
        }
        if value.is_empty() {
            s.push('·')
        } else {
            s.push_str(&value)
        }
    }
    s
}
fn update_cells<'a>(t: &mut Table, values: &mut impl Iterator<Item = &'a str>) -> Result<()> {
    for p in t.rows.iter_mut().flatten().flatten() {
        if let Some(sub) = &mut p.extra.nested {
            update_cells(sub, values)?;
            continue;
        }
        let value = values
            .next()
            .ok_or("Keep the separators between nested cells when editing.")?;
        if value == "·" && p.runs.is_empty() {
            continue;
        }
        let original: String = p.runs.iter().map(|(_, s)| s.as_str()).collect();
        if original != value {
            p.runs = vec![(
                p.runs.first().map(|r| r.0.clone()).unwrap_or_default(),
                value.to_owned(),
            )];
        }
    }
    Ok(())
}

// Rich Edit ignores PFM_STYLE in table cells. Keep the grid reference
// with its editable text so cell moves and undo retain the association.
fn marker(slot: i16) -> String {
    format!("[Grid {slot}] ")
}
fn marked_slot(p: &mut Paragraph, store: &Objects) -> Option<i16> {
    let text: String = p.runs.iter().flat_map(|r| r.1.chars()).take(14).collect();
    let id = text
        .strip_prefix("[Grid ")
        .or_else(|| text.strip_prefix("[Frame "))?
        .split_once("] ")?
        .0
        .parse::<i16>()
        .ok()?;
    let tag = if store.get(id)?.nested.is_some() {
        marker(id)
    } else {
        format!("[Frame {id}] ")
    };
    if !text.starts_with(&tag) {
        return None;
    }
    let mut count = tag.len();
    for (_, s) in &mut p.runs {
        let bytes = count.min(s.len());
        count -= bytes;
        s.drain(..bytes);
        if count == 0 {
            break;
        }
    }
    p.runs.retain(|r| !r.1.is_empty());
    Some(id)
}
#[derive(Default)]
pub struct Objects {
    pub paper: Option<Paper>,
    /// The paper of an RTF file, which Rich Edit doesn't keep.
    pub rtf_paper: Option<Paper>,
    paragraph_count: usize,
    positions: Vec<(usize, Placement, usize)>,
    pub margins: Option<Arc<margins::Parts>>,
    pub page_count: Option<usize>,
    pub header: Option<(String, u16)>,
    pub entries: Vec<Extra>,
    pub columns: Option<Columns>,
    expanded: Vec<(i16, usize, Table)>,
    // Rich Edit sometimes drops explicit cell colors during RTF import, and
    // has no place for a table's lines and sizes. Reuse those of the source
    // only while the table structure still matches.
    looks: Vec<Vec<(Option<u32>, Placement)>>,
}

// A nested grid normally has a compact text representation. If it contains
// pictures, expose each original paragraph to Rich Edit so it can lay them out.
// Keep the shape separately so text edits can be mapped back to the same cells.
fn leaves(t: &mut Table, f: &mut impl FnMut(&mut Paragraph)) {
    for p in t.rows.iter_mut().flatten().flatten() {
        if let Some(inner) = p.extra.nested.as_mut() {
            leaves(inner, f)
        } else {
            f(p)
        }
    }
}
fn illustrated(t: &Table) -> bool {
    t.rows
        .iter()
        .flatten()
        .flatten()
        .any(|p| !p.extra.images.is_empty() || p.extra.nested.as_deref().is_some_and(illustrated))
}
/// What a table looks like, as its cells keep it.
fn look(p: &Placement) -> Placement {
    Placement {
        table_width: p.table_width,
        centered_table: p.centered_table,
        table_left: p.table_left,
        no_border: p.no_border,
        border: p.border,
        edges: p.edges,
        row_height: p.row_height,
        exact: p.exact,
        padding: p.padding,
        cell_width: p.cell_width,
        fixed: p.fixed,
        ..Default::default()
    }
}
impl Objects {
    pub fn store(&mut self, extra: Extra) -> Result<i16> {
        if self.entries.len() >= 30000 {
            return Err("Too many layout objects.".into());
        }
        self.entries.push(extra);
        Ok(self.entries.len() as i16)
    }
    pub fn get(&self, id: i16) -> Option<&Extra> {
        self.entries.get((id as usize).wrapping_sub(1))
    }
    pub fn project(&mut self, doc: &mut Text) -> Result<()> {
        self.margins = doc
            .first_mut()
            .and_then(head_mut)
            .and_then(|p| p.extra.margins.take());
        self.paper = doc
            .first_mut()
            .and_then(head_mut)
            .and_then(|p| p.extra.placement.paper.take());
        self.looks = doc
            .iter()
            .filter_map(|b| match b {
                Block::Table(t) => Some(&t.rows),
                _ => None,
            })
            .flatten()
            .map(|row| row.iter().map(|cell| cell.first().map(|p| (p.layout.cell_fill, look(&p.extra.placement))).unwrap_or_default()).collect())
            .collect();
        self.positions.clear();
        let mut index = 0;
        each(doc, |p, _| {
            if p.extra.placement != Placement::default() {
                self.positions.push((
                    index,
                    std::mem::take(&mut p.extra.placement),
                    p.runs.iter().map(|r| r.1.len()).sum(),
                ));
            }
            index += 1;
            Ok(())
        })?;
        self.paragraph_count = index;
        self.page_count = None;
        self.header = self.margins.as_ref().and_then(|m| m.summary());
        let mut flow = vec![];
        let mut spans = vec![];
        let mut paragraphs = 0;
        for mut block in std::mem::take(doc) {
            if let Block::Table(t) = &mut block {
                if t.rows
                    .iter()
                    .flatten()
                    .flatten()
                    .any(|p| p.extra.nested.as_deref().is_some_and(illustrated))
                {
                    let offset = flow.len();
                    leaves(t, &mut |p| {
                        let value = std::mem::take(p);
                        p.layout.cell_fill = value.layout.cell_fill;
                        flow.push(Block::Para(value));
                    });
                    spans.push((paragraphs, flow.len() - offset, t.clone()));
                    paragraphs += flow.len() - offset;
                    continue;
                }
            }
            paragraphs += match &block {
                Block::Para(_) => 1,
                Block::Table(t) => t.rows.iter().flatten().map(Vec::len).sum(),
            };
            flow.push(block);
        }
        *doc = flow;
        let mut budget = 64 * 1024 * 1024usize;
        let mut index = 0;
        let mut group = spans.into_iter().peekable();
        let mut end = 0;
        each(doc, |p, in_table| {
            // Slots are assigned consecutively for each expanded table.
            if !in_table && group.peek().is_some_and(|s| s.0 == index) {
                let (_, len, t) = group.next().unwrap();
                end = index + len;
                self.expanded.push((self.entries.len() as i16 + 1, len, t));
            }
            let expanded = index < end;
            index += 1;
            for pic in &p.extra.images {
                budget = budget
                    .checked_sub(pic.data.len())
                    .ok_or("Too many pictures to display.")?;
            }
            if expanded || p.extra != Extra::default() {
                if let Some(grid) = &p.extra.nested {
                    p.runs = vec![(
                        Font {
                            size: 210,
                            color: Some(0x1254b8),
                            ..Default::default()
                        },
                        projection(grid),
                    )];
                    p.layout.align = 1;
                }
                let nested = p.extra.nested.is_some();
                let slot = self.store(std::mem::take(&mut p.extra))?;
                p.extra.images = self.get(slot).unwrap().images.clone();
                if nested {
                    p.runs[0].1.insert_str(0, &marker(slot));
                } else if in_table {
                    p.runs
                        .insert(0, (Font::default(), format!("[Frame {slot}] ")));
                } else {
                    p.extra.slot = slot;
                }
            }
            Ok(())
        })?;
        Ok(())
    }
    pub fn restore(&self, doc: &mut Text) -> Result<()> {
        let mut used = HashSet::new();
        let slots: Vec<_> = doc
            .iter()
            .map(|b| match b {
                Block::Para(p) => p.extra.slot,
                _ => 0,
            })
            .collect();
        each(doc, |p, in_table| {
            let mut displayed = 0;
            for (_, s) in &mut p.runs {
                s.retain(|c| {
                    if c == '\u{fffc}' {
                        displayed += 1;
                        false
                    } else {
                        true
                    }
                });
            }
            p.runs.retain(|r| !r.1.is_empty());
            let slot = if in_table {
                marked_slot(p, self).unwrap_or(0)
            } else {
                p.extra.slot
            };
            p.extra = Extra::default();
            if let Some(entry) = self.get(slot).filter(|_| used.insert(slot)) {
                p.extra = entry.clone();
                if !entry.images.is_empty() {
                    if displayed == 0 {
                        used.remove(&slot);
                    }
                    p.extra.images.truncate(displayed);
                }
                if let Some(grid) = &mut p.extra.nested {
                    let text: String = p.runs.iter().map(|r| r.1.as_str()).collect();
                    if text != projection(grid) {
                        let mut values = text.split(['\t', '\u{b}']);
                        update_cells(grid, &mut values)?;
                        if values.next().is_some() {
                            return Err(
                                "Keep the separators between nested cells when editing.".into()
                            );
                        }
                    }
                    p.runs.clear();
                }
            }
            if self.columns.is_some() {
                p.extra.columns = None
            }
            Ok(())
        })?;
        for (first, len, table) in self.expanded.iter().rev() {
            let Some(start) = slots.iter().position(|id| id == first) else {
                continue;
            };
            if start + len > doc.len()
                || !(0..*len).all(|n| {
                    slots[start + n] as usize == *first as usize + n
                        && matches!(&doc[start + n], Block::Para(_))
                })
            {
                continue;
            }
            let mut table = table.clone();
            let mut items = doc.splice(start..start + len, []);
            leaves(&mut table, &mut |p| {
                if let Some(Block::Para(mut value)) = items.next() {
                    value.layout.cell_fill = value.layout.cell_fill.or(p.layout.cell_fill);
                    *p = value
                }
            });
            drop(items);
            doc.insert(start, Block::Table(table));
        }
        let mut count = 0;
        each(doc, |_, _| {
            count += 1;
            Ok(())
        })?;
        // Discard positional hints after a structural edit rather than
        // attaching a drawing or a page break to an unrelated paragraph.
        // Rich Edit appends an empty line after a final table.
        let tail = count == self.paragraph_count + 1
            && matches!(doc.last(),Some(Block::Para(p)) if p.runs.is_empty() && p.extra.images.is_empty())
            && matches!(doc.iter().rev().nth(1), Some(Block::Table(_)));
        let mut pos = self
            .positions
            .iter()
            .filter(|_| tail || count == self.paragraph_count)
            .peekable();
        let mut index = 0;
        each(doc, |p, _| {
            if let Some((_, placement, len)) = pos.next_if(|v| v.0 == index) {
                p.extra.placement = placement.clone();
                if *len != p.runs.iter().map(|r| r.1.len()).sum::<usize>() {
                    p.extra.placement.breaks.clear();
                    p.extra.placement.inline_at.clear();
                }
            }
            index += 1;
            Ok(())
        })?;
        // Adjacent tables can become a single table in Rich Edit. Match
        // the row widths in sequence, independent of those boundaries.
        let rows = doc
            .iter()
            .filter_map(|b| match b {
                Block::Table(t) => Some(&t.rows),
                _ => None,
            })
            .flatten();
        if rows.map(Vec::len).eq(self.looks.iter().map(Vec::len)) {
            let rows = doc
                .iter_mut()
                .filter_map(|b| match b {
                    Block::Table(t) => Some(&mut t.rows),
                    _ => None,
                })
                .flatten();
            for (cell, (fill, look)) in rows.flatten().zip(self.looks.iter().flatten()) {
                if let Some(p) = cell.first_mut() {
                    p.layout.cell_fill = p.layout.cell_fill.or(*fill);
                    if p.extra.placement == Placement::default() {
                        p.extra.placement = look.clone();
                    }
                }
            }
        }
        if let Some(p) = doc.first_mut().and_then(head_mut) {
            p.extra.placement.paper = self.paper;
            if let Some(m) = &self.margins {
                p.extra.margins = Some(m.clone());
            }
        }
        if let Some(c) = self.columns {
            if let Some(p) = doc.first_mut().and_then(head_mut) {
                p.extra.columns = Some(c);
            }
        }
        Ok(())
    }
}

// Resolve embedded media inside the archive only. Never open an external URL
// or a path on the user's file system from a document relationship.
#[derive(Default)]
pub struct Media {
    files: HashMap<String, Arc<[u8]>>,
    /// JPEG XL pictures, by package path; `files` has their PNG copies.
    originals: HashMap<String, Arc<[u8]>>,
    pub links: HashMap<String, String>,
    parts: HashMap<String, HashMap<String, String>>,
    pub urls: HashMap<String, String>,
}
pub fn attr<'a>(n: Node<'a, '_>, key: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == key).map(|a| a.value())
}
fn named<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.descendants().find(|d| d.tag_name().name() == name)
}
// Some ODF producers embed a standard WMF without an Aldus placeable
// header. Recover the logical bounds from SETWINDOWEXT for GDI+.
fn placeable(data: &[u8]) -> Option<Vec<u8>> {
    if !matches!(data.get(..4)?, [1 | 2, 0, 9, 0]) {
        return None;
    }
    let mut records = data.get(18..)?;
    for _ in 0..1024 {
        let words = u32::from_le_bytes(records.get(..4)?.try_into().ok()?) as usize;
        if words < 3 {
            return None;
        }
        let size = words.checked_mul(2)?;
        let record = records.get(..size)?;
        if record[4..6] == [0x0c, 2] {
            let dim = |i| i16::from_le_bytes([record[i], record[i + 1]]).saturating_abs() as u16;
            if size < 10 {
                return None;
            }
            let (w, h) = (dim(8), dim(6));
            if w == 0 || h == 0 {
                return None;
            }
            let fields = [
                0xcdd7_u16,
                0x9ac6,
                0,
                0,
                0,
                w,
                h,
                (w.max(h) / 14).max(96),
                0,
                0,
            ];
            let check = fields.iter().fold(0, |a, b| a ^ b);
            let mut out: Vec<u8> = fields
                .into_iter()
                .chain([check])
                .flat_map(u16::to_le_bytes)
                .collect();
            out.extend_from_slice(data);
            return Some(out);
        }
        records = &records[size..];
    }
    None
}
pub fn supported(data: &[u8]) -> bool {
    data.starts_with(b"\x89PNG\r\n\x1a\n") || data.starts_with(&[0xff, 0xd8, 0xff])
}
/// Pictures that can be inserted: PNG, JPEG, and JPEG XL (shown as PNG).
pub fn insertable(data: &[u8]) -> bool {
    supported(data) || crate::jxl::is_jxl(data)
}

/// A new picture in the text from PNG, JPEG or JPEG XL data, sized like a
/// pasted picture: 15 twips a pixel, at most 6.25 by 3.125 inches. `size`
/// reads the pixel width and height with the platform's image decoder. A
/// JPEG XL picture is shown and saved as its PNG copy, with the original kept
/// for formats that store it.
pub fn new_picture(data: Vec<u8>, right: bool, size: impl Fn(&[u8]) -> Result<(u32, u32)>) -> Result<Picture> {
    if crate::jxl::is_jxl(&data) {
        let mut pic = new_picture(crate::jxl::to_png(&data)?, right, size)?;
        pic.original = Some(data.into());
        return Ok(pic);
    }
    if !supported(&data) {
        return Err("Select a PNG, JPEG or JPEG XL picture.".into());
    }
    let (w, h) = size(&data)?;
    let (w, h) = (w.max(1) as i64, h.max(1) as i64);
    let width = 2700
        .min((w * 15) as i32)
        .min((4500. * w as f64 / h as f64) as i32)
        .max(60);
    Ok(Picture {
        data: data.into(),
        right,
        width,
        height: ((width as f64 * h as f64 / w as f64) as i32).clamp(60, 31000),
        y: 0,
        at: None,
        original: None,
    })
}

/// How a picture of `w` × `h` pixels is drawn with a crop (the fraction cut
/// from each side: left, top, right, bottom) and a rotation: the cropped
/// source size, the drawn size (at most 2048 pixels on a side) and the size
/// of the turned result.
pub struct Turn {
    pub source: (f32, f32),
    pub drawn: (f32, f32),
    pub size: (i32, i32),
}
pub fn turn(w: f32, h: f32, crop: [f32; 4], degrees: f32) -> Result<Turn> {
    let [left, top, right, bottom] = crop;
    if !crop.iter().all(|v| v.is_finite() && v.abs() < 10.) || left + right >= 1. || top + bottom >= 1. {
        return Err("Invalid crop".into());
    }
    let (sw, sh) = (w * (1. - left - right), h * (1. - top - bottom));
    let scale = (2048. / sw.max(sh)).min(1.);
    let (dw, dh) = (sw * scale, sh * scale);
    let (s, c) = degrees.to_radians().sin_cos();
    Ok(Turn {
        source: (sw, sh),
        drawn: (dw, dh),
        size: (
            (dw * c.abs() + dh * s.abs()).ceil().max(1.) as i32,
            (dh * c.abs() + dw * s.abs()).ceil().max(1.) as i32,
        ),
    })
}
// Decode URI escapes before validating each component. No absolute paths,
// parent traversal or external schemes, even when supplied in escaped form.
fn package_path(node: Node) -> Option<String> {
    let raw = attr(node, "href")?;
    if raw.len() > 4096 {
        return None;
    }
    let mut bytes = raw.bytes();
    let mut path = Vec::with_capacity(raw.len());
    while let Some(b) = bytes.next() {
        path.push(if b == b'%' {
            let hi = (bytes.next()? as char).to_digit(16)?;
            let lo = (bytes.next()? as char).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            b
        });
    }
    let path = String::from_utf8(path).ok()?;
    let path = path.trim_start_matches("./");
    if path.is_empty()
        || path.starts_with('/')
        || path.contains([':', '\\', '\0'])
        || path.split('/').any(|part| part == "..")
    {
        return None;
    }
    Some(path.into())
}

fn chart_path(frame: Node) -> Option<String> {
    let object = frame
        .children()
        .find(|n| n.has_tag_name((odt::DRAW, "object")))?;
    let path = package_path(object)?;
    Some(format!("{}/content.xml", path.trim_end_matches('/')))
}

fn transformed(mut pic: Picture, crop: [f32; 4], degrees: f32) -> Picture {
    if (degrees != 0. || crop != [0.; 4]) && degrees.is_finite() {
        if let Ok(png) = pages::raster_image(&pic.data, crop, degrees) {
            pic.data = png.into();
            let (s, c) = degrees.to_radians().sin_cos();
            let (w, h) = (pic.width as f32, pic.height as f32);
            pic.width = ((w * c.abs() + h * s.abs()).round() as i32).clamp(60, 31000);
            pic.height = ((h * c.abs() + w * s.abs()).round() as i32).clamp(60, 31000);
        }
    }
    pic
}

fn small_xml(zip: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>, name: &str) -> Option<String> {
    use std::io::Read;
    let file = zip.by_name(name).ok()?;
    if file.size() > 1024 * 1024 {
        return None;
    }
    let mut xml = String::new();
    file.take(1024 * 1024 + 1).read_to_string(&mut xml).ok()?;
    (xml.len() <= 1024 * 1024).then_some(xml)
}

impl Media {
    pub fn read_word(bytes: &[u8]) -> Result<Self> {
        use std::io::{Cursor, Read};
        let mut media = Self::default();
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
        let mut total = 0;
        for i in 0..zip.len() {
            let file = zip.by_index(i).map_err(|e| e.to_string())?;
            let name = file.name().map(|n| n.into_owned()).unwrap_or_default();
            if name.starts_with("word/_rels/") && name.ends_with(".xml.rels") {
                let mut s = String::new();
                file.take(4 * 1024 * 1024)
                    .read_to_string(&mut s)
                    .map_err(|e| e.to_string())?;
                let doc = roxmltree::Document::parse(&s).map_err(|e| e.to_string())?;
                for rel in doc.root_element().children() {
                    if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target"))
                    {
                        if rel
                            .attribute("Type")
                            .is_some_and(|s| s.ends_with("/hyperlink"))
                            && links::valid(target)
                        {
                            if name == "word/_rels/document.xml.rels" {
                                media.urls.insert(id.into(), target.into());
                            }
                        } else if rel.attribute("TargetMode") != Some("External") {
                            let links = if name == "word/_rels/document.xml.rels" {
                                &mut media.links
                            } else {
                                media
                                    .parts
                                    .entry(format!("word/{}", name[11..].trim_end_matches(".rels")))
                                    .or_default()
                            };
                            links.insert(
                                id.into(),
                                match target.strip_prefix('/') {
                                    Some(absolute) => absolute.into(),
                                    None => format!("word/{}", target.trim_start_matches("./")),
                                },
                            );
                        }
                    }
                }
            } else if name.starts_with("word/media/") {
                media.load_image(name, file, &mut total)?;
            }
        }
        // Caches are XML inside the package. Never resolve a chart's external workbook.
        let mut targets: Vec<_> = media
            .links
            .values()
            .filter(|path| {
                path.starts_with("word/charts/") || path.starts_with("word/diagrams/data")
            })
            .cloned()
            .collect();
        targets.sort();
        targets.dedup();
        for path in targets.into_iter().take(48) {
            let Some(xml) = small_xml(&mut zip, &path) else {
                continue;
            };
            let preview = if path.starts_with("word/charts/") {
                charts::word(&xml)
            } else {
                let drawing = roxmltree::Document::parse(&xml).ok().and_then(|d| {
                    let id = attr(named(d.root_element(), "dataModelExt")?, "relId")?;
                    media.links.get(id)
                });
                drawing.and_then(|name| {
                    let xml = small_xml(&mut zip, name)?;
                    let rels = small_xml(
                        &mut zip,
                        &format!("word/diagrams/_rels/{}.rels", name.rsplit('/').next()?),
                    )?;
                    charts::diagram(&xml, &rels, &media.files)
                })
            };
            if let Some(png) = preview {
                media.load_image(path, png.as_slice(), &mut total)?;
            }
        }
        Ok(media)
    }
    fn load_image(
        &mut self,
        name: String,
        file: impl std::io::Read,
        total: &mut usize,
    ) -> Result<()> {
        use std::io::Read;
        let mut data = vec![];
        file.take(32 * 1024 * 1024 + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        *total += data.len();
        if data.len() > 32 * 1024 * 1024 || *total > 64 * 1024 * 1024 {
            return Err("Embedded pictures exceed the editor limit.".into());
        }
        if let Some(placeable) = placeable(&data) {
            data = placeable;
        }
        if data.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a])
            || data.starts_with(b"GIF8")
            || data.starts_with(b"BM")
            || data.starts_with(b"II*\0")
            || data.starts_with(b"MM\0*")
        {
            if let Ok(png) = pages::raster_image(&data, [0.; 4], 0.0) {
                *total += png.len();
                if *total > 64 * 1024 * 1024 {
                    return Err("Embedded pictures exceed the editor limit.".into());
                }
                self.files.insert(name, png.into());
            }
        } else if supported(&data) {
            self.files.insert(name, data.into());
        } else if crate::jxl::is_jxl(&data) {
            if let Ok(png) = crate::jxl::to_png(&data) {
                *total += png.len();
                if *total > 64 * 1024 * 1024 {
                    return Err("Embedded pictures exceed the editor limit.".into());
                }
                self.files.insert(name.clone(), png.into());
                self.originals.insert(name, data.into());
            }
        }
        Ok(())
    }

    // Both content.xml and styles.xml resolve their image references from
    // the root of the package. Producers need not use the Pictures folder.
    pub fn read_odt(
        zip: &mut zip::ZipArchive<std::io::Cursor<&[u8]>>,
        docs: [&roxmltree::Document; 2],
    ) -> Result<Self> {
        let mut media = Self::default();
        let mut total = 0;
        let mut seen = HashSet::new();
        let mut images: Vec<Node> = docs
            .iter()
            .flat_map(|d| d.descendants())
            .filter(|n| n.has_tag_name((odt::DRAW, "image")))
            .collect();
        // A JPEG XL original is better than the copy beside it.
        images.sort_by_key(|n| !package_path(*n).is_some_and(|p| p.ends_with(".jxl")));
        for node in images {
            let Some(path) = package_path(node) else {
                continue;
            };
            // A frame can have its picture in several formats; one is enough.
            let had = |n: Node| n.has_tag_name((odt::DRAW, "image")) && package_path(n).is_some_and(|p| media.files.contains_key(&p));
            if node.parent().is_some_and(|f| f.children().any(|n| n != node && had(n))) || !seen.insert(path.clone()) {
                continue;
            }
            if let Ok(file) = zip.by_name(&path) {
                media.load_image(path, file, &mut total)?;
            }
        }
        // Prefer a document-supplied preview. For embedded charts without
        // one, use only the local XML data table. Never activate OLE objects.
        let mut attempted = HashSet::new();
        for frame in docs
            .iter()
            .flat_map(|d| d.descendants())
            .filter(|n| n.has_tag_name((odt::DRAW, "frame")))
        {
            if attempted.len() >= 32 {
                break;
            }
            if media.frame_data(frame).is_some() {
                continue;
            }
            let Some(path) = chart_path(frame) else {
                continue;
            };
            if !attempted.insert(path.clone()) {
                continue;
            }
            let Some(xml) = small_xml(zip, &path) else {
                continue;
            };
            let preview = charts::preview(&xml).or_else(|| {
                // A Writer object may itself hold a local embedded chart.
                let doc = roxmltree::Document::parse(&xml).ok()?;
                let inner = package_path(
                    doc.descendants()
                        .find(|n| n.has_tag_name((odt::DRAW, "object")))?,
                )?;
                let nested = format!(
                    "{}{}/content.xml",
                    path.strip_suffix("content.xml")?,
                    inner.trim_end_matches('/')
                );
                charts::preview(&small_xml(zip, &nested)?)
            });
            if let Some(png) = preview {
                media.load_image(path, png.as_slice(), &mut total)?;
            }
        }
        Ok(media)
    }
    /// A frame's picture, and the JPEG XL original when it came from one.
    fn frame_data(&self, frame: Node) -> Option<(&Arc<[u8]>, Option<&Arc<[u8]>>)> {
        frame
            .children()
            .filter(|n| n.has_tag_name((odt::DRAW, "image")))
            .filter_map(package_path)
            .find_map(|name| Some((self.files.get(&name)?, self.originals.get(&name))))
            .or_else(|| Some((self.files.get(&chart_path(frame)?)?, None)))
    }
    pub fn scoped(&self, path: &str) -> Self {
        Self {
            files: self.files.clone(),
            originals: self.originals.clone(),
            links: self.parts.get(path).cloned().unwrap_or_default(),
            ..Default::default()
        }
    }
    pub fn word(&self, n: Node) -> Vec<Picture> {
        let mut out = vec![];
        for anchor in n
            .descendants()
            .filter(|a| matches!(a.tag_name().name(), "anchor" | "inline"))
        {
            if anchor
                .ancestors()
                .take_while(|a| *a != n)
                .any(|a| docx::tag(a) == "p")
            {
                continue;
            }
            for blip in anchor
                .descendants()
                .filter(|a| matches!(a.tag_name().name(), "blip" | "chart" | "relIds"))
            {
                let Some(id) = attr(
                    blip,
                    match blip.tag_name().name() {
                        "chart" => "id",
                        "relIds" => "dm",
                        _ => "embed",
                    },
                ) else {
                    continue;
                };
                let Some(data) = self.links.get(id).and_then(|name| self.files.get(name)) else {
                    continue;
                };
                let extent = named(anchor, "extent");
                let size = |k| {
                    extent
                        .and_then(|e| attr(e, k))
                        .and_then(|s| s.parse::<i32>().ok())
                        .map(|v| v / 635)
                        .unwrap_or(2160)
                        .clamp(60, 31000)
                };
                let axis = |key| named(anchor, key);
                let offset = |key| {
                    axis(key)
                        .and_then(|h| named(h, "posOffset"))
                        .and_then(|v| v.text()?.parse::<i32>().ok())
                        .unwrap_or(0)
                        / 635
                };
                let right = axis("positionH")
                    .and_then(|h| named(h, "align"))
                    .and_then(|a| a.text())
                    == Some("right")
                    || offset("positionH") > 1800;
                let container = blip.parent().and_then(|a| a.parent()).unwrap_or(anchor);
                let deg = named(container, "xfrm")
                    .and_then(|n| attr(n, "rot"))
                    .and_then(|s| s.parse::<f32>().ok())
                    .unwrap_or_default()
                    / 60000.;
                let crop = ["l", "t", "r", "b"].map(|key| {
                    named(container, "srcRect")
                        .and_then(|c| attr(c, key))
                        .and_then(|s| s.parse::<f32>().ok())
                        .unwrap_or_default()
                        / 100000.
                });
                out.push(transformed(
                    Picture {
                        data: data.clone(),
                        width: size("cx"),
                        height: size("cy"),
                        right,
                        y: offset("positionV").clamp(0, 14400),
                        at: None,
                        original: None,
                    },
                    crop,
                    deg,
                ));
            }
        }
        out
    }
    pub fn odt(&self, n: Node, styles: &HashMap<(&str, &str), Node>) -> Vec<Picture> {
        let mut out = vec![];
        for frame in n.descendants().filter(|a| a.tag_name().name() == "frame") {
            if odt::is_para(n) && frame.ancestors().find(|a| odt::is_para(*a)) != Some(n) {
                continue;
            }
            let Some((data, original)) = self.frame_data(frame) else {
                continue;
            };
            let size = |k, default| {
                attr(frame, k)
                    .and_then(|v| odt::length(v, 0))
                    .unwrap_or(default)
                    .clamp(0, 31000)
            };
            let pos = attr(frame, "style-name")
                .and_then(|s| styles.get(&("graphic", s)))
                .and_then(|s| named(*s, "graphic-properties"))
                .and_then(|s| attr(s, "horizontal-pos"));
            let deg = attr(frame, "transform")
                .and_then(|s| s.split_once("rotate"))
                .and_then(|(_, s)| s.split_once('('))
                .and_then(|(_, s)| s.split_once(')'))
                .and_then(|(v, _)| v.trim().parse::<f32>().ok())
                .map(|v| -v.to_degrees())
                .unwrap_or_default();
            out.push(transformed(
                Picture {
                    data: data.clone(),
                    width: size("width", 2160).max(60),
                    height: size("height", 2160).max(60),
                    right: pos == Some("right") || size("x", 0) > 1800,
                    y: size("y", 0),
                    at: None,
                    original: original.cloned(),
                },
                [0.; 4],
                deg,
            ));
        }
        out
    }
}

impl Objects {
    pub fn new_grid(&mut self, t: Table) -> Result<String> {
        let text = projection(&t);
        let slot = self.store(nested(t).extra)?;
        Ok(format!("{}{text}", marker(slot)))
    }
    pub fn count(&self) -> usize {
        self.columns
            .or_else(|| self.entries.iter().find_map(|e| e.columns))
            .unwrap_or_default()
            .count
    }
}
#[cfg(windows)]
impl App {
    pub unsafe fn update_pictures(&self, entry: Extra) -> Result<()> {
        let pictures = entry.images.clone();
        let slot = self.objects.borrow_mut().store(entry)?;
        self.edit.get().replace_pictures(slot, &pictures)?;
        self.refresh_rules();
        Ok(())
    }
    pub unsafe fn preview_hint(&self) {
        self.note.replace("Preview   Ctrl+Shift+P".into());
        SetTimer(self.hwnd, 3, 6000, None);
    }
    pub unsafe fn layout_command(&self, id: u16) -> Result<()> {
        let e = self.edit.get();
        // Capture the page location before the modal picker takes focus.
        if id == PICTURE && self.in_notebook() {
            let target = self.typing_editor();
            let point = self.notebook_picture_point();
            match self.choose_picture() {
                Ok(Some(pic)) => return self.insert_notebook_picture(e, point, pic),
                result => {
                    // Cancelling must not discard an empty click-to-type point.
                    if target.0 != e.0 && self.edit.get().0 == e.0 && IsWindow(target.0) != 0 {
                        ShowWindow(target.0, SW_SHOWNA);
                        SetFocus(target.0);
                    }
                    return result.map(|_| ());
                }
            }
        }
        if matches!(id, REMOVE_PIC | SHRINK_PIC | GROW_PIC) && self.edit_placed_picture(id) {
            return Ok(());
        }
        match id {
            PREVIEW => {
                let Content::Document(doc) = self.capture("pdf")? else {
                    unreachable!()
                };
                return pages::preview(self, &doc);
            }
            ONE_COLUMN..=THREE_COLUMNS => {
                self.objects.borrow_mut().columns =
                    Some(Columns::new((id - ONE_COLUMN + 1) as usize, 360));
                e.msg(EM_SETMODIFY, 1, 0);
            }
            NESTED => {
                if let Some((cols, rows)) = self.nested_size() {
                    let Block::Table(t) = structure::table(cols, rows) else {
                        unreachable!()
                    };
                    let text = self.objects.borrow_mut().new_grid(t)?;
                    e.add_nested(&text)?;
                } else {
                    return Ok(());
                }
            }
            _ => {
                if e.inside_table() {
                    return Err(
                        "Anchor the floating picture to a paragraph outside the table.".into(),
                    );
                }
                let mut entry = self
                    .objects
                    .borrow()
                    .get(e.slot())
                    .cloned()
                    .unwrap_or_default();
                if entry.nested.is_some() {
                    return Err("Select an ordinary paragraph to anchor a picture.".into());
                }
                if id == PICTURE {
                    let Some(pic) = self.choose_picture()? else { return Ok(()) };
                    entry.images.push(pic);
                } else if let Some(pic) = entry.images.last_mut() {
                    match id {
                        FLOAT_SIDE => pic.right = !pic.right,
                        SHRINK_PIC | GROW_PIC => {
                            let change =
                                |n: i32| if id == GROW_PIC { n * 5 / 4 } else { n * 4 / 5 };
                            pic.width = change(pic.width).clamp(60, 31000);
                            pic.height = change(pic.height).clamp(60, 31000);
                        }
                        REMOVE_PIC => {
                            entry.images.pop();
                        }
                        _ => return Ok(()),
                    }
                }
                if matches!(id, SHRINK_PIC | GROW_PIC) && !entry.images.is_empty() {
                    // One step to undo, like dragging the corner.
                    let raw = e.raw_text()?;
                    let caret = (e.selection().start.max(0) as usize).min(raw.len());
                    let start = crate::edit::paragraph_start(&raw, caret);
                    let before = self.objects.borrow().get(e.slot()).cloned().unwrap_or_default();
                    self.resize_in_text(e, start + entry.images.len() - 1, before, entry);
                } else {
                    self.update_pictures(entry)?;
                }
                if self.in_notebook() { return Ok(()); }
            }
        }
        self.preview_hint();
        if id != NESTED {
            self.layout_command(PREVIEW)?;
        }
        Ok(())
    }
    unsafe fn choose_picture(&self) -> Result<Option<Picture>> {
        let mut path = vec![0u16; 32768];
        let filter = wide("Pictures (*.png, *.jpg, *.jpeg, *.jxl)\0*.png;*.jpg;*.jpeg;*.jxl\0");
        let mut ofn: OPENFILENAMEW = zeroed();
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as _;
        ofn.hwndOwner = self.hwnd;
        ofn.lpstrFile = path.as_mut_ptr();
        ofn.nMaxFile = path.len() as _;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST;
        if GetOpenFileNameW(&mut ofn) == 0 {
            return Ok(None);
        }
        let path = PathBuf::from(unwide(&path));
        if std::fs::metadata(&path).map_err(|e| e.to_string())?.len() > 32 * 1024 * 1024 {
            return Err("Choose a picture smaller than 32 MiB.".into());
        }
        pages::picture(std::fs::read(path).map_err(|e| e.to_string())?, true).map(Some)
    }
}

/// How much dragging a picture's corner by `by` scales a picture shown at
/// `size` pixels, keeping its shape and at least 16 pixels on a side.
pub fn resize_scale(size: (i32, i32), by: (i32, i32)) -> f64 {
    let (w, h) = (size.0.max(1) as f64, size.1.max(1) as f64);
    let s = ((w + by.0 as f64) / w).max((h + by.1 as f64) / h);
    s.max(16. / w.min(h))
}
