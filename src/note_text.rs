//! Writes a page back as an Obsidian note.
//!
//! A note holds more than the editor shows: tags, callouts, comments, how a
//! list is marked, where lines end. So a note is not made anew from the page.
//! Its text is read again into the same pieces as the page, and each piece
//! that says what it did stays as it is written. In a paragraph that was
//! edited, only the part that changed is written anew. What comes out is read
//! back, and where that isn't what the page says, more is escaped.
use crate::edit::{BOLD, ITALIC, STRIKE};
use crate::files::Result;
use crate::obsidian::{self, Mark, Note, CODE, QUOTE, TASK_DONE, TASK_OPEN};
use crate::odt::{Block, Font, Paragraph, Table};
use crate::onenote_write::merge::{alike, align};
use std::{collections::HashSet, ops::Range, path::Path, rc::Rc};

const CODED: u8 = 8;
/// Stands for a picture, whose link has this before how the note names it.
const OBJECT: char = '\u{fffc}';
pub const PICTURE: &str = "image:";

/// A character with its emphasis and link.
#[derive(Debug, Clone, PartialEq)]
struct Ch {
    c: char,
    s: u8,
    link: Option<Rc<str>>,
}
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Blank,
    Text,
    Heading(usize),
    List { ordered: bool },
    Code,
    Rule,
    Table,
}
type Cells = Vec<Vec<Vec<Ch>>>;
/// A paragraph, list item, code block, rule or table.
#[derive(Debug, Clone)]
struct Piece {
    kind: Kind,
    /// How far in it is, in steps of a list's or quote's indent.
    left: i32,
    chars: Vec<Ch>,
    rows: Cells,
    number: u64,
}
impl PartialEq for Piece {
    fn eq(&self, o: &Self) -> bool {
        self.kind == o.kind && self.left == o.left && self.chars == o.chars && self.rows == o.rows
    }
}
impl Piece {
    fn text(&self) -> String {
        if self.kind == Kind::Table {
            return self.rows.iter().flatten().map(|c| plain(c) + "\t").collect();
        }
        plain(&self.chars)
    }
}
fn plain(chars: &[Ch]) -> String {
    chars.iter().map(|c| c.c).collect()
}

/// A run's characters. Line breaks are `\n`.
fn run(font: &Font, text: &str, out: &mut Vec<Ch>) {
    let mut s = 0;
    for (effect, bit) in [(BOLD, 1), (ITALIC, 2), (STRIKE, 4)] {
        if font.effects & effect != 0 {
            s |= bit;
        }
    }
    if font.face == CODE {
        s |= CODED;
    }
    let link: Option<Rc<str>> = font.link.as_deref().map(Rc::from);
    out.extend(text.chars().filter(|c| *c != '\r').map(|c| Ch { c: if c == '\u{b}' { '\n' } else { c }, s, link: link.clone() }));
}
/// Spaces have the emphasis and link of what is on both sides, and none at
/// the ends of the text. Returns how many were taken from the start.
fn settle(chars: &mut Vec<Ch>) -> usize {
    while chars.last().is_some_and(|c| c.c.is_whitespace()) {
        chars.pop();
    }
    let start = chars.iter().take_while(|c| c.c.is_whitespace()).count();
    chars.drain(..start);
    let mut i = 0;
    while i < chars.len() {
        let end = i + chars[i..].iter().take_while(|c| c.c.is_whitespace()).count();
        if end > i {
            let (a, b) = (chars[i - 1].clone(), chars[end].clone());
            let link = if a.link == b.link { a.link } else { None };
            for c in &mut chars[i..end] {
                (c.s, c.link) = (a.s & b.s, link.clone());
            }
        }
        i = end + 1;
    }
    start
}

/// The page's pictures and files as the note names them; new ones are saved
/// in the vault first.
struct Names<'a> {
    note: &'a Note,
    root: &'a Path,
    used: Vec<bool>,
}
impl Names<'_> {
    fn picture(&mut self, pic: &crate::layout::Picture) -> Result<String> {
        let hash = obsidian::hash(pic.stored());
        let same = |i: &usize| self.note.pictures[*i].0 == hash;
        let all = 0..self.note.pictures.len();
        match all.clone().filter(same).find(|i| !self.used[*i]).or_else(|| all.rev().find(same)) {
            Some(i) => {
                self.used[i] = true;
                Ok(self.note.pictures[i].1.clone())
            }
            None => obsidian::save_picture(pic, self.note, self.root),
        }
    }
}

