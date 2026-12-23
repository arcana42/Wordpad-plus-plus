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
        Self::read(super::size_file().map(|p| p.with_file_name("recent.txt")))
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
