//! Notebook tabs shared by the Windows and Linux versions: section names,
//! renaming sections and pages, and the Table of Contents tree.
//!
//! A section's name holds its place in the notebook: "Group › Section" for
//! a OneNote section group, "Folder › Subfolder" in an Obsidian vault. Tabs
//! show only the last part; the whole name shows when the pointer rests on
//! the tab, and saving uses it to rebuild the groups and folders.
use crate::odt::Block;
use std::collections::HashSet;

/// Between the parts of a section's name.
pub const SEPARATOR: &str = " › ";

/// The name a tab shows: the section's own name, without its groups.
pub fn short_name(full: &str) -> &str {
    full.rsplit(SEPARATOR).next().unwrap_or(full)
}

/// A name for a section or page as typed: trimmed, on one line, without the
/// separator between groups. None when nothing is left.
pub fn clean_name(typed: &str) -> Option<String> {
    let one_line: String = typed
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let name = one_line.replace('›', "-");
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    (!name.is_empty()).then_some(name)
}

/// Renames section `index` in `names` to `new_short`, keeping its groups.
/// Sections inside it (in a vault, folders inside the folder) follow. Returns
/// the section's old and new full names, or None if nothing changed.
pub fn rename_section(names: &mut [String], index: usize, new_short: &str) -> Option<(String, String)> {
    let old = names.get(index)?.clone();
    let new = match old.rfind(SEPARATOR) {
        Some(i) => format!("{}{SEPARATOR}{new_short}", &old[..i]),
        None => new_short.to_owned(),
    };
    if new == old {
        return None;
    }
    let prefix = format!("{old}{SEPARATOR}");
    for name in names.iter_mut() {
        if *name == old {
            *name = new.clone();
        } else if let Some(rest) = name.strip_prefix(&prefix) {
            *name = format!("{new}{SEPARATOR}{rest}");
        }
    }
    Some((old, new))
}

/// The text of a paragraph.
fn text_of(block: &Block) -> Option<String> {
    match block {
        Block::Para(p) => Some(p.runs.iter().map(|r| r.1.as_str()).collect()),
        _ => None,
    }
}

/// Whether a page's first paragraph is its title line showing `title`:
/// OneNote pages and vault notes open with one.
pub fn shows_title(blocks: &[Block], title: &str) -> bool {
    blocks
        .first()
        .and_then(text_of)
        .is_some_and(|t| t.trim().eq_ignore_ascii_case(title.trim()))
}

/// Puts `title` in a page's title line, if it has one showing `old`, in the
/// title line's own formatting.
pub fn retitle(blocks: &mut [Block], old: &str, title: &str) -> bool {
    if !shows_title(blocks, old) {
        return false;
    }
    let Some(Block::Para(p)) = blocks.first_mut() else { return false };
    let font = p.runs.first().map(|r| r.0.clone()).unwrap_or_default();
    p.runs = vec![(font, title.to_owned())];
    true
}

/// A row of the Table of Contents.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// How far in the row is: one step per folder above it.
    pub depth: usize,
    pub label: String,
    pub kind: RowKind,
}
#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    /// A section group or folder, or a section, with its pages under it.
    /// `key` is its full name, which says whether it is open.
    Folder { key: String, open: bool, section: Option<usize> },
    Page { section: usize, page: usize },
}

struct Node {
    key: String,
    label: String,
    section: Option<usize>,
    children: Vec<usize>,
}