/// The pieces a block is: a table in a paragraph is one of its own.
fn pieces(b: &Block, names: &mut Option<Names>, out: &mut Vec<Piece>) -> Result<()> {
    match b {
        Block::Table(t) => out.push(table(t, names)?),
        Block::Para(p) => {
            if let Some(t) = &p.extra.nested {
                out.push(table(t, names)?);
            }
            let piece = paragraph(p, names)?;
            if p.extra.nested.is_none() || piece.kind != Kind::Blank {
                out.push(piece);
            }
        }
    }
    Ok(())
}
fn paragraph(p: &Paragraph, names: &mut Option<Names>) -> Result<Piece> {
    let mut chars = characters(p, names)?;
    let code = obsidian::is_code(p) && p.extra.images.is_empty();
    let kind = if chars.iter().all(|c| c.c.is_whitespace()) && p.layout.list == 0 {
        if p.layout.rule != 0 { Kind::Rule } else { Kind::Blank }
    } else if code {
        Kind::Code
    } else if p.layout.list > 0 {
        Kind::List { ordered: p.layout.list > 1 }
    } else {
        obsidian::heading(p).map_or(Kind::Text, Kind::Heading)
    };
    match kind {
        Kind::Code => {
            chars.iter_mut().for_each(|c| (c.s, c.link) = (0, None));
            while chars.last().is_some_and(|c| c.c == '\n') {
                chars.pop();
            }
        }
        _ => {
            if let Kind::Heading(_) = kind {
                chars.iter_mut().for_each(|c| c.s &= !1);
            }
            settle(&mut chars);
        }
    }
    let left = if matches!(kind, Kind::Rule | Kind::Blank) { 0 } else { (p.layout.left + 60).max(0) / 120 };
    Ok(Piece { kind, left, chars, rows: vec![], number: p.layout.list_start.max(1) as u64 })
}
fn characters(p: &Paragraph, names: &mut Option<Names>) -> Result<Vec<Ch>> {
    let mut chars = vec![];
    // Pictures stand at their place in the text.
    let mut pictures = vec![];
    if let Some(names) = names {
        for (i, pic) in p.extra.images.iter().enumerate() {
            let at = p.extra.placement.inline_at.get(i).copied().unwrap_or(0);
            pictures.push((at, format!("{PICTURE}{}", names.picture(pic)?)));
        }
        pictures.sort_by_key(|p| p.0);
    }
    let mut pictures = pictures.into_iter().peekable();
    let mut at = 0;
    let object = |link: String| Ch { c: OBJECT, s: 0, link: Some(link.into()) };
    for (font, text) in &p.runs {
        if let Some(a) = &font.attachment {
            if let Some(names) = names {
                if let Some(link) = obsidian::save_file(a, names.note, names.root)? {
                    run(&Font::default(), &link, &mut chars);
                }
            }
            at += text.len();
            continue;
        }
        let mut from = 0;
        while let Some((place, link)) = pictures.next_if(|p| p.0 <= at + text.len()) {
            let mut to = place.saturating_sub(at).max(from);
            while !text.is_char_boundary(to) {
                to -= 1;
            }
            run(font, &text[from..to], &mut chars);
            from = to;
            chars.push(object(link));
        }
        run(font, &text[from..], &mut chars);
        at += text.len();
    }
    chars.extend(pictures.map(|p| object(p.1)));
    Ok(chars)
}
fn table(t: &Table, names: &mut Option<Names>) -> Result<Piece> {
    let columns = t.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut rows = vec![];
    for (i, row) in t.rows.iter().enumerate() {
        let mut cells: Vec<Vec<Ch>> = vec![];
        for cell in row {
            let mut chars = vec![];
            for p in cell {
                let mut part = characters(p, names)?;
                // The header row's bold is the table's, not the text's.
                if i == 0 {
                    part.iter_mut().for_each(|c| c.s &= !1);
                }
                settle(&mut part);
                if !chars.is_empty() && !part.is_empty() {
                    chars.push(Ch { c: '\n', s: 0, link: None });
                }
                chars.extend(part);
            }
            // A cell is one line.
            let one = chars.into_iter().flat_map(|c| if c.c == '\n' { "<br>".chars().map(|c| Ch { c, s: 0, link: None }).collect() } else { vec![c] });
            cells.push(one.collect());
        }
        cells.resize(columns, vec![]);
        rows.push(cells);
    }
    Ok(Piece { kind: Kind::Table, left: 0, chars: vec![], rows, number: 1 })
}

/// A piece of the note's own text, and where it is written.
struct Written {
    piece: Piece,
    /// Its lines, without the last line's end.
    lines: Range<usize>,
    /// Where its marks end and its text begins, and where that ends.
    text: Range<usize>,
    /// Places the text can be cut at: characters before it, and where.
    cuts: Vec<(usize, usize)>,
    /// Its line breaks are plain ones, not Markdown's hard ones.
    soft: bool,
    /// What a code block's opening fence says.
    info: String,
    /// Bold that its kind of heading has anyway.
    base: u8,
}
impl Written {
    /// Whether a piece of the page says just this.
    fn says(&self, p: &Piece) -> bool {
        let w = &self.piece;
        w == p
            || self.base != 0
                && (w.kind, w.left, w.chars.len()) == (p.kind, p.left, p.chars.len())
                && w.chars.iter().zip(&p.chars).all(|(a, b)| (a.c, a.s, &a.link) == (b.c, b.s & !self.base, &b.link))
    }
}
struct Source {
    text: String,
    pieces: Vec<Written>,
    /// Pieces that share lines, as a list in a list's first line does.
    parts: Vec<Range<usize>>,
}
impl Source {
    fn read(text: &str, note: &Note) -> Self {
        let known: HashSet<&str> = note.pictures.iter().map(|p| p.1.as_str()).collect();
        let (blocks, marks) = obsidian::read_marked(text, &known);
        let mut list: Vec<Written> = vec![];
        for (b, m) in blocks.iter().zip(marks) {
            let mut found = vec![];
            // Without names nothing is saved, so nothing can fail.
            let _ = pieces(b, &mut None, &mut found);
            let Some(mut piece) = found.pop().filter(|p| p.kind != Kind::Blank) else { continue };
            let Mark { mut span, cuts, soft, info, minor } = m;
            // An indented list item can start at the line before.
            span.start += text[span.clone()].len() - text[span.clone()].trim_start().len();
            let mut end = span.end.min(text.len());
            while end > span.start && text[..end].ends_with(char::is_whitespace) {
                end -= text[..end].chars().next_back().map_or(1, char::len_utf8);
            }
            let lines = text[..span.start].rfind('\n').map_or(0, |i| i + 1)..text[end..].find('\n').map_or(text.len(), |i| end + i);
            let within = cuts.first().map_or(span.start, |c| c.1)..cuts.last().map_or(end, |c| c.1);
            // Spaces before the text aren't part of it.
            let lead = match b {
                Block::Para(p) => p.runs.iter().flat_map(|r| r.1.chars()).take_while(|c| c.is_whitespace()).count(),
                _ => 0,
            };
            let count = piece.chars.len();
            let cuts = cuts.into_iter().filter_map(|(i, at)| Some((i.checked_sub(lead)?, at))).filter(|c| c.0 <= count).collect();
            let base = minor as u8;
            piece.chars.iter_mut().for_each(|c| c.s &= !base);
            list.push(Written { piece, lines, text: within, cuts, soft, info, base });
        }
        let mut parts: Vec<Range<usize>> = vec![];
        for i in 0..list.len() {
            match parts.last_mut() {
                Some(last) if list[i].lines.start < list[last.end - 1].lines.end.max(list[last.start].lines.end) + 1 => last.end = i + 1,
                _ => parts.push(i..i + 1),
            }
        }
        Self { text: text.to_owned(), pieces: list, parts }
    }
    fn part_lines(&self, k: usize) -> Range<usize> {
        let of = &self.pieces[self.parts[k].clone()];
        of[0].lines.start..of.iter().map(|w| w.lines.end).max().unwrap_or(of[0].lines.end)
    }
    /// What is between part `k` and the one before it: empty lines, and what
    /// the page doesn't show, such as front matter and link addresses.
    fn gap(&self, k: usize) -> &str {
        let from = if k == 0 { 0 } else { self.part_lines(k - 1).end };
        let to = if k == self.parts.len() { self.text.len() } else { self.part_lines(k).start };
        &self.text[from..to.max(from)]
    }
}
fn hidden(gap: &str) -> String {
    let shown = |line: &&str| !line.trim_matches(|c: char| c == '>' || c.is_whitespace()).is_empty();
    if gap.lines().any(|l| shown(&l)) { gap.trim_matches('\n').to_owned() } else { String::new() }
}

