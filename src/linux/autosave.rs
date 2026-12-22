//! Auto save for the GTK frontend: the shared drafts and the checkpoint
//! interval. The draft format matches the Windows version.
pub use crate::drafts::*;

pub const INTERVAL: u32 = 3;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Content;
    #[test]
    fn drafts_round_trip_and_lock() {
        let dir = tempfile::tempdir().unwrap();
        let state = AutoSave::at(Some(dir.path().to_path_buf()));
        assert!(state.enabled.get());
        let target = state.ensure_slot().unwrap();
        let doc = crate::structure::sample();
        let original = dir.path().join("Field notes.odt");
        Snapshot {
            path: Some(original.clone()),
            stamp: Stamp::default(),
            selection: (3, 7),
            data: Content::Document(doc),
            source: None,
            notebook: None,
        }
        .write(&target)
        .unwrap();
        // The window that owns the draft keeps it locked.
        let other = AutoSave::at(Some(dir.path().to_path_buf()));
        assert!(other.available(None).unwrap().is_none());
        drop(state.slot.take());
        let (_slot, restored) = other.available(None).unwrap().unwrap();
        assert_eq!(restored.selection, (3, 7));
        assert_eq!(restored.original.as_deref(), Some(original.as_path()));
        assert_eq!(restored.ext, "odt");
        assert!(matches!(restored.content, Content::Document(_)));
        other.set_enabled(false).unwrap();
        assert!(!AutoSave::at(Some(dir.path().to_path_buf())).enabled.get());
    }

    /// A draft of a notebook keeps its sections, pages and placed pictures.
    #[test]
    fn notebook_drafts_keep_their_tabs() {
        use crate::onenote::{Page, Section};
        use crate::odt::{Block, Paragraph};
        let dir = tempfile::tempdir().unwrap();
        let state = AutoSave::at(Some(dir.path().to_path_buf()));
        let target = state.ensure_slot().unwrap();
        let para = |t: &str| {
            let mut p = Paragraph::default();
            p.runs.push((Default::default(), t.into()));
            p
        };
        let mut placed = para("With a picture");
        let mut pic = crate::linux::canvas::picture(crate::onenote_write::tests::png(), false).unwrap();
        pic.at = Some((2880, 1440));
        placed.extra.images.push(pic);
        let notebook = vec![
            Section { name: "Work".into(), color: Some(0x91BAAE), pages: vec![
                Page { title: "One".into(), level: 1, blocks: vec![Block::Para(para("First page"))] },
                Page { title: "Two".into(), level: 1, blocks: vec![Block::Para(placed)] },
            ] },
            Section { name: "Home".into(), color: None, pages: vec![Page { title: "Three".into(), level: 1, blocks: vec![Block::Para(para("Third page"))] }] },
        ];
        let original = dir.path().join("Notes.onetoc2");
        Snapshot {
            path: Some(original.clone()),
            stamp: Stamp::default(),
            selection: (0, 0),
            data: Content::Plain(String::new()),
            source: None,
            notebook: Some(notebook),
        }
        .write(&target)
        .unwrap();
        drop(state.slot.take());
        let other = AutoSave::at(Some(dir.path().to_path_buf()));
        let (_slot, restored) = other.available(None).unwrap().unwrap();
        assert_eq!(restored.original.as_deref(), Some(original.as_path()));
        let back = restored.notebook.expect("a notebook");
        assert_eq!(back.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Work", "Home"]);
        assert_eq!(back[0].pages.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["One", "Two"]);
        let placed: Vec<_> = back[0].pages[1].blocks.iter().filter_map(|b| match b {
            Block::Para(p) => Some(p.extra.images.iter().filter_map(|p| p.at)),
            _ => None,
        }).flatten().collect();
        assert_eq!(placed, [(2880, 1440)]);
    }
}
