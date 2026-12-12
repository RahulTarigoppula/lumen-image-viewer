//! Local ratings, flags (FastStone-style "tags") and color labels. Stored in a
//! private JSON file in the app data folder - never written into your images.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tag {
    pub rating: u8,
    pub flagged: bool,
    pub label: u8, // 0 = none, 1..=5 = red, yellow, green, blue, purple
}

impl Tag {
    pub fn is_empty(&self) -> bool {
        self.rating == 0 && !self.flagged && self.label == 0
    }
}

pub const LABEL_COLORS: [[u8; 3]; 6] = [
    [0, 0, 0],
    [235, 87, 87],
    [242, 201, 76],
    [39, 174, 96],
    [47, 128, 237],
    [155, 81, 224],
];
pub const LABEL_NAMES: [&str; 6] = ["None", "Red", "Yellow", "Green", "Blue", "Purple"];

#[derive(Default)]
pub struct TagStore {
    /// Shared with a save in progress: the writer thread serializes this
    /// snapshot while the UI goes on (the next change copies it only if the
    /// save still holds it).
    tags: Arc<HashMap<String, Tag>>,
    dirty: bool,
    /// Set by the background writer when a save failed (saved again next time).
    write_failed: Arc<AtomicBool>,
    /// The file being read on a background thread (see [`TagStore::load_in_background`]).
    loading: crate::persist::Pending<TagStore>,
}

/// The file's contents.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    tags: HashMap<String, Tag>,
}