/// Paragraphs of code in a row are one block, with the empty ones between
/// them, unless they were several in the note.
fn join_code(now: Vec<Piece>, source: &Source) -> Vec<Piece> {
    let was: Vec<String> = source.pieces.iter().filter(|w| w.piece.kind == Kind::Code).map(|w| w.piece.text()).collect();
    let is: Vec<String> = now.iter().filter(|p| p.kind == Kind::Code).map(Piece::text).collect();
    let from = align(was.len(), is.len(), |i, j| if was[i] == is[j] { 1. } else { 0.05 + 0.9 * alike(&was[i], &is[j]) });
    let mut out: Vec<Piece> = vec![];
    let (mut n, mut blank, mut named) = (0, 0, false);
    for p in now {
        match p.kind {
            Kind::Blank => blank += 1,
            Kind::Code => {
                let own = from[n].is_some();
                n += 1;
                match out.last_mut() {
                    Some(last) if last.kind == Kind::Code && last.left == p.left && !(own && named) => {
                        last.chars.extend((0..=blank).map(|_| Ch { c: '\n', s: 0, link: None }));
                        last.chars.extend(p.chars);
                        named |= own;
                    }
                    _ => {
                        named = own;
                        out.push(p);
                    }
                }
                blank = 0;
            }
            _ => {
                blank = 0;
                out.push(p);
            }
        }
    }
    out
}

/// A file's text without the mark some begin with, and with Unix line ends.
pub fn plain_lines(text: &str) -> String {
    text.trim_start_matches('\u{feff}').replace("\r\n", "\n")
}
/// Writes a page as the text of its note. New pictures and files are saved in
/// the vault.
pub fn write(blocks: &[Block], note: &Note, root: &Path) -> Result<String> {
    let mark = if note.text.starts_with('\u{feff}') { "\u{feff}" } else { "" };
    let windows = note.text.contains("\r\n");
    let text = plain_lines(&note.text);
    let source = Source::read(&text, note);
    let mut names = Some(Names { note, root, used: vec![false; note.pictures.len()] });
    let mut now = vec![];
    for b in blocks {
        pieces(b, &mut names, &mut now)?;
    }
    let now = join_code(now, &source);
    let (mut now, from) = match_up(now, &source);
    for (p, f) in now.iter_mut().zip(&from).filter(|(_, f)| f.is_none_or(|f| !f.1)) {
        let was = f.map_or_else(String::new, |f| source.pieces[f.0].piece.text());
        p.rows.iter_mut().flatten().chain([&mut p.chars]).for_each(|c| typed_links(c, &was));
    }
    let mut levels = vec![0; now.len()];
    let mut settled = vec![false; now.len()];
    let known: Vec<String> = now.iter().flat_map(|p| p.chars.iter().chain(p.rows.iter().flatten().flatten())).filter(|c| c.c == OBJECT).filter_map(|c| c.link.as_deref()?.strip_prefix(PICTURE).map(str::to_owned)).collect();
    let known: HashSet<&str> = known.iter().map(String::as_str).collect();
    let out = loop {
        let out = Writer { source: &source, now: &now, from: &from, levels: &levels, out: String::new(), indents: vec![] }.all();
        let (blocks, marks) = obsidian::read_marked(&out, &known);
        let mut back = vec![];
        for (b, m) in blocks.iter().zip(&marks) {
            let at = back.len();
            let _ = pieces(b, &mut None, &mut back);
            back[at..].iter_mut().flat_map(|p: &mut Piece| &mut p.chars).for_each(|c| c.s &= !(m.minor as u8));
        }
        back.retain(|p| p.kind != Kind::Blank);
        // The first that doesn't say what the page does is escaped more.
        // Items of a list are as far in, beside the one above, as they were.
        let step = |l: &[Piece], j: usize| {
            let list = |p: &&Piece| matches!(p.kind, Kind::List { .. });
            Some(l.get(j).filter(list)?.left.cmp(&l.get(j.checked_sub(1)?).filter(list)?.left))
        };
        let wrong = (0..now.len()).find(|&j| !settled[j] && back.get(j).is_none_or(|b| b.chars != now[j].chars || b.rows != now[j].rows || step(&back, j) != step(&now, j)));
        let Some(j) = wrong else { break out };
        // One that is written as it was can read as something else when what
        // was above it is gone, as the items below a list item do.
        let near = || (0..=j).rev().take(2).filter(|&j| levels[j] < LEVELS);
        let own = |j: &usize| from[*j].is_some_and(|f| f.1);
        match near().find(|j| !own(j)).or_else(|| near().find(|&k| k == j)) {
            Some(j) => levels[j] += 1,
            None => settled[j] = true,
        }
    };
    let mut out = out;
    if !out.is_empty() && !out.ends_with('\n') && (text.is_empty() || text.ends_with('\n')) {
        out.push('\n');
    }
    if out.is_empty() {
        out.push('\n');
    }
    if windows {
        out = out.replace('\n', "\r\n");
    }
    Ok(format!("{mark}{out}"))
}
/// How much is tried: the change alone, that with all escaped, the whole
/// paragraph, and that with all escaped.
const LEVELS: usize = 3;

