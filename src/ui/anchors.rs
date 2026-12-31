//! Which attached file each name on a notebook page stands for. Rich Edit
//! shows an attached file by its name alone, and two files can have the same
//! one, so where each name is gets followed from edit to edit.
use super::*;
use windows_sys::Win32::System::DataExchange::GetClipboardOwner;
use crate::odt::{Attachment, Text};
use std::{collections::HashMap, ops::Range};

/// A name of an attached file in the text: the file's own, or words that only
/// say the same.
struct Anchor {
    name: String,
    file: Option<Arc<Attachment>>,
    /// Where the name is, or what is left of it; empty, where it was, once it
    /// is deleted.
    at: Range<usize>,
}
/// An editor's text when it was last looked at, and the names in it.
struct Followed {
    text: Vec<u16>,
    anchors: Vec<Anchor>,
    /// The name that the last edit put in, as words.
    put: Option<usize>,
}
/// The text copied last, and the names in it with their files.
struct Copied {
    text: Vec<u16>,
    names: Vec<(Range<usize>, Option<Arc<Attachment>>)>,
}
thread_local! {
    static FOLLOWED: RefCell<HashMap<usize, Followed>> = RefCell::default();
    static COPIED: RefCell<Option<Copied>> = const { RefCell::new(None) };
}

/// Where the names of files are in a text, and which name each is.
fn places(text: &[u16], names: &[&str]) -> Vec<(Range<usize>, usize)> {
    let text = String::from_utf16_lossy(text);
    let (mut byte, mut unit) = (0, 0);
    onenote::labels(&text, names)
        .into_iter()
        .map(|(at, i)| {
            unit += text[byte..at].encode_utf16().count();
            byte = at;
            (unit..unit + names[i].encode_utf16().count(), i)
        })
        .collect()
}

/// Follows the names of the files attached in `blocks`, which the editor was
/// just made from.
pub(super) unsafe fn follow(e: Editor, blocks: &[odt::Block]) {
    let files = onenote::attached(blocks);
    FOLLOWED.with(|all| {
        let mut all = all.borrow_mut();
        all.retain(|h, _| IsWindow(*h as HWND) != 0 && *h != e.0 as usize);
        if files.is_empty() {
            return;
        }
        let Ok(text) = e.raw_text() else { return };
        let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
        let found = places(&text, &names);
        // Which of the names in the text is which file's: as the page has
        // them, or in order if the editor shows the page in another way.
        let mut own = onenote::label_files(blocks);
        if own.len() != found.len() {
            let mut left: Vec<usize> = (0..files.len()).collect();
            own = found.iter().map(|p| left.iter().position(|&i| names[i] == names[p.1]).map(|i| left.remove(i))).collect();
        }
        let anchor = |name: &str, file, at| Anchor { name: name.to_owned(), file, at };
        let mut anchors: Vec<Anchor> =
            found.iter().zip(&own).map(|((at, n), i)| anchor(names[*n], i.map(|i| files[i].1.clone()), at.clone())).collect();
        for (i, (name, file)) in files.iter().enumerate() {
            if !own.contains(&Some(i)) {
                anchors.push(anchor(name, Some(file.clone()), text.len()..text.len()));
            }
        }
        all.insert(e.0 as usize, Followed { text, anchors, put: None });
    })
}
/// Notes what is selected when this message to the editor copies or cuts it.
pub(crate) unsafe fn copying(e: Editor, msg: u32, w: usize) {
    let down = |key: u16| GetKeyState(key as i32) < 0;
    let copies = match msg {
        WM_COPY | WM_CUT => true,
        // The C and X keys.
        WM_KEYDOWN => match w as u16 {
            0x43 | 0x58 | VK_INSERT => down(VK_CONTROL),
            VK_DELETE => down(VK_SHIFT),
            _ => false,
        },
        _ => false,
    };
    if !copies {
        return;
    }
    changed(e);
    let sel = e.selection();
    let copy = FOLLOWED.with(|all| {
        let all = all.borrow();
        let f = all.get(&(e.0 as usize))?;
        let to = (sel.end.max(0) as usize).min(f.text.len());
        let from = (sel.start.max(0) as usize).min(to);
        let names = f.anchors.iter().filter(|a| f.has(a) && a.at.start >= from && a.at.end <= to);
        let mut names: Vec<_> = names.map(|a| (a.at.start - from..a.at.end - from, a.file.clone())).collect();
        names.sort_by_key(|n| n.0.start);
        Some(Copied { text: f.text.get(from..to)?.to_vec(), names })
    });
    COPIED.with(|c| *c.borrow_mut() = copy.filter(|c| !c.names.is_empty()));
}
/// The editor's text has changed.
pub(crate) unsafe fn changed(e: Editor) {
    FOLLOWED.with(|all| {
        if let Some(f) = all.borrow_mut().get_mut(&(e.0 as usize)) {
            let sel = e.selection();
            if let Ok(text) = e.raw_text() {
                // What another program copied isn't what was copied here.
                let owner = GetClipboardOwner();
                let (mut theirs, mut ours) = (0, 0);
                GetWindowThreadProcessId(owner, &mut theirs);
                GetWindowThreadProcessId(e.0, &mut ours);
                COPIED.with(|c| {
                    let copied = c.borrow();
                    let copied = copied.as_ref().filter(|_| owner.is_null() || theirs == ours);
                    f.update(text, [sel.end.max(0) as usize, sel.start.max(0) as usize], copied);
                });
            }
        }
    })
}