/// The file's contents, borrowed for writing.
#[derive(Serialize)]
struct Saved<'a> {
    tags: &'a HashMap<String, Tag>,
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl TagStore {
    fn file() -> PathBuf {
        crate::settings::data_dir().join("tags.json")
    }

    fn from_json(text: &str) -> serde_json::Result<Self> {
        let s: Stored = serde_json::from_str(text)?;
        Ok(TagStore { tags: Arc::new(s.tags), ..Default::default() })
    }

    pub fn load() -> Self {
        let path = Self::file();
        let Ok(text) = std::fs::read_to_string(&path) else { return Self::default() };
        match Self::from_json(&text) {
            Ok(t) => t,
            Err(e) => {
                // Keep the unreadable file so the next save does not destroy the ratings.
                log::warn!("tags.json is unreadable ({e}); starting with no tags");
                crate::settings::quarantine_bad_file(&path);
                Self::default()
            }
        }
    }

    /// An empty store that reads the file on a background thread (calling
    /// `done` after), so a large file does not hold up the first frame.
    /// Until it has been read, [`TagStore::get`] finds no tags; a change
    /// waits for it first.
    pub fn load_in_background(done: impl FnOnce() + Send + 'static) -> Self {
        TagStore { loading: crate::persist::Pending::spawn(Self::load, done), ..Default::default() }
    }

    /// Take in the file read in the background, once it is there. True
    /// when it just arrived (views that show tags need a refresh).
    pub fn poll(&mut self) -> bool {
        match self.loading.try_take() {
            Some(t) => {
                self.tags = t.tags;
                true
            }
            None => false,
        }
    }

    /// Wait for the file being read in the background (before a change, so
    /// the change is made to the stored tags and they are not saved over;
    /// also before reading the tags a change will be undone to).
    pub fn settle(&mut self) {
        if let Some(t) = self.loading.wait() {
            self.tags = t.tags;
        }
    }

    fn to_json(tags: &HashMap<String, Tag>) -> Option<Vec<u8>> {
        serde_json::to_vec(&Saved { tags }).ok()
    }

    /// Save now on this thread (on exit), after any background save still running.
    pub fn save_if_dirty(&mut self) {
        crate::persist::flush();
        if self.write_failed.swap(false, Ordering::Relaxed) {
            self.dirty = true;
        }
        if !self.dirty {
            return;
        }
        if let Some(text) = Self::to_json(&self.tags) {
            if crate::persist::write_now(&Self::file(), &text).is_ok() {
                self.dirty = false;
            }
        }
    }

    /// Save changes on the background writer thread (the periodic save):
    /// a snapshot of the tags is serialized and written there.
    pub fn save_in_background(&mut self) {
        if self.write_failed.swap(false, Ordering::Relaxed) {
            self.dirty = true;
        }
        if !self.dirty {
            return;
        }
        let snapshot = Arc::clone(&self.tags);
        crate::persist::write_later_with(Self::file(), move || Self::to_json(&snapshot), Some(&self.write_failed));
        self.dirty = false;
    }

    pub fn get(&self, path: &Path) -> Tag {
        self.tags.get(&key(path)).copied().unwrap_or_default()
    }

    pub fn update(&mut self, path: &Path, f: impl FnOnce(&mut Tag)) {
        self.settle();
        let k = key(path);
        let mut t = self.tags.get(&k).copied().unwrap_or_default();
        f(&mut t);
        let tags = Arc::make_mut(&mut self.tags);
        if t.is_empty() {
            tags.remove(&k);
        } else {
            tags.insert(k, t);
        }
        self.dirty = true;
    }

    /// Keep tags attached when a file is renamed or moved inside Lumen.
    /// A moved or renamed folder carries the tags of everything inside it.
    pub fn moved(&mut self, from: &Path, to: &Path) {
        self.moved_many(&[(from.to_path_buf(), to.to_path_buf())]);
    }

    /// Several moves done together (a batch rename): all old keys are taken out
    /// before any new one is written, so chains like 1->2, 2->3 stay correct.
    pub fn moved_many(&mut self, moves: &[(PathBuf, PathBuf)]) {
        self.settle();
        let tags = Arc::make_mut(&mut self.tags);
        let mut out: Vec<(String, Tag)> = Vec::new();
        for (from, to) in moves {
            let (kf, kt) = (key(from), key(to));
            if kf == kt {
                continue;
            }
            if let Some(t) = tags.remove(&kf) {
                out.push((kt.clone(), t));
            }
            let prefix = format!("{}\\", kf.trim_end_matches(['\\', '/']));
            let inside: Vec<String> = tags.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
            let to_prefix = format!("{}\\", kt.trim_end_matches(['\\', '/']));
            for k in inside {
                if let Some(t) = tags.remove(&k) {
                    out.push((format!("{to_prefix}{}", &k[prefix.len()..]), t));
                }
            }
        }
        if !out.is_empty() {
            self.dirty = true;
        }
        tags.extend(out);
    }

    pub fn copied(&mut self, from: &Path, to: &Path) {
        self.settle();
        if let Some(t) = self.tags.get(&key(from)).copied() {
            Arc::make_mut(&mut self.tags).insert(key(to), t);
            self.dirty = true;
        }
    }

    pub fn removed(&mut self, path: &Path) {
        self.settle();
        if !self.tags.contains_key(&key(path)) {
            return;
        }
        if Arc::make_mut(&mut self.tags).remove(&key(path)).is_some() {
            self.dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_move_rekeys_everything_inside() {
        let mut s = TagStore::default();
        s.update(Path::new(r"C:\Photos\Trip\a.jpg"), |t| t.rating = 3);
        s.update(Path::new(r"C:\Photos\Trip\sub\b.jpg"), |t| t.flagged = true);
        s.update(Path::new(r"C:\Photos\Trip2\c.jpg"), |t| t.rating = 5);
        s.update(Path::new(r"C:\Photos\Trip"), |t| t.label = 2);
        s.moved(Path::new(r"c:\photos\TRIP"), Path::new(r"D:\Archive\Trip 2020"));
        assert_eq!(s.get(Path::new(r"D:\Archive\Trip 2020\a.jpg")).rating, 3);
        assert!(s.get(Path::new(r"d:\archive\trip 2020\SUB\b.jpg")).flagged);
        assert_eq!(s.get(Path::new(r"D:\Archive\Trip 2020")).label, 2);
        assert_eq!(s.get(Path::new(r"C:\Photos\Trip\a.jpg")).rating, 0);
        // A sibling folder sharing the name prefix is untouched.
        assert_eq!(s.get(Path::new(r"C:\Photos\Trip2\c.jpg")).rating, 5);
        // A plain file rename still works.
        s.moved(Path::new(r"C:\Photos\Trip2\c.jpg"), Path::new(r"C:\Photos\Trip2\d.jpg"));
        assert_eq!(s.get(Path::new(r"C:\Photos\Trip2\d.jpg")).rating, 5);
    }

    #[test]
    fn chained_batch_rename_keeps_each_tag() {
        let mut s = TagStore::default();
        s.update(Path::new(r"C:\x\1.jpg"), |t| t.rating = 1);
        s.update(Path::new(r"C:\x\2.jpg"), |t| t.rating = 2);
        s.moved_many(&[(PathBuf::from(r"C:\x\1.jpg"), PathBuf::from(r"C:\x\2.jpg")), (PathBuf::from(r"C:\x\2.jpg"), PathBuf::from(r"C:\x\3.jpg"))]);
        assert_eq!(s.get(Path::new(r"C:\x\1.jpg")).rating, 0);
        assert_eq!(s.get(Path::new(r"C:\x\2.jpg")).rating, 1);
        assert_eq!(s.get(Path::new(r"C:\x\3.jpg")).rating, 2);
    }

    #[test]
    fn tolerant_fields() {
        let s = TagStore::from_json(r#"{"tags":{"c:\\a.jpg":{"rating":2}}}"#).unwrap();
        assert_eq!(s.get(Path::new(r"C:\a.jpg")).rating, 2);
        let s = TagStore::from_json("{}").unwrap();
        assert!(s.tags.is_empty());
    }

    /// What is saved reads back the same, and a snapshot taken for a save
    /// does not see later changes.
    #[test]
    fn snapshot_saves_round_trip() {
        let mut s = TagStore::default();
        s.update(Path::new(r"C:\a.jpg"), |t| t.rating = 4);
        let snapshot = Arc::clone(&s.tags);
        s.update(Path::new(r"C:\b.jpg"), |t| t.flagged = true);
        let back = TagStore::from_json(std::str::from_utf8(&TagStore::to_json(&snapshot).unwrap()).unwrap()).unwrap();
        assert_eq!(back.get(Path::new(r"C:\a.jpg")).rating, 4);
        assert!(!back.get(Path::new(r"C:\b.jpg")).flagged);
        assert!(s.get(Path::new(r"C:\b.jpg")).flagged);
    }

    /// A store read in the background: a change waits for it and is made
    /// to the stored tags.
    #[test]
    fn change_waits_for_background_load() {
        let mut s = TagStore {
            loading: crate::persist::Pending::spawn(
                || {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    TagStore::from_json(r#"{"tags":{"c:\\a.jpg":{"rating":2}}}"#).unwrap()
                },
                || {},
            ),
            ..Default::default()
        };
        s.update(Path::new(r"C:\b.jpg"), |t| t.rating = 5);
        assert_eq!(s.get(Path::new(r"C:\a.jpg")).rating, 2);
        assert_eq!(s.get(Path::new(r"C:\b.jpg")).rating, 5);
        assert!(!s.poll());
    }
}