/// Which piece of the note each piece of the page is, and whether it says the
/// same still.
type From = Option<(usize, bool)>;
fn match_up(mut now: Vec<Piece>, source: &Source) -> (Vec<Piece>, Vec<From>) {
    let was: Vec<String> = source.pieces.iter().map(|w| w.piece.text()).collect();
    let is: Vec<String> = now.iter().map(Piece::text).collect();
    let from = align(was.len(), now.len(), |i, j| {
        let (a, b) = (&source.pieces[i].piece, &now[j]);
        let table = |p: &Piece| p.kind == Kind::Table;
        if source.pieces[i].says(b) {
            1.
        } else if table(a) != table(b) || (a.kind == Kind::Rule) != (b.kind == Kind::Rule) || (a.kind == Kind::Code) != (b.kind == Kind::Code) {
            0.
        } else {
            let like = alike(&was[i], &is[j]);
            if table(a) || a.kind == Kind::Code { 0.1 + 0.8 * like } else if like > 0.35 { 0.9 * like } else { 0. }
        }
    });
    // Pieces with other words altogether are still the ones that were there
    // when the same number of them is between two that are known.
    let mut from = from;
    let (mut i, mut j) = (0, 0);
    while j < now.len() {
        let next = (j..now.len()).find(|&k| from[k].is_some()).unwrap_or(now.len());
        let last = from.get(next).copied().flatten().unwrap_or(was.len());
        if next - j == last - i {
            for n in 0..next - j {
                let (a, b) = (&source.pieces[i + n].piece, &now[j + n]);
                from[j + n] = (a.kind == b.kind && a.left == b.left).then_some(i + n);
            }
        }
        (i, j) = (last + 1, next + 1);
    }
    let mut from: Vec<From> = from.into_iter().enumerate().map(|(j, i)| i.map(|i| (i, source.pieces[i].says(&now[j])))).collect();
    for (p, f) in now.iter_mut().zip(&from) {
        if let Some((i, _)) = f {
            p.chars.iter_mut().for_each(|c| c.s &= !source.pieces[*i].base);
        }
    }
    // Pieces that share lines stay together, with one of them edited at
    // most, or are written one by one.
    for part in source.parts.iter().filter(|p| p.len() > 1) {
        let first = from.iter().position(|f| f.is_some_and(|f| part.contains(&f.0)));
        let same = |j: usize, i: usize| {
            let (a, b) = (&source.pieces[i].piece, now.get(j)?);
            from[j].filter(|f| f.0 == i && a.kind == b.kind && a.left == b.left && (f.1 || a.kind != Kind::Table)).map(|f| f.1)
        };
        let found: Option<Vec<bool>> = first.and_then(|j| part.clone().enumerate().map(|(n, i)| same(j + n, i)).collect());
        let whole = found.is_some_and(|f| f.iter().filter(|s| !**s).count() <= 1);
        if !whole {
            from.iter_mut().filter(|f| f.is_some_and(|f| part.contains(&f.0))).for_each(|f| *f = None);
        }
    }
    // A new paragraph's pictures go on lines of their own, and an empty list
    // item that isn't the note's goes.
    let (mut pieces, mut out) = (vec![], vec![]);
    for (p, f) in now.into_iter().zip(from) {
        let picture = |c: &Ch| c.c == OBJECT;
        let own = f.is_none() && matches!(p.kind, Kind::Text | Kind::Heading(_)) && p.chars.iter().any(picture) && !p.chars.iter().all(picture);
        if own {
            let lead = p.chars.iter().take_while(|c| picture(c) || c.c.is_whitespace()).count();
            let trail = p.chars[lead..].iter().rev().take_while(|c| picture(c) || c.c.is_whitespace()).count();
            let end = p.chars.len() - trail;
            let alone = |c: &Ch| Piece { kind: Kind::Text, chars: vec![c.clone()], ..p.clone() };
            pieces.extend(p.chars[..lead].iter().filter(|c| picture(c)).map(alone));
            let mut chars = p.chars[lead..end].to_vec();
            settle(&mut chars);
            pieces.push(Piece { chars, ..p.clone() });
            pieces.extend(p.chars[end..].iter().filter(|c| picture(c)).map(alone));
        } else if f.is_some() || !p.chars.is_empty() || !p.rows.is_empty() || p.kind == Kind::Rule {
            pieces.push(p);
        }
        while out.len() < pieces.len() {
            out.push(f);
        }
    }
    (pieces, out)
}

