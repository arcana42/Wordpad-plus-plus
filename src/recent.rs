//! Keep a short list of successful document opens and saves. No document contents.
use std::{
    fs,
    path::{Path, PathBuf},
};

pub struct Recent {
    file: Option<PathBuf>,
    pub paths: Vec<PathBuf>,
}
impl Recent {
    pub fn load() -> Self {
        let file = if cfg!(test) {
            None
        } else {
            super::size_file().map(|p| p.with_file_name("recent.txt"))
        };
        Self::read(file)
    }
    fn read(file: Option<PathBuf>) -> Self {
        let paths = file
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .unwrap_or_default()
            .lines()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .take(7)
            .collect();
        Self { file, paths }
    }
    pub fn remember(&mut self, path: &Path) {
        let Ok(path) = std::path::absolute(path) else {
            return;
        };
        let Some(name) = path.to_str() else { return };
        if name.contains(['\r', '\n']) {
            return;
        }
        self.paths
            .retain(|p| !p.to_string_lossy().eq_ignore_ascii_case(name));
        self.paths.insert(0, path);
        self.paths.truncate(7);
        self.save()
    }
    fn save(&self) {
        if let Some(file) = &self.file {
            if let Some(dir) = file.parent() {
                let _ = fs::create_dir_all(dir);
            }
            let _ = fs::write(
                file,
                self.paths
                    .iter()
                    .filter_map(|p| p.to_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    }
    pub fn clear(&mut self) {
        self.paths.clear();
        self.save()
    }
}
#[test]
fn recent_documents() {
    let d = tempfile::tempdir().unwrap();
    let path = Some(d.path().join("recent.txt"));
    let mut r = Recent::read(path.clone());
    for n in 0..10 {
        r.remember(&d.path().join(format!("Résumé {n}.odt")))
    }
    let item = r.paths[4].clone();
    r.remember(&item);
    let mut r = Recent::read(path.clone());
    assert_eq!(r.paths.len(), 7);
    assert_eq!(r.paths[0], item);
    assert_eq!(r.paths.iter().filter(|p| **p == item).count(), 1);
    r.clear();
    assert!(Recent::read(path).paths.is_empty());
}