/// The Table of Contents as rows, like a vault's folders in Obsidian: each
/// group and section is a folder; an open one shows the folders inside it,
/// then its pages, sub-pages further in. `sections` are each section's full
/// name and its pages' titles and levels.
pub fn rows(sections: &[(&str, Vec<(&str, i32)>)], open: &HashSet<String>) -> Vec<Row> {
    let mut nodes: Vec<Node> = vec![];
    let mut top: Vec<usize> = vec![];
    let find = |nodes: &mut Vec<Node>, top: &mut Vec<usize>, parent: Option<usize>, key: String, label: &str| -> usize {
        let siblings = match parent {
            Some(p) => nodes[p].children.clone(),
            None => top.clone(),
        };
        if let Some(&n) = siblings.iter().find(|&&n| nodes[n].key == key) {
            return n;
        }
        nodes.push(Node { key, label: label.to_owned(), section: None, children: vec![] });
        let n = nodes.len() - 1;
        match parent {
            Some(p) => nodes[p].children.push(n),
            None => top.push(n),
        }
        n
    };
    for (i, (name, _)) in sections.iter().enumerate() {
        let mut parent = None;
        let mut key = String::new();
        for part in name.split(SEPARATOR) {
            if !key.is_empty() {
                key.push_str(SEPARATOR);
            }
            key.push_str(part);
            parent = Some(find(&mut nodes, &mut top, parent, key.clone(), part));
        }
        if let Some(n) = parent {
            nodes[n].section = Some(i);
        }
    }
    fn emit(n: usize, depth: usize, nodes: &[Node], sections: &[(&str, Vec<(&str, i32)>)], open: &HashSet<String>, out: &mut Vec<Row>) {
        let node = &nodes[n];
        let is_open = open.contains(&node.key);
        out.push(Row {
            depth,
            label: node.label.clone(),
            kind: RowKind::Folder { key: node.key.clone(), open: is_open, section: node.section },
        });
        if !is_open {
            return;
        }
        for &c in &node.children {
            emit(c, depth + 1, nodes, sections, open, out);
        }
        if let Some(s) = node.section {
            for (page, (title, level)) in sections[s].1.iter().enumerate() {
                out.push(Row {
                    depth: depth + 1 + (*level as usize).saturating_sub(1).min(2),
                    label: title.to_string(),
                    kind: RowKind::Page { section: s, page },
                });
            }
        }
    }
    let mut out = vec![];
    for &n in &top {
        emit(n, 0, &nodes, sections, open, &mut out);
    }
    out
}

/// The folders to open so section `name` and its pages show.
pub fn path_keys(name: &str) -> Vec<String> {
    let mut keys = vec![];
    let mut key = String::new();
    for part in name.split(SEPARATOR) {
        if !key.is_empty() {
            key.push_str(SEPARATOR);
        }
        key.push_str(part);
        keys.push(key.clone());
    }
    keys
}

/// Where a new page goes and how deep it is, among pages at `levels`.
/// After page `after`, a new page comes past that page's subpages, at its
/// level; a subpage comes right after it, one level deeper. With no page,
/// a new page goes at the end.
pub fn new_page_place(levels: &[i32], after: Option<usize>, sub: bool) -> (usize, i32) {
    let Some(i) = after.filter(|&i| i < levels.len()) else { return (levels.len(), 1) };
    let level = levels[i].clamp(1, 3);
    if sub {
        return (i + 1, (level + 1).min(3));
    }
    let mut at = i + 1;
    while at < levels.len() && levels[at] > level {
        at += 1;
    }
    (at, level)
}

/// After section `old` is renamed `new`, the folders open in the Table of
/// Contents under the old name stay open under the new one.
pub fn move_open_folders(folders: &mut HashSet<String>, old: &str, new: &str) {
    let inside = format!("{old}{SEPARATOR}");
    let moved: Vec<String> = folders.iter().filter(|k| *k == old || k.starts_with(&inside)).cloned().collect();
    for k in moved {
        folders.remove(&k);
        folders.insert(format!("{new}{}", &k[old.len()..]));
    }
}

/// A page for a section: where it goes, how deep, its name, and its title
/// and date. In a vault it also gets a note beside the section's others.
pub struct NewPage {
    pub at: usize,
    pub level: i32,
    pub title: String,
    pub blocks: crate::odt::Text,
    pub note: Option<crate::obsidian::Note>,
}
/// Makes the page that the sidebar's New page or New subpage adds, after
/// page `after` of a section whose pages have `levels` and `titles`. `vault`
/// is the vault's folder and the folder of one of the section's notes.
pub fn new_page(
    levels: &[i32],
    titles: &[&str],
    after: Option<usize>,
    sub: bool,
    vault: Option<(&std::path::Path, Option<&std::path::Path>)>,
) -> NewPage {
    let (at, level) = new_page_place(levels, after, sub);
    let title = unique_title(titles, "Untitled page");
    let note = vault.map(|(root, folder)| crate::obsidian::new_note(folder.unwrap_or(root), &title));
    let blocks = crate::onenote::blank_page(&title).blocks;
    NewPage { at, level, title, blocks, note }
}