/// A link to a note typed as Obsidian writes it, `[[note]]`, is one, unless
/// the text had it before.
fn typed_links(chars: &mut Vec<Ch>, was: &str) {
    let mut i = 0;
    while i + 4 < chars.len() {
        let free = |c: &Ch| c.link.is_none() && c.s & CODED == 0 && !matches!(c.c, '\n' | OBJECT);
        let is = |k: usize, m: char| chars.get(k..k + 2).is_some_and(|c| c.iter().all(|c| c.c == m && free(c)));
        let embed = i > 0 && chars[i - 1].c == '!';
        let end = if is(i, '[') && !embed { (i + 2..chars.len()).take_while(|&k| free(&chars[k]) && chars[k].c != '[').find(|&k| is(k, ']')) } else { None };
        let Some(end) = end.filter(|&e| e > i + 2) else {
            i += 1;
            continue;
        };
        let inside = plain(&chars[i + 2..end]);
        if was.contains(&format!("[[{inside}]]")) {
            i = end + 2;
            continue;
        }
        let (target, label) = inside.split_once('|').unwrap_or((&inside, &inside));
        let link: Rc<str> = format!("wiki:{target}").into();
        let s = chars[i].s;
        let label: Vec<Ch> = label.chars().map(|c| Ch { c, s, link: Some(link.clone()) }).collect();
        let n = label.len();
        chars.splice(i..end + 2, label);
        i += n;
    }
}

