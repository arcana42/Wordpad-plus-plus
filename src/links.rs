//! Friendly-name Rich Edit fields. Only a deliberate user action can launch a URL.
use super::*;
use edit::Range;

pub fn valid(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !host.is_empty()
        && !host.contains('@')
        && url.len() <= 4096
        && !url.contains(['"', '\\', '<', '>', '{', '}'])
        && !url.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
pub fn instruction(url: &str) -> String {
    format!("HYPERLINK \"{url}\"")
}
pub struct Field {
    pub start: usize,
    pub label: usize,
    pub end: usize,
    pub url: String,
}

// GT_RAWTEXT includes the hidden field instruction. Check CFE_LINK on
// the range so ordinary text that happens to contain HYPERLINK survives.
pub unsafe fn fields(e: Editor, base: usize, line: &[u16]) -> Vec<Field> {
    const PREFIX: &[u8] = b"HYPERLINK \"";
    let mut out = vec![];
    let mut start = 0;
    while start + 7 < line.len() {
        if !matches!(line[start], 72 | 104) {
            start += 1;
            continue;
        }
        let literal = line[start + 1..].starts_with(&[116, 116, 112, 58, 47, 47])
            || line[start + 1..].starts_with(&[116, 116, 112, 115, 58, 47, 47]);
        let label = if literal {
            start
        } else {
            if line.len() - start <= PREFIX.len()
                || !line[start..]
                    .iter()
                    .zip(PREFIX)
                    .all(|(&a, &b)| a == b as u16)
            {
                start += 1;
                continue;
            }
            let from = start + PREFIX.len();
            let Some(n) = line[from..].iter().take(4097).position(|v| *v == 34) else {
                start += 1;
                continue;
            };
            from + n + 1
        };
        if label >= line.len() {
            break;
        }
        let linked = |end: usize| {
            e.msg(EM_SETSEL, base + start, (base + end) as _);
            e.format().active(0x20)
        };
        if !linked(label + 1) {
            start += 1;
            continue;
        }
        let mut end = label + 1;
        let mut hi = line.len() + 1;
        while end + 1 < hi {
            let mid = (end + hi) / 2;
            if linked(mid) {
                end = mid
            } else {
                hi = mid
            }
        }
        if let Some(next) = line[label..end]
            .windows(PREFIX.len())
            .position(|s| s.iter().zip(PREFIX).all(|(&a, &b)| a == b as u16))
        {
            if next > 0 {
                end = label + next;
            }
        }
        let url = String::from_utf16_lossy(if literal {
            &line[start..end]
        } else {
            &line[start + PREFIX.len()..label - 1]
        });
        if valid(&url) {
            out.push(Field {
                start,
                label,
                end,
                url,
            });
        }
        start = end;
    }
    out
}
pub struct Selection {
    range: Range,
    pub text: String,
    pub url: String,
}
impl Selection {
    pub unsafe fn read(e: Editor, hit: Option<usize>) -> files::Result<Self> {
        let mut old = Range::default();
        e.msg(WM_USER + 52, 0, mut_ptr(&mut old));
        let buf = e.raw_text()?;
        // Select All can include Rich Edit's implicit final paragraph mark.
        // Restore the UI selection below, but only link actual text.
        let mut selected = old;
        if selected.end as usize == buf.len() + 1 && selected.start as usize <= buf.len() {
            selected.end -= 1;
        }
        let at = hit.unwrap_or(old.start as usize).min(buf.len());
        let stop = |v: &u16| matches!(*v, 7 | 13 | 0xfff9 | 0xfffb);
        let base = buf[..at].iter().rposition(stop).map_or(0, |n| n + 1);
        let end = at + buf[at..].iter().position(stop).unwrap_or(buf.len() - at);
        let mut scroll = POINT { x: 0, y: 0 };
        e.msg(WM_USER + 221, 0, mut_ptr(&mut scroll));
        let mask = e.msg(WM_USER + 69, 0, 0);
        let list = fields(e, base, &buf[base..end]);
        e.msg(WM_USER + 55, 0, ptr(&old));
        e.msg(WM_USER + 222, 0, ptr(&scroll));
        e.msg(WM_USER + 69, 0, mask);
        let old = selected;
        for f in list {
            let range = Range {
                start: (base + f.start) as i32,
                end: (base + f.end) as i32,
            };
            if at >= range.start as usize
                && at < range.end as usize
                && (hit.is_some() || old.end <= range.end)
            {
                return Ok(Self {
                    range,
                    text: String::from_utf16_lossy(&buf[base + f.label..base + f.end]),
                    url: f.url,
                });
            }
            if hit.is_none() && old.start < range.end && old.end > range.start {
                return Err("Select one link at a time.".into());
            }
        }
        let chosen = buf
            .get(old.start as usize..old.end as usize)
            .ok_or("Select text in one paragraph.")?;
        if chosen.iter().any(|v| stop(v) || matches!(*v, 11 | 0xfffc)) {
            return Err("Select text in one paragraph.".into());
        }
        Ok(Self {
            range: old,
            text: String::from_utf16_lossy(chosen),
            url: String::new(),
        })
    }
    pub unsafe fn replace(
        &self,
        e: Editor,
        text: &str,
        url: &str,
        remove: bool,
    ) -> files::Result<()> {
        let url = url.trim();
        if !remove && !valid(url) {
            return Err("Enter a web address starting with https:// or http://.".into());
        }
        let label = if text.is_empty() { url } else { text };
        if label.chars().any(|c| c.is_control() && c != '\t') {
            return Err("Use one line of display text.".into());
        }
        e.msg(WM_USER + 55, 0, ptr(&self.range));
        let mut p = odt::Paragraph::default();
        p.runs.push((
            odt::Font {
                link: (!remove).then(|| url.to_owned()),
                ..Default::default()
            },
            label.into(),
        ));
        if !e.stream_rtf(&structure::fragment(&p), true) {
            return Err("Could not change this link.".into());
        }
        Ok(())
    }
}
pub unsafe fn follow(app: &App, editor: Editor, at: usize) -> bool {
    let Ok(field) = Selection::read(editor, Some(at)) else {
        return false;
    };
    if !valid(&field.url) {
        return false;
    }
    if app.message(
        &format!("Open this web address in your browser?\n\n{}", field.url),
        MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
    ) == IDYES
    {
        let result = windows_sys::Win32::UI::Shell::ShellExecuteW(
            app.hwnd,
            w!("open"),
            wide(&field.url).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        if result as isize <= 32 {
            app.message("Windows could not open this web address.", MB_ICONWARNING);
        }
    }
    true
}

#[test]
fn link_workflow() {
    unsafe {
        scroll::with_editor(|app| {
            let e = app.edit.get();
            SetWindowTextW(e.0, wide("See article here").as_ptr());
            e.msg(EM_SETSEL, 4, 11);
            let sel = Selection::read(e, None).unwrap();
            assert_eq!(sel.text, "article");
            let url = "https://example.org/page?a=1&b=two";
            sel.replace(e, "Guide", url, false).unwrap();
            let field = Selection::read(e, Some(4 + instruction(url).len() + 2)).unwrap();
            assert_eq!((&field.text[..], &field.url[..]), ("Guide", url));
            let Content::Plain(plain) = e.export(true).unwrap() else {
                panic!()
            };
            assert_eq!(plain, "See Guide here");
            let Content::Document(d) = app.capture("docx").unwrap() else {
                panic!()
            };
            for doc in [
                d.clone(),
                docx::decode(&docx::encode(&d).unwrap()).unwrap(),
                odt::decode(&odt::encode(&d).unwrap()).unwrap(),
            ] {
                let p = layout::head(&doc[0]).unwrap();
                assert_eq!(
                    p.runs.iter().map(|r| r.1.as_str()).collect::<String>(),
                    "See Guide here"
                );
                assert_eq!(
                    p.runs
                        .iter()
                        .find(|r| r.1 == "Guide")
                        .unwrap()
                        .0
                        .link
                        .as_deref(),
                    Some(url)
                );
                let loaded = Editor::create(app.hwnd, Content::Document(doc)).unwrap();
                assert_eq!(
                    Selection::read(loaded, Some(4 + instruction(url).len() + 1))
                        .unwrap()
                        .text,
                    "Guide"
                );
                DestroyWindow(loaded.0);
            }
            field
                .replace(e, "Updated", "https://example.org/edited", false)
                .unwrap();
            let field = Selection::read(
                e,
                Some(4 + instruction("https://example.org/edited").len() + 1),
            )
            .unwrap();
            assert_eq!(field.text, "Updated");
            assert_eq!(field.url, "https://example.org/edited");
            field.replace(e, "Guide", "", true).unwrap();
            assert_eq!(window_text(e.0), "See Guide here");
            assert!(!valid("file:///tmp/test"));
            assert!(!valid("javascript:foo"));
        })
    }
}