/// "Untitled page", or "Untitled page 2" and so on when the section has one.
pub fn unique_title(existing: &[&str], base: &str) -> String {
    let taken = |t: &str| existing.iter().any(|e| e.trim().eq_ignore_ascii_case(t));
    if !taken(base) {
        return base.to_owned();
    }
    (2..).map(|n| format!("{base} {n}")).find(|t| !taken(t)).unwrap_or_else(|| base.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::odt::{Font, Paragraph};

    fn para(text: &str) -> Block {
        let mut p = Paragraph::default();
        p.runs.push((Font { face: "Calibri Light".into(), size: 400, ..Default::default() }, text.into()));
        Block::Para(p)
    }

    #[test]
    fn tabs_show_the_section_s_own_name() {
        assert_eq!(short_name("Work › Team › Notes"), "Notes");
        assert_eq!(short_name("Home"), "Home");
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  New\tname \n").as_deref(), Some("New name"));
        assert_eq!(clean_name("A › B").as_deref(), Some("A - B"));
        assert_eq!(clean_name("   "), None);
    }

    #[test]
    fn renaming_keeps_groups_and_moves_what_is_inside() {
        let mut names = vec!["Work".to_string(), "Work › Team".to_string(), "Work › Team › Old".to_string(), "Home".to_string()];
        let (old, new) = rename_section(&mut names, 1, "People").unwrap();
        assert_eq!((old.as_str(), new.as_str()), ("Work › Team", "Work › People"));
        assert_eq!(names, ["Work", "Work › People", "Work › People › Old", "Home"]);
        assert_eq!(rename_section(&mut names, 3, "Home"), None);
    }

    #[test]
    fn renaming_a_page_changes_its_title_line() {
        let mut blocks = vec![para("Groceries"), para("Milk")];
        assert!(retitle(&mut blocks, "Groceries", "Shopping"));
        assert_eq!(text_of(&blocks[0]).unwrap(), "Shopping");
        if let Block::Para(p) = &blocks[0] {
            assert_eq!((p.runs[0].0.face.as_str(), p.runs[0].0.size), ("Calibri Light", 400));
        }
        // A page whose first line is something else keeps it.
        assert!(!retitle(&mut blocks, "Groceries", "Again"));
        assert_eq!(text_of(&blocks[1]).unwrap(), "Milk");
    }

    #[test]
    fn the_table_of_contents_is_a_tree() {
        let sections = vec![
            ("Work", vec![("Plan", 1), ("Detail", 2)]),
            ("Work › Team", vec![("People", 1)]),
            ("Group › Notes", vec![("A", 1)]),
        ];
        let open: HashSet<String> = ["Work".to_string()].into();
        let rows = rows(&sections, &open);
        let shown: Vec<(usize, &str)> = rows.iter().map(|r| (r.depth, r.label.as_str())).collect();
        // The open folder shows its folder first, then its pages; closed ones
        // show nothing inside.
        assert_eq!(shown, [(0, "Work"), (1, "Team"), (1, "Plan"), (2, "Detail"), (0, "Group")]);
        assert_eq!(rows[1].kind, RowKind::Folder { key: "Work › Team".into(), open: false, section: Some(1) });
        assert_eq!(rows[4].kind, RowKind::Folder { key: "Group".into(), open: false, section: None });
        assert_eq!(rows[3].kind, RowKind::Page { section: 0, page: 1 });
        let open: HashSet<String> = path_keys("Group › Notes").into_iter().collect();
        let rows = super::rows(&sections, &open);
        assert!(rows.iter().any(|r| r.kind == RowKind::Page { section: 2, page: 0 } && r.depth == 2));
    }

    #[test]
    fn new_pages_go_after_the_page_and_its_subpages() {
        let levels = [1, 2, 3, 1, 1];
        assert_eq!(new_page_place(&levels, None, false), (5, 1));
        assert_eq!(new_page_place(&levels, Some(0), false), (3, 1));
        assert_eq!(new_page_place(&levels, Some(0), true), (1, 2));
        assert_eq!(new_page_place(&levels, Some(2), true), (3, 3));
        assert_eq!(new_page_place(&levels, Some(1), false), (3, 2));
        assert_eq!(new_page_place(&levels, Some(4), false), (5, 1));
        assert_eq!(unique_title(&["Plan"], "Untitled page"), "Untitled page");
        assert_eq!(unique_title(&["untitled page", "Untitled page 2"], "Untitled page"), "Untitled page 3");
    }
}