struct Writer<'a> {
    source: &'a Source,
    now: &'a [Piece],
    from: &'a [From],
    levels: &'a [usize],
    out: String,
    /// How the list items above are written, by how far in they are: that,
    /// what is before the mark, and how wide it is with the mark.
    indents: Vec<(i32, String, String)>,
}
impl Writer<'_> {
    fn all(mut self) -> String {
        let parts = &self.source.parts;
        let part_of = |i: usize| parts.iter().position(|p| p.contains(&i)).unwrap_or(0);
        // The next gap to write, and whether what was written last is the
        // part before it.
        let (mut gap, mut follows) = (0, true);
        let mut j = 0;
        while j < self.now.len() {
            let part = self.from[j].map(|f| part_of(f.0));
            match part {
                Some(k) if follows && k == gap => self.out.push_str(self.source.gap(k)),
                _ => {
                    if gap == 0 {
                        let first = self.source.gap(0);
                        self.out.push_str(first);
                        if !first.is_empty() && !first.ends_with('\n') {
                            self.out.push('\n');
                        }
                        gap = 1;
                    }
                    let until = part.map_or(gap, |k| k + 1).max(gap);
                    self.keep_hidden(gap..until);
                    self.separate(j, part);
                }
            }
            let shared = part.is_some_and(|k| parts[k].len() > 1);
            match (part, self.from[j]) {
                (Some(k), Some((_, same))) if same && self.levels[j] == 0 || shared => {
                    let (n, lines) = (parts[k].len(), self.source.part_lines(k));
                    let source = &self.source.text;
                    let change = (j..j + n).find_map(|j| {
                        let w = &self.source.pieces[self.from[j].filter(|f| !f.1)?.0];
                        Some((w.lines.clone(), self.edited(w, j)?))
                    });
                    match change {
                        Some((at, text)) => self.out.push_str(&format!("{}{text}{}", &source[lines.start..at.start], &source[at.end..lines.end])),
                        None => self.out.push_str(&source[lines]),
                    }
                    for i in j..j + n {
                        self.remember(i);
                    }
                    j += n;
                }
                (_, from) => {
                    let edited = from.filter(|f| !f.1).and_then(|(i, _)| self.edited(&self.source.pieces[i], j));
                    let text = edited.unwrap_or_else(|| self.new_piece(j));
                    self.out.push_str(&text);
                    self.remember_new(j, &text);
                    j += 1;
                }
            }
            if let Some(k) = part {
                gap = k + 1;
            }
            follows = part.is_some();
        }
        if follows && gap == parts.len() {
            let last = self.source.gap(gap).to_owned();
            self.out.push_str(&last);
        } else {
            self.keep_hidden(gap..parts.len() + 1);
        }
        self.out
    }
    /// What the page doesn't show stays when the pieces around it are gone.
    fn keep_hidden(&mut self, gaps: Range<usize>) {
        for k in gaps {
            let text = hidden(self.source.gap(k));
            if !text.is_empty() {
                self.end_paragraph();
                self.out.push_str(&text);
                self.out.push_str("\n\n");
            }
        }
    }
    fn end_paragraph(&mut self) {
        if !self.out.is_empty() {
            let end = self.out.trim_end_matches('\n').len();
            self.out.truncate(end);
            self.out.push_str("\n\n");
        }
    }
    /// What goes between a piece and the one before it.
    fn separate(&mut self, j: usize, part: Option<usize>) {
        if self.out.is_empty() || self.out.ends_with("\n") {
            return;
        }
        let list = |p: &Piece| matches!(p.kind, Kind::List { .. });
        let before = j.checked_sub(1).map(|i| &self.now[i]);
        let p = &self.now[j];
        // One of the note's own keeps its empty line, as before another list.
        let apart = part.filter(|&k| k > 0).is_some_and(|k| self.source.gap(k).starts_with("\n\n"));
        if !apart && before.is_some_and(|b| list(b) && list(p)) {
            self.out.push('\n');
        } else if before.is_some_and(|b| b.kind == Kind::Text && p.kind == Kind::Text && b.left == p.left && quote(p.left) > 0) && !self.in_item(j) {
            let marks = ">".repeat(quote(p.left));
            self.out.push_str(&format!("\n{marks}\n"));
        } else {
            self.out.push_str("\n\n");
        }
    }
    /// Whether it goes on with the list item above it.
    fn in_item(&self, j: usize) -> bool {
        self.now[j].kind != Kind::Code && !matches!(self.now[j].kind, Kind::List { .. }) && self.now[j].left > 0 && self.indents.iter().any(|i| i.0 == self.now[j].left)
    }
    fn remember(&mut self, j: usize) {
        let Some((i, _)) = self.from[j] else { return };
        let w = &self.source.pieces[i];
        let prefix = self.source.text[w.lines.start..w.text.start.max(w.lines.start)].to_owned();
        self.remember_prefix(j, &prefix);
    }
    fn remember_new(&mut self, j: usize, text: &str) {
        // As far as the mark and the space after it.
        let marks = text.find(|c: char| !(c.is_whitespace() || c == '>')).unwrap_or(0);
        let end = text[marks..].find(' ').map_or(text.len(), |i| marks + i + 1);
        self.remember_prefix(j, &text[..end].to_owned());
    }
    fn remember_prefix(&mut self, j: usize, prefix: &str) {
        let p = &self.now[j];
        if let Kind::List { .. } = p.kind {
            let marks = prefix.find(|c: char| !(c.is_whitespace() || c == '>')).unwrap_or(prefix.len());
            self.indents.retain(|i| i.0 < p.left);
            self.indents.push((p.left, prefix[..marks].to_owned(), prefix.to_owned()));
        } else if !self.in_item(j) {
            self.indents.clear();
        }
    }

    /// A piece whose text was changed, with its marks and the rest as they
    /// are. None if it has to be written anew.
    fn edited(&self, w: &Written, j: usize) -> Option<String> {
        let (p, level) = (&self.now[j], self.levels[j]);
        let source = &self.source.text;
        if p.kind != w.piece.kind || p.left != w.piece.left {
            return None;
        }
        let prefix = &source[w.lines.start..w.text.start.max(w.lines.start)];
        let rest = more_lines(prefix);
        match p.kind {
            Kind::Table => return self.edited_table(w, p, level),
            Kind::Code => return Some(self.edited_code(w, p)),
            _ => {}
        }
        let brk = if w.soft { format!("\n{rest}") } else { format!("  \n{rest}") };
        let full = level % 2 == 1;
        let tail = &source[w.text.end..w.lines.end.max(w.text.end)];
        if level >= 2 || w.cuts.is_empty() {
            let space = if prefix.is_empty() || prefix.ends_with(char::is_whitespace) { "" } else { " " };
            return Some(format!("{prefix}{space}{}{tail}", inline(&p.chars, full, 0..p.chars.len(), &brk)));
        }
        let (was, is) = (&w.piece.chars, &p.chars);
        let same = was.iter().zip(is).take_while(|(a, b)| a == b).count();
        let left = was.len().min(is.len()) - same;
        let after = was.iter().rev().zip(is.iter().rev()).take(left).take_while(|(a, b)| a == b).count();
        let a = w.cuts.iter().rev().find(|c| c.0 <= same)?;
        let b = w.cuts.iter().filter(|c| c.0 >= was.len() - after && c.0 >= a.0).min_by_key(|c| (c.0, std::cmp::Reverse(c.1)));
        let (end, to) = b.map_or((w.text.end, is.len()), |b| (b.1, is.len() - (was.len() - b.0)));
        if to < a.0 || end < a.1 {
            return None;
        }
        Some(format!("{}{}{}", &source[w.lines.start..a.1], inline(is, full, a.0..to, &brk), &source[end..w.lines.end.max(end)]))
    }
    /// A table with its other rows, and how its columns are aligned, as they
    /// are.
    fn edited_table(&self, w: &Written, p: &Piece, level: usize) -> Option<String> {
        let lines: Vec<&str> = self.source.text[w.lines.clone()].split('\n').collect();
        let was = &w.piece.rows;
        if lines.len() != was.len() + 1 || was.first()?.len() != p.rows.first()?.len() {
            return None;
        }
        let prefix = &self.source.text[w.lines.start..w.text.start.max(w.lines.start)];
        let rest = more_lines(prefix);
        let from = align(was.len(), p.rows.len(), |i, j| (was[i] == p.rows[j]) as u8 as f32);
        let mut out = vec![];
        for (j, row) in p.rows.iter().enumerate() {
            out.push(match from[j] {
                // The first line is the header's.
                Some(i) if (i == 0) == (j == 0) => lines[if i == 0 { 0 } else { i + 1 }].to_owned(),
                _ => format!("{}{}", if j == 0 { prefix } else { &rest }, table_row(row, level > 0)),
            });
            if j == 0 {
                out.push(lines[1].to_owned());
            }
        }
        Some(out.join("\n"))
    }
    fn edited_code(&self, w: &Written, p: &Piece) -> String {
        let source = &self.source.text;
        let prefix = &source[w.lines.start..w.text.start.max(w.lines.start)];
        let rest = more_lines(prefix);
        let text = p.text();
        let first = source[w.text.start..w.lines.end].lines().next().unwrap_or_default();
        let mark = first.chars().next().filter(|c| matches!(c, '`' | '~'));
        let Some(mark) = mark else {
            // Indented code.
            let indent = &source[w.lines.start..][..source[w.lines.clone()].len() - source[w.lines.clone()].trim_start_matches(['>', ' ', '\t']).len()];
            return text.split('\n').map(|l| format!("{indent}{l}")).collect::<Vec<_>>().join("\n");
        };
        let marks = first.chars().take_while(|c| *c == mark).count();
        let need = longest(&text, mark) + 1;
        let fence = mark.to_string().repeat(marks.max(need));
        let mut out = format!("{prefix}{fence}{}", &first[marks..]);
        for l in text.split('\n') {
            out.push('\n');
            out.push_str(if l.is_empty() { rest.trim_end() } else { &rest });
            out.push_str(l);
        }
        out.push_str(&format!("\n{rest}{fence}"));
        out
    }

    /// A piece the note doesn't have yet.
    fn new_piece(&self, j: usize) -> String {
        let (p, full) = (&self.now[j], self.levels[j] % 2 == 1);
        let whole = 0..p.chars.len();
        let end = if self.from[j].is_some_and(|f| self.source.pieces[f.0].soft) { "" } else { "  " };
        let item = self.in_item(j);
        let marks = match self.indents.iter().find(|i| i.0 == p.left) {
            Some(i) if item => more_lines(&i.2),
            _ if matches!(p.kind, Kind::Text | Kind::Heading(_) | Kind::Code) => "> ".repeat(quote(p.left)),
            _ => String::new(),
        };
        match p.kind {
            Kind::Blank => String::new(),
            Kind::Rule => "---".into(),
            Kind::Text => marks.clone() + &inline(&p.chars, full, whole, &format!("{end}\n{marks}")),
            Kind::Heading(n) => format!("{marks}{} {}", "#".repeat(n), inline(&p.chars, full, whole, " ")),
            Kind::Code => {
                let text = p.text();
                let was = self.from[j].map_or("", |f| self.source.pieces[f.0].info.as_str());
                let mark = if was.contains('`') { '~' } else { '`' };
                let fence = mark.to_string().repeat((longest(&text, mark) + 1).max(3));
                let lines: String = text.split('\n').map(|l| format!("{}{l}\n", if l.is_empty() { marks.trim_end() } else { &marks })).collect();
                format!("{marks}{fence}{was}\n{lines}{marks}{fence}")
            }
            Kind::Table => {
                let columns = p.rows.first().map_or(1, Vec::len);
                let mut lines: Vec<String> = p.rows.iter().map(|r| table_row(r, full)).collect();
                lines.insert(1, format!("|{}", " --- |".repeat(columns)));
                lines.join("\n")
            }
            Kind::List { ordered } => {
                let near = self.indents.iter().find(|i| i.0 == p.left);
                let above = self.indents.iter().rev().find(|i| i.0 < p.left);
                let indent = match (near, above) {
                    (Some(i), _) => i.1.clone(),
                    (None, Some(i)) => more_lines(&i.2),
                    // Further in than anything above it would be code.
                    _ => String::new(),
                };
                let used = near.map_or("", |i| i.2[i.1.len()..].trim());
                let number = used.trim_end_matches(['.', ')']).parse::<u64>().ok();
                let mark = match (ordered, number) {
                    (true, Some(n)) => format!("{}{}", n + 1, &used[used.len() - 1..]),
                    (true, None) => format!("{}.", p.number),
                    (false, None) if matches!(used.chars().next(), Some('-' | '*' | '+')) => used[..1].to_owned(),
                    _ => "-".into(),
                };
                let prefix = format!("{indent}{mark} ");
                let brk = format!("{end}\n{}", more_lines(&prefix));
                // One that is only moved keeps its text as it is written.
                let own = self.from[j].filter(|f| f.1).map(|f| &self.source.pieces[f.0]);
                let own = own.map(|w| &self.source.text[w.text.start..w.lines.end]).filter(|t| !t.contains('\n') && !p.chars.is_empty());
                prefix + &own.map_or_else(|| inline(&p.chars, full, whole, &brk), str::to_owned)
            }
        }
    }
}
/// How deep a quote is that is so far in.
fn quote(left: i32) -> usize {
    if left <= 0 { 0 } else { ((left * 120) / QUOTE).max(1) as usize }
}
/// What the other lines of a piece begin with: quote marks as they are, and
/// spaces as wide as a list's mark.
fn more_lines(prefix: &str) -> String {
    prefix.chars().map(|c| if c == '>' || c.is_whitespace() { c } else { ' ' }).collect()
}
/// The most of these marks a line of code begins with.
fn longest(code: &str, mark: char) -> usize {
    let long = code.lines().map(|l| l.trim_start().chars().take_while(|c| *c == mark).count()).max().unwrap_or(0);
    if long < 3 { 0 } else { long }
}
fn table_row(row: &[Vec<Ch>], full: bool) -> String {
    let cells: String = row.iter().map(|c| format!(" {} |", inline(c, full, 0..c.len(), "<br>").replace('|', "\\|"))).collect();
    format!("|{cells}")
}

