//! Writes of Lumen's own data files (settings, tags, custom orders). Each file
//! is replaced atomically with its new content flushed to disk first, so a
//! crash or power cut leaves the old or the new file, never an empty one; and
//! the periodic saves happen on a background thread, not the UI thread.

use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// What a queued write puts in its file.
enum Content {
    Bytes(Vec<u8>),
    /// Made on the writer thread (a store serialized from a snapshot), so
    /// the UI thread does not pay for it; `None` when that failed.
    Build(Box<dyn FnOnce() -> Option<Vec<u8>> + Send>),
}

impl Content {
    fn bytes(self) -> Option<Vec<u8>> {
        match self {
            Content::Bytes(b) => Some(b),
            Content::Build(f) => f(),
        }
    }
}

struct Write {
    path: PathBuf,
    content: Content,
    /// Set when the write fails, so the owner saves again later.
    failed: Option<Arc<AtomicBool>>,
}

struct State {
    queue: VecDeque<Write>,
    /// A write is in progress on the writer thread.
    busy: bool,
    started: bool,
}

static STATE: Mutex<State> = parking_lot::const_mutex(State { queue: VecDeque::new(), busy: false, started: false });
static CHANGED: Condvar = Condvar::new();

/// Write `bytes` to `path` now (parent folders are created), atomically and durably.
pub fn write_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    crate::encode::write_atomic(path, bytes)
}

/// Queue `bytes` to be written to `path` on the background writer thread. A
/// write still waiting for the same file is replaced: only the newest content
/// matters. `failed` is set if the write fails.
pub fn write_later(path: PathBuf, bytes: Vec<u8>, failed: Option<&Arc<AtomicBool>>) {
    queue(path, Content::Bytes(bytes), failed);
}

/// Like [`write_later`], with the content made by `build` on the writer
/// thread (it returns `None` when it cannot, which counts as a failed write).
pub fn write_later_with(path: PathBuf, build: impl FnOnce() -> Option<Vec<u8>> + Send + 'static, failed: Option<&Arc<AtomicBool>>) {
    queue(path, Content::Build(Box::new(build)), failed);
}

fn queue(path: PathBuf, content: Content, failed: Option<&Arc<AtomicBool>>) {
    let failed = failed.cloned();
    let mut st = STATE.lock();
    if !st.started {
        let spawned = std::thread::Builder::new().name("lumen-save".into()).spawn(writer);
        if spawned.is_err() {
            drop(st);
            run(Write { path, content, failed });
            return;
        }
        st.started = true;
    }
    match st.queue.iter_mut().find(|w| w.path == path) {
        Some(w) => {
            w.content = content;
            w.failed = failed;
        }
        None => st.queue.push_back(Write { path, content, failed }),
    }
    drop(st);
    CHANGED.notify_all();
}

/// Wait until every queued write has finished (call before a final save).
pub fn flush() {
    let mut st = STATE.lock();
    while st.busy || !st.queue.is_empty() {
        CHANGED.wait(&mut st);
    }
}

/// Write `bytes` to `path` on this thread, after any queued writes (so an older
/// queued content can never land after this one).
pub fn write_now(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    flush();
    write_file(path, bytes)
}

/// Make the content of `w` and write it, flagging a failure.
fn run(w: Write) {
    let res = match w.content.bytes() {
        Some(b) => write_file(&w.path, &b),
        None => Err(anyhow::anyhow!("its content could not be made")),
    };
    if let Err(e) = res {
        log::warn!("could not save {}: {e:#}", w.path.display());
        if let Some(f) = &w.failed {
            f.store(true, Ordering::Relaxed);
        }
    }
}

/// A value (a data store) being read on a background thread.
pub struct Pending<T>(Option<crossbeam_channel::Receiver<T>>);

impl<T> Default for Pending<T> {
    fn default() -> Self {
        Pending(None)
    }
}

impl<T: Send + 'static> Pending<T> {
    /// Run `load` on a new thread, then `done` (to wake the UI).
    pub fn spawn(load: impl FnOnce() -> T + Send + 'static, done: impl FnOnce() + Send + 'static) -> Self {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let spawned = std::thread::Builder::new().name("lumen-load".into()).spawn(move || {
            let _ = tx.send(load());
            done();
        });
        match spawned {
            Ok(_) => Pending(Some(rx)),
            Err(_) => Pending(None),
        }
    }

    /// Still being read.
    pub fn is_pending(&self) -> bool {
        self.0.is_some()
    }

    /// The value, once it has been read (does not wait).
    pub fn try_take(&mut self) -> Option<T> {
        let rx = self.0.as_ref()?;
        match rx.try_recv() {
            Ok(v) => {
                self.0 = None;
                Some(v)
            }
            Err(crossbeam_channel::TryRecvError::Empty) => None,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                self.0 = None;
                None
            }
        }
    }

    /// The value, waiting for it if it is still being read.
    pub fn wait(&mut self) -> Option<T> {
        self.0.take().and_then(|rx| rx.recv().ok())
    }
}

fn writer() {
    loop {
        let w = {
            let mut st = STATE.lock();
            loop {
                if let Some(w) = st.queue.pop_front() {
                    st.busy = true;
                    break w;
                }
                CHANGED.wait(&mut st);
            }
        };
        run(w);
        STATE.lock().busy = false;
        CHANGED.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_values_arrive() {
        let mut p = Pending::spawn(|| 7, || {});
        assert_eq!(p.wait(), Some(7));
        assert!(!p.is_pending());
        let mut q = Pending::spawn(|| "x", || {});
        let mut got = None;
        while q.is_pending() {
            got = got.or(q.try_take());
        }
        assert_eq!(got, Some("x"));
        assert_eq!(Pending::<u8>::default().try_take(), None);
    }

    #[test]
    fn background_writes_land_and_flush_waits() {
        let d = std::env::temp_dir().join(format!("lumen-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("sub").join("tags.json");
        let failed = Arc::new(AtomicBool::new(false));
        for i in 0..20 {
            write_later(p.clone(), format!("{{\"n\":{i}}}").into_bytes(), Some(&failed));
        }
        flush();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"n\":19}", "the newest content wins");
        assert!(!failed.load(Ordering::Relaxed));
        write_now(&p, b"final").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"final");
        // A file that cannot be written reports it.
        let blocked = d.join("blocked");
        std::fs::create_dir_all(blocked.join("x.json")).unwrap();
        write_later(blocked.join("x.json"), b"{}".to_vec(), Some(&failed));
        flush();
        assert!(failed.load(Ordering::Relaxed));
        let names: Vec<String> = std::fs::read_dir(d.join("sub")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["tags.json".to_string()], "no temp files left");
        // Content made on the writer thread; one that cannot be made fails.
        failed.store(false, Ordering::Relaxed);
        write_later_with(p.clone(), || Some(b"built".to_vec()), Some(&failed));
        flush();
        assert_eq!(std::fs::read(&p).unwrap(), b"built");
        assert!(!failed.load(Ordering::Relaxed));
        write_later_with(d.join("none.json"), || None, Some(&failed));
        flush();
        assert!(failed.load(Ordering::Relaxed));
        assert!(!d.join("none.json").exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