impl Followed {
    /// Whether the whole name is there.
    fn has(&self, a: &Anchor) -> bool {
        self.text.get(a.at.clone()).is_some_and(|t| t.iter().copied().eq(a.name.encode_utf16()))
    }
    /// Moves the names along with an edit that led to `now`. The cursor is
    /// where the edit ended, which tells deleting one of two equal lines from
    /// deleting the other.
    fn update(&mut self, now: Vec<u16>, cursor: [usize; 2], copied: Option<&Copied>) {
        let was = std::mem::take(&mut self.text);
        if was == now {
            self.text = now;
            return;
        }
        let put_before = self.put.take();
        // The part that changed: `from..old` became `from..new`.
        let start = |old: usize, new: usize| was[..old].iter().zip(&now[..new]).take_while(|(a, b)| a == b).count();
        let ends = |new: usize| {
            let after = now.len().checked_sub(new)?;
            let old = was.len().checked_sub(after)?;
            (was[old..] == now[new..]).then(|| (start(old, new), old, new))
        };
        let (from, old, new) = cursor.into_iter().filter_map(ends).min_by_key(|c| c.1 + c.2 - 2 * c.0).unwrap_or_else(|| {
            let from = start(was.len(), now.len());
            let same = was[from..].iter().rev().zip(now[from..].iter().rev()).take_while(|(a, b)| a == b).count();
            (from, was.len() - same, now.len() - same)
        });
        // Many changes at once, as Replace all makes: the names between the
        // first and the last are still in the order they were.
        let inside: Vec<usize> = (0..self.anchors.len())
            .filter(|&i| {
                let at = &self.anchors[i].at;
                at.len() == self.anchors[i].name.encode_utf16().count() && at.end > from && at.start < old
            })
            .collect();
        for a in &mut self.anchors {
            // An edit at the edge of a name is outside of it.
            let start = if a.at.start >= old { a.at.start - old + new } else if a.at.start <= from { a.at.start } else { new };
            let end = if a.at.end <= from { a.at.end } else if a.at.end >= old { a.at.end - old + new } else { from };
            a.at = start.min(end)..end;
        }
        let names: Vec<String> = self.anchors.iter().map(|a| a.name.clone()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let found = places(&now, &names);
        self.text = now;
        let mut done = std::collections::HashSet::new();
        for &name in &names {
            if inside.is_empty() || !done.insert(name) {
                continue;
            }
            let was: Vec<usize> = inside.iter().copied().filter(|&i| names[i] == name).collect();
            let is: Vec<&Range<usize>> = found.iter().filter(|p| names[p.1] == name && p.0.end > from && p.0.start < new).map(|p| &p.0).collect();
            if was.len() == is.len() {
                for (i, at) in was.into_iter().zip(is) {
                    self.anchors[i].at = at.clone();
                }
            }
        }
        // The names that are new in the text.
        let trim = |t: &[u16]| t.len() - t.iter().rev().take_while(|c| **c == 13).count();
        let put = &self.text[from..new];
        let copied = copied.filter(|c| put[..trim(put)] == c.text[..trim(&c.text)]);
        for (at, n) in found {
            let has: Vec<bool> = self.anchors.iter().map(|a| self.has(a)).collect();
            if self.anchors.iter().zip(&has).any(|(a, has)| *has && a.at == at) {
                continue;
            }
            let gone = |i: &usize| !has[*i] && self.anchors[*i].name == names[n];
            // One that was broken is whole again.
            let broken = (0..has.len()).filter(gone).find(|&i| {
                let a = &self.anchors[i].at;
                !a.is_empty() && a.start < at.end && at.start < a.end
            });
            let near = |i: &usize| self.anchors[*i].at.start.abs_diff(at.start);
            let new_one = |file| Anchor { name: names[n].to_owned(), file, at: at.clone() };
            // Typing a name only makes words. What comes in one piece was
            // copied, cut or moved, or is back with Undo.
            let one_piece = at.start >= from && at.end <= new;
            let own = copied.and_then(|c| c.names.iter().find(|c| c.0.start + from == at.start)).map(|c| c.1.clone());
            let back = match (broken, own) {
                (Some(i), _) => Some(i),
                (None, _) if !one_piece => {
                    self.anchors.push(new_one(None));
                    continue;
                }
                (None, Some(file)) => {
                    let same = |i: &usize| match (&self.anchors[*i].file, &file) {
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        (a, b) => a.is_none() && b.is_none(),
                    };
                    let i = (0..has.len()).filter(gone).filter(same).min_by_key(near);
                    if i.is_none() {
                        if file.is_none() {
                            self.put = Some(has.len());
                        }
                        self.anchors.push(new_one(file));
                        continue;
                    }
                    i
                }
                (None, None) => (0..has.len()).filter(gone).min_by_key(near),
            };
            match back {
                Some(i) => self.anchors[i].at = at,
                None => {
                    self.put = Some(has.len());
                    self.anchors.push(new_one(None));
                }
            }
        }
        // Dragging a file's name puts it in its new place before it leaves
        // the old one.
        if let Some(i) = put_before.filter(|&i| self.has(&self.anchors[i])) {
            let left = |j: &usize| self.anchors[*j].file.is_some() && !self.has(&self.anchors[*j]) && self.anchors[*j].name == self.anchors[i].name;
            if let Some(j) = inside.iter().copied().find(left) {
                let at = self.anchors[i].at.clone();
                self.anchors[i].at = at.start..at.start;
                self.anchors[j].at = at;
            }
        }
    }
    /// Which file each name in the text is for: its place among the files.
    fn order(&self) -> Vec<Option<usize>> {
        let names: Vec<&str> = self.anchors.iter().map(|a| a.name.as_str()).collect();
        let files: Vec<&Anchor> = self.anchors.iter().filter(|a| a.file.is_some()).collect();
        places(&self.text, &names).iter().map(|(at, _)| files.iter().position(|a| a.at == *at)).collect()
    }
}

/// Gives the names in `doc`, read from the editor, their files again.
pub(super) unsafe fn give(e: Editor, doc: &mut Text) {
    changed(e);
    FOLLOWED.with(|all| {
        let all = all.borrow();
        let Some(f) = all.get(&(e.0 as usize)) else { return };
        let order = f.order();
        let files: Vec<_> = f.anchors.iter().filter_map(|a| Some((a.name.clone(), a.file.clone()?))).collect();
        onenote::give_attached_in(doc, &files, Some(&order));
    })
}