/// Characters `at` of a text as Markdown, with `brk` for a line break. With
/// `full`, what Markdown would read as something else is escaped, except for
/// what Obsidian gives a meaning.
fn inline(chars: &[Ch], full: bool, at: Range<usize>, brk: &str) -> String {
    let mut w = Inline { chars, full, kept: if full { kept(chars) } else { vec![] }, brk, out: String::new(), open: vec![] };
    let mut i = at.start;
    // A task's box is written as in Markdown.
    if i == 0 {
        for (shown, task) in [(TASK_DONE, "[x] "), (TASK_OPEN, "[ ] ")] {
            if chars.first().is_some_and(|c| shown.starts_with(c.c)) {
                w.out.push_str(task);
                i = if chars.get(1).is_some_and(|c| c.c == ' ') { 2 } else { 1 };
            }
        }
    }
    while i < at.end {
        let c = &chars[i];
        if let Some(link) = &c.link {
            let end = (i..at.end).find(|&k| chars[k].link != c.link).unwrap_or(at.end);
            if let Some(picture) = link.strip_prefix(PICTURE) {
                w.out.push_str(picture);
                i += 1;
                continue;
            }
            let all = chars[i..end].iter().fold(15, |s, c| s & c.s);
            w.style(all & !CODED);
            let label = plain(&chars[i..end]);
            if let Some(target) = link.strip_prefix("wiki:") {
                w.out.push_str(&if label == target { format!("[[{target}]]") } else { format!("[[{target}|{label}]]") });
            } else if label == **link && link.contains(':') && !link.contains([' ', '<', '>']) {
                w.out.push_str(&format!("<{link}>"));
            } else {
                let inside: Vec<Ch> = chars[i..end].iter().map(|c| Ch { c: c.c, s: c.s & !(all & !CODED), link: None }).collect();
                w.out.push_str(&format!("[{}]({})", inline(&inside, full, 0..inside.len(), brk), link.replace(' ', "%20").replace(')', "%29")));
            }
            i = end;
            continue;
        }
        w.style(c.s & !CODED);
        if c.s & CODED != 0 {
            let end = (i..at.end).find(|&k| chars[k].s != c.s || chars[k].link.is_some()).unwrap_or(at.end);
            let code = plain(&chars[i..end]);
            let ticks = "`".repeat((1..).find(|n| !code.split(|c| c != '`').any(|t| t.len() == *n)).unwrap_or(1));
            let space = if code.starts_with('`') || code.ends_with('`') { " " } else { "" };
            w.out.push_str(&format!("{ticks}{space}{code}{space}{ticks}"));
            i = end;
            continue;
        }
        w.character(i);
        i += 1;
    }
    w.style(0);
    w.out
}
struct Inline<'a> {
    chars: &'a [Ch],
    full: bool,
    kept: Vec<Range<usize>>,
    brk: &'a str,
    out: String,
    open: Vec<(u8, &'static str)>,
}
impl Inline<'_> {
    /// Ends the emphasis that `s` doesn't have, and begins what it does.
    fn style(&mut self, s: u8) {
        if let Some(i) = self.open.iter().position(|o| o.0 & s == 0) {
            for (_, mark) in self.open.drain(i..).rev() {
                self.out.push_str(mark);
            }
        }
        for (bit, mark) in [(1, "**"), (4, "~~"), (2, "*")] {
            if s & bit != 0 && !self.open.iter().any(|o| o.0 == bit) {
                let mark = if bit == 2 && self.full && self.out.ends_with('*') { "_" } else { mark };
                self.out.push_str(mark);
                self.open.push((bit, mark));
            }
        }
    }
    fn character(&mut self, i: usize) {
        let c = self.chars[i].c;
        if c == '\n' {
            return self.out.push_str(self.brk);
        }
        if self.full && !self.kept.iter().any(|k| k.contains(&i)) && self.means_something(i) {
            self.out.push('\\');
        }
        self.out.push(c);
    }
    /// Whether Markdown could read this character as a mark.
    fn means_something(&self, i: usize) -> bool {
        let c = self.chars[i].c;
        let at = |k: Option<usize>| k.and_then(|k| self.chars.get(k)).map(|c| c.c);
        let (before, after) = (at(i.checked_sub(1)), at(Some(i + 1)));
        let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
        let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
        let start = self.chars[..i].iter().rev().take_while(|c| c.c != '\n').all(|c| c.c.is_whitespace());
        match c {
            '\\' => after.is_none_or(|c| c.is_ascii_punctuation() || c == '\n'),
            '`' | '[' | ']' => true,
            '*' => start || !(space(before) && space(after)),
            '_' => !(word(before) && word(after)),
            '~' => before == Some('~') || after == Some('~') || !(space(before) && space(after)),
            '<' => after.is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')),
            '&' => after.is_some_and(|c| c.is_ascii_alphabetic() || c == '#'),
            '$' => true,
            '#' => start && self.chars[i..].iter().find(|c| c.c != '#').is_none_or(|c| c.c.is_whitespace()),
            '>' | '=' | '|' => start,
            '-' | '+' => start,
            '.' | ')' => {
                let line = self.chars[..i].iter().rev().take_while(|c| c.c != '\n').collect::<Vec<_>>();
                space(after) && !line.is_empty() && line.iter().all(|c| c.c.is_ascii_digit())
            }
            _ => false,
        }
    }
}
/// Where a text has what Obsidian gives a meaning of its own: embeds and
/// links to notes, footnotes, a callout's kind, formulas and HTML. Tags and
/// the like need no escaping.
fn kept(chars: &[Ch]) -> Vec<Range<usize>> {
    let text: Vec<char> = chars.iter().map(|c| if c.link.is_none() && c.s & CODED == 0 { c.c } else { OBJECT }).collect();
    let mut out: Vec<Range<usize>> = vec![];
    let mut i = 0;
    while i < text.len() {
        let rest: String = text[i..].iter().take(2000).collect();
        // A line's end ends all of these but formulas.
        let line = rest.split('\n').next().unwrap_or_default();
        let until = |s: &str, from: usize, end: &str| s.get(from..)?.find(end).filter(|n| *n > 0).map(|n| from + n + end.len());
        let n = if line.starts_with("![") {
            obsidian::embed(line)
        } else if line.starts_with("[[") {
            until(line, 2, "]]")
        } else if line.starts_with("[^") || line.starts_with("[!") {
            until(line, 2, "]").filter(|&n| !line[2..n - 1].contains([' ', '[']))
        } else if rest.starts_with("$$") {
            until(&rest, 2, "$$")
        } else if line.starts_with('$') && !line[1..].starts_with(char::is_whitespace) {
            until(line, 1, "$").filter(|&n| !line[..n - 1].ends_with(char::is_whitespace) && !line[n..].starts_with(|c: char| c.is_ascii_digit()))
        } else if line.starts_with("<!--") {
            until(&rest, 4, "-->")
        } else if line.starts_with('<') && line[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
            until(line, 1, ">").filter(|&n| !line[1..n - 1].contains('<'))
        } else {
            None
        };
        let s = if line.len() >= n.unwrap_or(0) { line } else { &rest };
        let count = n.map_or(0, |n| s[..n].chars().count());
        if count > 0 {
            out.push(i..i + count);
        }
        i += count.max(1);
    }
    out
}
