//! Browser mode: folder tree, thumbnail grid / details list, preview pane.

use super::commands::Command;
use super::icons as I;
use super::theme::{self, radius, size, space, text, Palette};
use super::tree::{DragFiles, FolderTree, TreeAction};
use super::safe;
use super::widgets;
use crate::app::Core;
use crate::catalog::{self, Entry, EntryKind, MediaFilter};
use crate::droptarget::{DropOp, Hover, Zone};
use crate::settings::{BrowserView, SortKey, ThumbCaption};
use crate::thumbs::{Thumb, ThumbKey};
use crossbeam_channel::Receiver;
use egui::{Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

/// Thumbnail caption: the file name (the details line below uses `text::CAPTION`).
const CAPTION_NAME: f32 = 12.5;
/// Preview pane: the picture's maximum height and the text block below it.
const PREVIEW_MAX_H: f32 = 180.0;
const PREVIEW_TEXT_H: f32 = 92.0;
/// Star size of the preview pane's tag row.
const PREVIEW_TAG_SIZE: f32 = 13.0;

/// Files shown at most with "Include subfolders".
const MAX_TREE_FILES: usize = 50_000;

/// Part of a folder listing from the background thread (a big folder comes
/// in batches; the last one has `done` set).
struct Listing {
    folder: PathBuf,
    /// `folder` spelled as on disk (a typed "c:\photos" is "C:\Photos").
    real: PathBuf,
    res: std::io::Result<Vec<Entry>>,
    mtime: Option<SystemTime>,
    /// "Include subfolders" stopped at its limit.
    cut: bool,
    done: bool,
    /// The folder holds a camera comparison project: its devices and scenes.
    project: Option<(usize, usize)>,
}

/// Look up a typed address on a thread: the path as spelled on disk, and
/// whether it is a folder (`None` when it is not there).
fn check_address(typed: PathBuf, ctx: &egui::Context) -> Receiver<(PathBuf, Option<bool>)> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let path = crate::fileops::true_case(&typed);
        let kind = std::fs::metadata(&path).ok().map(|m| m.is_dir());
        let _ = tx.send((path, kind));
        ctx.request_repaint();
    });
    rx
}

pub enum BrowserEvent {
    Navigate(PathBuf),
    Open(usize),
    Command(Command),
    DropFiles { target: PathBuf, files: Vec<PathBuf>, copy: bool },
    /// Thumbnails were dragged past the window edge: hand them to Windows drag and drop.
    DragOut(Vec<PathBuf>),
    NewFolderIn(PathBuf),
    AddFavorite(PathBuf),
    RemoveFavorite(PathBuf),
}

/// Width range of the folder sidebar: never more than 40% of the window, so the
/// grid keeps most of the space at any interface size.
pub fn sidebar_range(ctx: &egui::Context) -> std::ops::RangeInclusive<f32> {
    let hi = (ctx.content_rect().width() * 0.4).min(560.0);
    200.0f32.min(hi)..=hi
}

pub struct Browser {
    pub folder: PathBuf,
    /// The folder is a camera comparison project: its devices and scenes
    /// (the bar above the grid offers the Workbench).
    project: Option<(usize, usize)>,
    pub entries: Vec<Entry>,
    /// Display order: indices into `entries` after filtering and sorting.
    pub items: Vec<usize>,
    pub selected: HashSet<PathBuf>,
    pub focus: Option<usize>,
    anchor: Option<usize>,
    pub filter: String,
    pub media_filter: MediaFilter,
    pub flagged_only: bool,
    pub min_rating: u8,
    /// Show only files with this color label (0 = any).
    pub label_filter: u8,
    /// Files and folders among `items`, counted in `rebuild` (the status bar reads them every frame).
    counts: (usize, usize),
    /// Files in the folder before filtering ("3 of 120 files").
    total_files: usize,
    pub loading: bool,
    pub error: Option<String>,
    list_rx: Option<Receiver<Listing>>,
    /// The listing on its way is of a folder just opened: its batches show
    /// as they come. A folder listed again keeps its old entries on screen
    /// until the new listing is complete (in `partial` until then).
    live_listing: bool,
    /// Some of the listing on its way replaced `entries` already.
    listing_shown: bool,
    partial: Vec<Entry>,
    /// Show every picture and video under the folder, subfolders included.
    pub recursive: bool,
    /// The subfolder listing hit its limit (only the first files are shown).
    truncated: bool,
    /// The folder's modified time, read on a background thread (a slow or
    /// offline network folder must not stall the UI every 1.5 s).
    poll_rx: Option<Receiver<Option<SystemTime>>>,
    pub back: Vec<PathBuf>,
    pub forward: Vec<PathBuf>,
    address: Option<String>,
    /// The typed path is not there: shown beside the address field, which stays open.
    address_error: Option<&'static str>,
    /// The typed path being looked up: as spelled on disk, and whether it is
    /// a folder (`None`: not there).
    address_check: Option<Receiver<(PathBuf, Option<bool>)>>,
    pub tree: FolderTree,
    pub scroll_to_focus: bool,
    pub focus_filter: bool,
    dir_mtime: Option<SystemTime>,
    last_poll: Instant,
    typeahead: (String, Instant),
    /// Path to select once the listing arrives (e.g. after opening a file).
    pub pending_select: Option<PathBuf>,
    /// Paths to select once the listing arrives, after `pending_select`
    /// (files just pasted or dropped here).
    pub pending_selection: Option<HashSet<PathBuf>>,
    resort_needed: bool,
    /// List the folder again (e.g. "Include subfolders" changed).
    reload_needed: bool,
    right_w: f32,
    /// Set by the app while a modal dialog or tool window owns the keyboard.
    pub suppress_keys: bool,
    /// A few images from inside each folder in the grid, for folder thumbnails.
    peek: FolderPeek,
    /// Rubber-band selection in the grid: start point in content coordinates and
    /// the selection it started from (Ctrl adds to it).
    band: Option<(Pos2, HashSet<PathBuf>)>,
    /// Screen position of the grid content's top-left corner last frame (content
    /// coordinates = screen - origin; rows are virtualized).
    grid_origin: Pos2,
    /// Set by `arrange`: the folder, its previous custom order and sort key, for
    /// the app's undo list.
    pub arranged: Option<(PathBuf, Option<Vec<String>>, bool)>,
    /// Grid tooltips are held back after an in-app file drag until the pointer moves,
    /// so the drop target's name does not pop up like a leftover drag label.
    tips_after_drag: bool,
    /// Files dragged over the window from another program: the pointer and the
    /// folder a drop would go to (set by the app each frame).
    pub os_drop: Option<Hover>,
    /// Where folder tiles, rows and the empty area were drawn this frame while
    /// such a drag is over the window (the app finds the drop target in them).
    pub drop_zones: Vec<(Rect, Zone)>,
    /// Files cut with Ctrl+X, shown faded until they are pasted or something
    /// else is put on the clipboard, and the clipboard's number after the cut.
    cut: HashSet<PathBuf>,
    cut_seq: u32,
    cut_checked: Instant,
    /// Grid captions as shortened to fit their cells (measuring text for
    /// hundreds of cells every frame is slow).
    fitted: RefCell<FittedCaptions>,
}

/// Captions fitted to a cell width at a scale: the name with its middle left
/// out when too long, and the details line chosen to fit. Cleared when the
/// folder changes, and once many widths (a window being resized) or entries
/// have piled up.
#[derive(Default)]
struct FittedCaptions {
    /// (width in 1/8 points, pixels per point, details line) -> text -> shown.
    maps: HashMap<(u32, u32, bool), HashMap<String, String>>,
    entries: usize,
}

impl FittedCaptions {
    /// `text` as `fit` shortens it for `width` points at `ppp`, measured once.
    fn get(&mut self, width: f32, ppp: f32, details: bool, text: &str, fit: impl FnOnce() -> String) -> String {
        let key = ((width.max(0.0) * 8.0).round() as u32, ppp.to_bits(), details);
        if let Some(s) = self.maps.get(&key).and_then(|m| m.get(text)) {
            return s.clone();
        }
        if (self.maps.len() >= 16 && !self.maps.contains_key(&key)) || self.entries >= 50_000 {
            self.clear();
        }
        let s = fit();
        self.maps.entry(key).or_default().insert(text.to_string(), s.clone());
        self.entries += 1;
        s
    }

    fn clear(&mut self) {
        self.maps.clear();
        self.entries = 0;
    }
}

impl Browser {
    pub fn new(folder: PathBuf) -> Self {
        Browser {
            folder,
            project: None,
            entries: Vec::new(),
            items: Vec::new(),
            selected: HashSet::new(),
            focus: None,
            anchor: None,
            filter: String::new(),
            media_filter: MediaFilter::All,
            flagged_only: false,
            min_rating: 0,
            label_filter: 0,
            counts: (0, 0),
            total_files: 0,
            loading: false,
            error: None,
            list_rx: None,
            live_listing: false,
            listing_shown: false,
            partial: Vec::new(),
            recursive: false,
            truncated: false,
            poll_rx: None,
            back: Vec::new(),
            forward: Vec::new(),
            address: None,
            address_error: None,
            address_check: None,
            tree: FolderTree::default(),
            scroll_to_focus: false,
            focus_filter: false,
            dir_mtime: None,
            last_poll: Instant::now(),
            typeahead: (String::new(), Instant::now()),
            pending_select: None,
            pending_selection: None,
            resort_needed: false,
            reload_needed: false,
            right_w: 600.0,
            suppress_keys: false,
            tips_after_drag: true,
            os_drop: None,
            drop_zones: Vec::new(),
            cut: HashSet::new(),
            cut_seq: 0,
            cut_checked: Instant::now(),
            arranged: None,
            band: None,
            grid_origin: Pos2::ZERO,
            peek: FolderPeek::new(),
            fitted: RefCell::default(),
        }
    }

    /// Start listing `folder` in the background.
    pub fn load(&mut self, folder: PathBuf, ctx: &egui::Context, show_hidden: bool) {
        // The same folder typed with other capitals ("c:\photos" for "C:\Photos") is a refresh.
        let same = crate::fileops::same_path(&folder, &self.folder);
        self.live_listing = !same || self.entries.is_empty();
        self.listing_shown = false;
        self.partial.clear();
        if !same {
            self.project = None;
            widgets::clear_keyboard_focus(ctx);
            self.selected.clear();
            self.pending_selection = None;
            self.focus = None;
            self.anchor = None;
            self.filter.clear();
            // A whole tree can be huge: "Include subfolders" is for the folder it was turned on in.
            self.recursive = false;
            self.fitted.get_mut().clear();
        }
        self.folder = folder.clone();
        self.loading = true;
        self.error = None;
        self.dir_mtime = None;
        self.poll_rx = None;
        let (tx, rx) = crossbeam_channel::unbounded();
        let c = ctx.clone();
        let recursive = self.recursive;
        std::thread::spawn(move || {
            let real = crate::fileops::true_case(&folder);
            // Read before listing, so a change during the listing is seen by the next poll.
            let mtime = std::fs::metadata(&real).and_then(|m| m.modified()).ok();
            let (res, cut) = if recursive {
                let (v, cut) = catalog::list_tree(&real, show_hidden, MAX_TREE_FILES);
                (Ok(v), cut)
            } else {
                // Batches as they are found; the listing stops once nobody waits for it.
                let res = catalog::list_folder_batched(&real, show_hidden, catalog::LIST_BATCH, catalog::LIST_BATCH_TIME, |v| {
                    let sent = tx.send(Listing { folder: folder.clone(), real: real.clone(), res: Ok(v), mtime, cut: false, done: false, project: None }).is_ok();
                    c.request_repaint();
                    sent
                });
                (res.map(|()| Vec::new()), false)
            };
            let project = lumen_core::workbench::Workspace::load(&real).ok().map(|w| (w.project.devices.len(), w.project.scenes.len()));
            let _ = tx.send(Listing { folder, real, res, mtime, cut, done: true, project });
            c.request_repaint();
        });
        self.list_rx = Some(rx);
        self.tree.reveal(&self.folder.clone());
    }

    /// List the current folder again (files changed). Its sub-folders in the
    /// tree are listed again too, since folders may have been added or removed.
    pub fn reload(&mut self, ctx: &egui::Context, show_hidden: bool) {
        let keep_focus = self.focused_path();
        self.pending_select = self.pending_select.take().or(keep_focus);
        let f = self.folder.clone();
        self.tree.invalidate(&f);
        self.peek.forget_under(&f);
        let sel = self.selected.clone();
        self.load(f, ctx, show_hidden);
        self.selected = sel;
    }

    pub fn focused_path(&self) -> Option<PathBuf> {
        self.focus.and_then(|i| self.items.get(i)).and_then(|&e| self.entries.get(e)).map(|e| e.path.clone())
    }

    fn anchor_path(&self) -> Option<PathBuf> {
        self.anchor.and_then(|i| self.items.get(i)).and_then(|&e| self.entries.get(e)).map(|e| e.path.clone())
    }

    pub fn item(&self, i: usize) -> Option<&Entry> {
        self.items.get(i).map(|&e| &self.entries[e])
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        // Keep display order.
        self.items
            .iter()
            .map(|&e| &self.entries[e])
            .filter(|e| self.selected.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }

    /// Selected paths, or the focused one when nothing is selected.
    pub fn targets(&self) -> Vec<PathBuf> {
        let s = self.selected_paths();
        if s.is_empty() {
            self.focused_path().into_iter().collect()
        } else {
            s
        }
    }

    /// `files` were cut to the clipboard (its sequence number is now `seq`):
    /// they look faded until pasted, as in Explorer.
    pub fn set_cut(&mut self, files: Vec<PathBuf>, seq: u32) {
        self.cut = files.into_iter().collect();
        self.cut_seq = seq;
        self.cut_checked = Instant::now();
    }

    fn is_cut(&self, path: &Path) -> bool {
        !self.cut.is_empty() && self.cut.contains(path)
    }

    /// Media (non-folder) entries in display order.
    pub fn media_paths(&self) -> Vec<PathBuf> {
        self.items.iter().map(|&e| &self.entries[e]).filter(|e| e.is_media()).map(|e| e.path.clone()).collect()
    }

    /// Like [`Self::targets`] but without folders (uses the listing, no disk access).
    pub fn media_targets(&self) -> Vec<PathBuf> {
        let sel: Vec<&Entry> = self.items.iter().map(|&e| &self.entries[e]).filter(|e| self.selected.contains(&e.path)).collect();
        if sel.is_empty() {
            return self.focus.and_then(|i| self.item(i)).filter(|e| !e.is_folder()).map(|e| e.path.clone()).into_iter().collect();
        }
        sel.into_iter().filter(|e| !e.is_folder()).map(|e| e.path.clone()).collect()
    }

    pub fn image_paths(&self) -> Vec<PathBuf> {
        self.items.iter().map(|&e| &self.entries[e]).filter(|e| e.kind == EntryKind::Image).map(|e| e.path.clone()).collect()
    }

    pub fn index_of(&self, path: &Path) -> Option<usize> {
        self.items.iter().position(|&e| self.entries[e].path == path)
    }

    pub fn set_focus_path(&mut self, path: &Path) {
        if let Some(i) = self.index_of(path) {
            self.focus = Some(i);
            self.anchor = Some(i);
            self.selected.clear();
            self.selected.insert(path.to_path_buf());
            self.scroll_to_focus = true;
        }
    }

    /// Start typing in the address bar (Ctrl+L, Alt+D, F4).
    pub fn edit_address(&mut self) {
        self.address = Some(self.folder.display().to_string());
        self.address_error = None;
    }

    /// True while the folder tree has the keyboard (not the files, not the address bar).
    pub fn tree_focused(&self) -> bool {
        self.tree.focused && self.address.is_none()
    }

    /// F6 / Shift+F6: move the keyboard to the next (or previous) part of the
    /// browser, in the order address bar, folder tree, files.
    pub fn cycle_focus(&mut self, ctx: &egui::Context, forward: bool) {
        let now = if self.address.is_some() {
            0
        } else if self.tree.focused {
            1
        } else {
            2
        };
        // Leave any text field (the address bar, the filter box).
        ctx.memory_mut(|m| m.stop_text_input());
        self.address = None;
        self.address_error = None;
        match (now + if forward { 1 } else { 2 }) % 3 {
            0 => self.edit_address(),
            1 => {
                let f = self.folder.clone();
                self.tree.focus(&f);
            }
            _ => {
                self.tree.focused = false;
                self.scroll_to_focus = true;
            }
        }
    }

    /// True when a flag, rating or color label filter hides files.
    pub fn tag_filter_on(&self) -> bool {
        self.flagged_only || self.min_rating > 0 || self.label_filter > 0
    }

    /// True when the name filter, the media type or a flag, rating or label filter hides files.
    pub fn filters_on(&self) -> bool {
        !self.filter.is_empty() || self.tag_filter_on() || self.media_filter != MediaFilter::All
    }

    /// Show every file again: name, media type, flag, rating and label filters off.
    fn clear_filters(&mut self) {
        self.filter.clear();
        self.flagged_only = false;
        self.min_rating = 0;
        self.label_filter = 0;
        self.media_filter = MediaFilter::All;
        self.resort_needed = true;
    }

    /// Select the flagged files among those shown.
    pub fn select_flagged(&mut self, core: &Core) -> usize {
        self.selected = self.items.iter().map(|&e| &self.entries[e]).filter(|e| !e.is_folder() && core.tags.get(&e.path).flagged).map(|e| e.path.clone()).collect();
        self.selected.len()
    }

    /// The sort in effect for the open folder: its own arrangement when it has an
    /// active one, otherwise the sort chosen in the toolbar (custom order is per
    /// folder, so a folder without one falls back to name).
    pub fn sort_key(&self, core: &Core) -> SortKey {
        if core.orders.is_active(&self.folder) {
            SortKey::Custom
        } else if core.settings.sort_key == SortKey::Custom {
            SortKey::Name
        } else {
            core.settings.sort_key
        }
    }

    /// Pick `k` for the open folder: custom order turns this folder's
    /// arrangement on (starting from what is on screen); any other key is the
    /// toolbar sort and hides, but keeps, the arrangement.
    fn choose_sort(&mut self, core: &mut Core, k: SortKey) {
        if k == SortKey::Custom {
            if core.orders.has(&self.folder) {
                core.orders.set_active(&self.folder, true);
            } else {
                let names: Vec<String> = self.entries.iter().filter(|e| !e.is_folder()).map(|e| e.name.clone()).collect();
                core.orders.set(&self.folder, names);
            }
        } else {
            core.settings.sort_key = k;
            core.orders.set_active(&self.folder, false);
        }
        self.resort_needed = true;
    }

    pub fn mark_resort(&mut self) {
        self.resort_needed = true;
    }

    /// Re-apply sorting and filtering (keeps focus on the same file).
    pub fn rebuild(&mut self, core: &Core) {
        let focus_path = self.focused_path();
        let anchor_path = self.anchor_path();
        let s = &core.settings;
        let dims = |p: &Path| core.meta.get(p).and_then(|m| m.dims);
        let taken = |p: &Path| core.meta.get(p).and_then(|m| m.taken);
        let rating = |p: &Path| core.tags.get(p).rating;
        let flagged = |p: &Path| core.tags.get(p).flagged;
        let label = |p: &Path| core.tags.get(p).label;
        let key = self.sort_key(core);
        let positions = if key == SortKey::Custom { core.orders.positions(&self.folder) } else { Default::default() };
        let custom = |p: &Path| p.file_name().and_then(|n| positions.get(&n.to_string_lossy().to_lowercase()).copied());
        let cx = catalog::SortContext { dims: &dims, taken: &taken, rating: &rating, flagged: &flagged, label: &label, custom: &custom };
        catalog::sort_entries(&mut self.entries, key, s.sort_desc, s.folders_first, &cx);
        // Tags are only looked up when a flag, rating or label filter is on.
        let tag_filter = self.flagged_only || self.min_rating > 0 || self.label_filter > 0;
        self.items = (0..self.entries.len())
            .filter(|&i| {
                let e = &self.entries[i];
                if e.is_folder() {
                    return s.show_folders_in_grid && self.filter.is_empty() && !tag_filter;
                }
                let kind_ok = match self.media_filter {
                    MediaFilter::All => true,
                    MediaFilter::Images => e.kind == EntryKind::Image,
                    MediaFilter::Videos => e.kind == EntryKind::Video,
                };
                if !kind_ok || !catalog::matches_filter(&e.name, &self.filter) {
                    return false;
                }
                if !tag_filter {
                    return true;
                }
                let t = core.tags.get(&e.path);
                (!self.flagged_only || t.flagged) && t.rating >= self.min_rating && (self.label_filter == 0 || t.label == self.label_filter)
            })
            .collect();
        let folders = self.items.iter().filter(|&&e| self.entries[e].is_folder()).count();
        self.counts = (self.items.len() - folders, folders);
        self.total_files = self.entries.iter().filter(|e| !e.is_folder()).count();
        self.focus = focus_path.and_then(|p| self.index_of(&p)).or(if self.items.is_empty() { None } else { self.focus.map(|f| f.min(self.items.len() - 1)) });
        // Re-resolve the Shift-selection anchor by path: indices are stale after
        // a re-sort, filter change or reload. Fall back to the focus.
        self.anchor = anchor_path.and_then(|p| self.index_of(&p)).or(self.focus);
        if !self.selected.is_empty() {
            let present: HashSet<&Path> = self.entries.iter().map(|e| e.path.as_path()).collect();
            self.selected.retain(|p| present.contains(p.as_path()));
        }
    }

    /// Take the batches of the listing on its way: a folder just opened shows
    /// them at once (sorted as they come); focus and selection are settled
    /// once the listing is complete.
    fn receive_listing(&mut self, core: &mut Core) {
        let Some(rx) = &self.list_rx else { return };
        let mut got = Vec::new();
        let mut any = false;
        // (mtime, cut, error) of the last batch.
        let mut end: Option<(Option<SystemTime>, bool, Option<std::io::Error>)> = None;
        // The folder as spelled on disk (a typed "c:\photos" is "C:\Photos").
        let mut real_name = None;
        // A camera comparison project in the folder (sent with the last batch).
        let mut project = None;
        while let Ok(Listing { folder, real, res, mtime, cut, done, project: proj }) = rx.try_recv() {
            if folder != self.folder {
                continue;
            }
            if real != folder {
                real_name = Some(real);
            }
            if done {
                project = proj;
            }
            any = true;
            match res {
                Ok(v) => got.extend(v),
                Err(e) => {
                    end = Some((mtime, cut, Some(e)));
                    break;
                }
            }
            if done {
                end = Some((mtime, cut, None));
                break;
            }
        }
        if !any {
            return;
        }
        if let Some((_, _, Some(e))) = &end {
            let msg = format!("{e}");
            self.list_rx = None;
            self.loading = false;
            self.partial.clear();
            self.entries.clear();
            self.items.clear();
            self.error = Some(msg);
            return;
        }
        // Old item indices point into the old entry list: remember the
        // anchor by path before they change.
        let anchor_path = self.anchor_path();
        if self.live_listing || end.is_some() {
            let mut new = std::mem::take(&mut self.partial);
            new.extend(got);
            if !self.listing_shown {
                self.listing_shown = true;
                self.items.clear();
                self.entries.clear();
            }
            let needs_meta = matches!(core.settings.sort_key, SortKey::Dimensions | SortKey::DateTaken) || core.settings.browser_view == BrowserView::Details;
            if needs_meta {
                for e in new.iter().filter(|e| e.kind == EntryKind::Image) {
                    core.meta.request(&e.path);
                }
            }
            self.entries.extend(new);
            self.rebuild(core);
        } else {
            self.partial.extend(got);
        }
        let Some((mtime, cut, _)) = end else { return };
        self.list_rx = None;
        if let Some(real) = real_name {
            self.folder = real;
            self.tree.reveal(&self.folder.clone());
        }
        self.project = project;
        self.loading = false;
        self.dir_mtime = mtime;
        self.truncated = cut;
        if let Some(p) = self.pending_select.take() {
            self.set_focus_path(&p);
        } else if self.focus.is_none() && !self.items.is_empty() {
            // Focus the first media item so arrow keys work immediately.
            self.focus = self.items.iter().position(|&e| self.entries[e].is_media()).or(Some(0));
        }
        if let Some(i) = anchor_path.and_then(|p| self.index_of(&p)) {
            self.anchor = Some(i);
        }
        if let Some(sel) = self.pending_selection.take() {
            self.selected = sel;
        }
    }

    /// Called every frame: receive listings, poll for folder changes.
    pub fn tick(&mut self, core: &mut Core) {
        self.receive_listing(core);
        if self.resort_needed {
            self.resort_needed = false;
            self.rebuild(core);
        }
        // Cut files stop looking cut once the clipboard holds something else
        // (pasted and emptied, or copied over); a cheap check, a few times a second.
        if !self.cut.is_empty() && self.cut_checked.elapsed().as_millis() >= 300 {
            self.cut_checked = Instant::now();
            if crate::fileops::clipboard_seq() != self.cut_seq {
                self.cut.clear();
            }
        }
        if self.reload_needed {
            self.reload_needed = false;
            self.reload(&core.ctx, core.settings.show_hidden_files);
        }
        // Cheap change detection: a folder's mtime changes when files are added/removed/renamed.
        if let Some(rx) = &self.poll_rx {
            if let Ok(m) = rx.try_recv() {
                self.poll_rx = None;
                if !self.loading && m.is_some() && m != self.dir_mtime {
                    self.reload(&core.ctx, core.settings.show_hidden_files);
                }
            }
        } else if !self.loading && self.last_poll.elapsed().as_millis() > 1500 {
            self.last_poll = Instant::now();
            let (tx, rx) = crossbeam_channel::bounded(1);
            let (dir, known) = (self.folder.clone(), self.dir_mtime);
            let ctx = core.ctx.clone();
            let spawned = std::thread::Builder::new().name("lumen-folder-poll".into()).spawn(move || {
                let m = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
                // Wake the UI only when something changed.
                if tx.send(m).is_ok() && m.is_some() && m != known {
                    ctx.request_repaint();
                }
            });
            if spawned.is_ok() {
                self.poll_rx = Some(rx);
            }
        }
    }

    // ------------------------------------------------------------------ UI

    pub fn toolbar(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<BrowserEvent>) {
        let p = core.pal;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Very narrow (large interface size in a small window): Refresh stays on F5.
            let narrow = ui.available_width() < 470.0;
            if widgets::icon_button(ui, I::ARROW_LEFT, "Back (Alt+←)", false).clicked() {
                ev.push(BrowserEvent::Command(Command::GoBack));
            }
            if widgets::icon_button(ui, I::ARROW_RIGHT, "Forward (Alt+→)", false).clicked() {
                ev.push(BrowserEvent::Command(Command::GoForward));
            }
            if widgets::icon_button(ui, I::ARROW_UP, "Parent folder (Backspace)", false).clicked() {
                ev.push(BrowserEvent::Command(Command::GoUp));
            }
            if !narrow && widgets::icon_button(ui, I::ARROW_CLOCKWISE, "Refresh (F5)", false).clicked() {
                ev.push(BrowserEvent::Command(Command::Refresh));
            }
            ui.add_space(if narrow { 2.0 } else { 6.0 });

            // Adapt to the room left (points, so UI scale is included): first
            // Slideshow and Compare lose their labels, then the filter box
            // shrinks, the sort key and the Tools label go, and last Slideshow,
            // Compare and the view toggle move into the Tools menu.
            let room = ui.available_width();
            let filter_w = if room >= 900.0 {
                160.0
            } else if room >= 700.0 {
                120.0
            } else if room >= 440.0 {
                84.0
            } else {
                56.0
            };
            let mode_labels = room >= 1080.0;
            let sort_icon_only = room < 640.0;
            let tools_label = room >= 600.0;
            let modes_in_menu = room < 520.0;
            let view_in_menu = room < 440.0;

            // Address bar: breadcrumbs, click to edit.
            let addr_w = (ui.available_width() - self.right_w - 14.0).max(if room >= 440.0 { 120.0 } else { 64.0 });
            self.address_bar(ui, addr_w, &p, ev);
            ui.add_space(6.0);
            let right_start = ui.cursor().min.x;

            // Filter
            let filter_resp = ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text(format!("{}  Filter (Ctrl+F)", I::FUNNEL))
                    .desired_width(filter_w),
            );
            if self.focus_filter {
                filter_resp.request_focus();
                self.focus_filter = false;
            }
            let filter_resp = filter_resp.on_hover_text("Show only files whose names contain this text (Esc clears)");
            if filter_resp.changed() {
                self.resort_needed = true;
            }
            if filter_resp.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                self.filter.clear();
                self.resort_needed = true;
                filter_resp.surrender_focus();
            }
            ui.add_space(4.0);
            self.sort_button(ui, core, sort_icon_only, ev);
            ui.add_space(2.0);

            // Media type + flag/rating filters
            let filtered = self.tag_filter_on() || self.media_filter != MediaFilter::All || self.recursive;
            let filt = widgets::icon_button(ui, I::FUNNEL_SIMPLE, "Show: media type, flag, rating and color label", filtered);
            egui::Popup::menu(&filt).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.set_min_width(220.0);
                ui.label(RichText::new("Show").font(text::caption()).color(p.muted));
                for (f, label) in [(MediaFilter::All, "Images and videos"), (MediaFilter::Images, "Images only"), (MediaFilter::Videos, "Videos only")] {
                    if widgets::radio(ui, self.media_filter == f, label).on_hover_text("Which kinds of files the folder shows").clicked() {
                        self.media_filter = f;
                        self.resort_needed = true;
                    }
                }
                if widgets::checkbox(ui, &mut self.recursive, "Include subfolders").on_hover_text("Every picture and video under this folder in one view (phone DCIM folders, events split by day)").changed() {
                    self.reload_needed = true;
                }
                ui.separator();
                if widgets::checkbox(ui, &mut self.flagged_only, "Flagged only").on_hover_text(crate::ui::tips::command_tip(Command::ShowFlaggedOnly)).changed() {
                    self.resort_needed = true;
                }
                ui.horizontal(|ui| {
                    ui.label("Minimum rating").on_hover_text("Hide files rated below this many stars; click the same star again to clear");
                    if let Some(r) = widgets::star_rating(ui, self.min_rating, 13.0, &p) {
                        self.min_rating = r;
                        self.resort_needed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Color label").on_hover_text("Show only files with this label; click it again to clear");
                    for l in 1..=5u8 {
                        let [r, g, b] = crate::tags::LABEL_COLORS[l as usize];
                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
                        let on = self.label_filter == l;
                        ui.painter().circle_filled(rect.center(), if on || resp.hovered() { 7.0 } else { 6.0 }, Color32::from_rgb(r, g, b));
                        if on {
                            ui.painter().circle_stroke(rect.center(), 8.5, Stroke::new(1.5, p.text));
                        }
                        if resp.on_hover_text(crate::tags::LABEL_NAMES[l as usize]).clicked() {
                            self.label_filter = if on { 0 } else { l };
                            self.resort_needed = true;
                        }
                    }
                });
                if filtered {
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Select the files shown").on_hover_text("Select every file that passes the filter, ready to copy, move or compare").clicked() {
                            ev.push(BrowserEvent::Command(Command::SelectAll));
                            ui.close();
                        }
                        if ui.button("Clear filters").clicked() {
                            self.flagged_only = false;
                            self.min_rating = 0;
                            self.label_filter = 0;
                            self.media_filter = MediaFilter::All;
                            self.resort_needed = true;
                            if self.recursive {
                                self.recursive = false;
                                self.reload_needed = true;
                            }
                        }
                    });
                }
            });

            let details = core.settings.browser_view == BrowserView::Details;
            let (view_icon, view_tip) = if details { (I::SQUARES_FOUR, "Thumbnails view") } else { (I::LIST_DASHES, "Details view") };
            if !view_in_menu && widgets::icon_button(ui, view_icon, &format!("{view_tip} ({})", Command::ToggleDetails.shortcut()), false).clicked() {
                ev.push(BrowserEvent::Command(Command::ToggleDetails));
            }
            widgets::separator_v(ui);
            let modes = [(Command::Slideshow, "Slideshow"), (Command::Compare, "Compare")];
            if !modes_in_menu {
                for (cmd, label) in modes {
                    let tip = crate::ui::tips::command_tip(cmd);
                    let clicked = if mode_labels { tool_button(ui, cmd.icon(), label, false).on_hover_text(tip).clicked() } else { widgets::icon_button(ui, cmd.icon(), &tip, false).clicked() };
                    if clicked {
                        ev.push(BrowserEvent::Command(cmd));
                    }
                }
            }
            // Tools: batch work on the folder or the selection, and video mode.
            let tools = tool_button(ui, I::WRENCH, if tools_label { "Tools" } else { "" }, true).on_hover_text("Workbench, batch tools and video mode");
            egui::Popup::menu(&tools).show(|ui| {
                ui.set_min_width(250.0);
                let mut item = |ui: &mut Ui, cmd: Command, label: &str| {
                    if crate::ui::tips::menu_tip(widgets::menu_item(ui, cmd.icon(), label, &cmd.shortcut()), cmd).clicked() {
                        ev.push(BrowserEvent::Command(cmd));
                        ui.close();
                    }
                };
                if modes_in_menu {
                    for (cmd, label) in modes {
                        item(ui, cmd, label);
                    }
                    if view_in_menu {
                        item(ui, Command::ToggleDetails, view_tip);
                    }
                    ui.separator();
                }
                item(ui, Command::Workbench, "Workbench: compare devices...");
                item(ui, Command::OpenProject, "Open project...");
                ui.separator();
                item(ui, Command::BatchConvert, "Batch convert / resize...");
                item(ui, Command::BatchRename, "Batch rename...");
                item(ui, Command::ContactSheet, "Contact sheet...");
                item(ui, Command::FindDuplicates, "Find duplicates...");
                ui.separator();
                item(ui, Command::OpenVideoMode, "Video mode");
            });
            let used = ui.cursor().min.x - right_start;
            if (used - self.right_w).abs() > 1.0 {
                self.right_w = used;
                ui.ctx().request_repaint();
            }
        });
    }

    /// Sort as one split button: the left part shows the key and direction and
    /// reverses the direction on click; the caret opens the keys and options.
    fn sort_button(&mut self, ui: &mut Ui, core: &mut Core, icon_only: bool, ev: &mut Vec<BrowserEvent>) {
        let p = core.pal;
        let desc = core.settings.sort_desc;
        // An arranged order has no direction: a grip instead of the arrow.
        let effective = self.sort_key(core);
        let custom = effective == SortKey::Custom;
        let arrow = if custom {
            I::DOTS_SIX_VERTICAL
        } else if desc {
            I::ARROW_DOWN
        } else {
            I::ARROW_UP
        };
        let h = size::CONTROL;
        let key_text = if custom { "Custom order" } else { effective.label() };
        // When room is short the arrow goes first: the sort key is what people read.
        let key_g = Some(ui.painter().layout_no_wrap(key_text.to_string(), text::body(), p.text));
        let arrow_g = ui.painter().layout_no_wrap(if icon_only { String::new() } else { arrow.to_string() }, FontId::proportional(size::ICON_CARET), p.muted);
        let main_w = key_g.as_ref().map_or(0.0, |g| g.size().x + 6.0) + arrow_g.size().x + 20.0;
        let caret_w = 22.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::new(main_w + caret_w, h), Sense::hover());
        let main_r = Rect::from_min_size(rect.min, Vec2::new(main_w, h));
        let caret_r = Rect::from_min_max(Pos2::new(main_r.max.x, rect.min.y), rect.max);
        let main = ui.interact(main_r, ui.scope_id().with("sort-main"), Sense::click());
        let caret = ui.interact(caret_r, ui.scope_id().with("sort-keys"), Sense::click());
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&caret));
        if ui.is_rect_visible(rect) {
            let vis = ui.visuals();
            let painter = ui.painter();
            let cr = radius::CONTROL;
            painter.rect(rect, CornerRadius::same(cr), vis.widgets.inactive.weak_bg_fill, vis.widgets.inactive.bg_stroke, egui::StrokeKind::Inside);
            for (r, resp, hot, round) in [
                (main_r, &main, main.hovered(), CornerRadius { nw: cr, sw: cr, ne: 0, se: 0 }),
                (caret_r, &caret, caret.hovered() || open, CornerRadius { nw: 0, sw: 0, ne: cr, se: cr }),
            ] {
                if hot {
                    let fill = if resp.is_pointer_button_down_on() { vis.widgets.active.weak_bg_fill } else { vis.widgets.hovered.weak_bg_fill };
                    painter.rect_filled(r, round, fill);
                }
            }
            painter.vline(main_r.max.x, rect.y_range().shrink(6.0), Stroke::new(1.0, p.border));
            let mut x = main_r.min.x + 10.0;
            if let Some(g) = key_g {
                let w = g.size().x;
                painter.galley(Pos2::new(x, main_r.center().y - g.size().y / 2.0), g, p.text);
                x += w + 6.0;
            }
            painter.galley(Pos2::new(x, main_r.center().y - arrow_g.size().y / 2.0), arrow_g, if main.hovered() { p.text } else { p.muted });
            let caret_color = if caret.hovered() || open { p.text } else { p.muted };
            painter.text(caret_r.center() - Vec2::new(1.0, 0.0), Align2::CENTER_CENTER, I::CARET_DOWN, FontId::proportional(size::ICON_CARET), caret_color);
        }
        let dir = if desc { "descending" } else { "ascending" };
        let key = effective.label().to_lowercase();
        if custom {
            main.on_hover_text("Arranged by hand: drag thumbnails to change the order (Ctrl+Alt+Left / Right moves the selection)");
        } else if main.on_hover_text(format!("Sorted by {key}, {dir}. Click to reverse.")).clicked() {
            core.settings.sort_desc = !desc;
            self.resort_needed = true;
        }
        let caret = caret.on_hover_text("Sort by");
        let mut reset = false;
        let mut chosen: Option<SortKey> = None;
        egui::Popup::menu(&caret).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_min_width(200.0);
            for k in SortKey::ALL {
                if widgets::menu_toggle(ui, effective == k, k.label(), "").clicked() {
                    if matches!(k, SortKey::Dimensions | SortKey::DateTaken) {
                        for e in self.entries.iter().filter(|e| e.kind == EntryKind::Image) {
                            core.meta.request(&e.path);
                        }
                    }
                    chosen = Some(k);
                    ui.close();
                }
            }
            if custom && core.orders.has(&self.folder) {
                if widgets::menu_item(ui, I::TEXTBOX, "Number the files in this order...", "").on_hover_text("Batch rename keeps this order, so a counter in the name makes it permanent").clicked() {
                    ev.push(BrowserEvent::Command(Command::BatchRename));
                    ui.close();
                }
                if widgets::menu_item(ui, I::ARROW_COUNTER_CLOCKWISE, "Reset this folder's custom order", "").clicked() {
                    reset = true;
                    ui.close();
                }
            }
            ui.separator();
            let mut toggle = |ui: &mut Ui, on: &mut bool, label: &str| {
                if widgets::menu_toggle(ui, *on, label, "").clicked() {
                    *on = !*on;
                    self.resort_needed = true;
                }
            };
            toggle(ui, &mut core.settings.sort_desc, "Descending");
            toggle(ui, &mut core.settings.folders_first, "Folders first");
            toggle(ui, &mut core.settings.show_folders_in_grid, "Show folders");
        });
        if let Some(k) = chosen {
            self.choose_sort(core, k);
        }
        if reset {
            self.reset_order(core);
        }
    }

    /// The thumbnail size slider at the right of the status bar (thumbnails view only).
    pub fn status_size_slider(&mut self, ui: &mut Ui, core: &mut Core) {
        if core.settings.browser_view != BrowserView::Thumbnails {
            return;
        }
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            let mut ts = core.settings.thumb_size;
            let def = crate::settings::Settings::default().thumb_size;
            let r = ui.add(widgets::Slider::new(&mut ts, 80.0..=384.0).show_value(false).width(120.0).default_value(def));
            if r.on_hover_text("Thumbnail size (Ctrl+wheel; double-click to reset)").changed() {
                core.settings.thumb_size = ts;
            }
        });
        // In the status bar's right-to-left layout this is the gap before the next item.
        ui.add_space(space::L);
    }

    fn address_bar(&mut self, ui: &mut Ui, width: f32, p: &Palette, ev: &mut Vec<BrowserEvent>) {
        let h = 28.0;
        if let Some(text) = &mut self.address {
            // A path that is not there keeps the field open, with a note beside it.
            let note = self.address_error.map(|e| ui.painter().layout_no_wrap(format!("{}  {e}", I::WARNING), text::body(), p.danger));
            let gap = ui.spacing().item_spacing.x;
            let note_w = note.as_ref().map_or(0.0, |g| (g.size().x + 8.0 + gap).min(width * 0.5));
            let r = ui.add_sized([width - note_w, h], egui::TextEdit::singleline(text).id_salt("address-bar").hint_text("Type a folder path...").align(egui::Align2::LEFT_CENTER));
            if let Some(g) = note {
                let (rect, _) = ui.allocate_exact_size(Vec2::new(note_w - gap, h), Sense::hover());
                ui.painter().with_clip_rect(rect).galley(Pos2::new(rect.min.x + 6.0, rect.center().y - g.size().y / 2.0), g, p.danger);
            }
            if r.changed() {
                self.address_error = None;
                self.address_check = None;
            }
            if let Some(found) = self.address_check.as_ref().and_then(|rx| rx.try_recv().ok()) {
                self.address_check = None;
                match found {
                    (path, Some(true)) => ev.push(BrowserEvent::Navigate(path)),
                    // A file: open its folder with the file selected.
                    (path, Some(false)) => {
                        if let Some(parent) = path.parent() {
                            self.pending_select = Some(path.clone());
                            ev.push(BrowserEvent::Navigate(parent.to_path_buf()));
                        }
                    }
                    // Not there: say so and keep the text to correct.
                    (_, None) => {
                        self.address_error = Some("Folder not found");
                        return;
                    }
                }
                self.address = None;
                return;
            }
            if !r.has_focus() && !r.lost_focus() {
                r.request_focus();
            }
            if r.lost_focus() {
                // Consume Enter so the grid does not also open the focused item.
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                    let typed = text.trim().trim_matches('"').trim();
                    if !typed.is_empty() {
                        // Looked up on a thread (a network path may be slow); the
                        // field stays open until the answer comes. It takes the
                        // focus back now: egui reports `lost_focus` for two
                        // frames, and the next one would close the field.
                        self.address_check = Some(check_address(PathBuf::from(typed), ui.ctx()));
                        r.request_focus();
                        return;
                    }
                }
                self.address = None;
                self.address_error = None;
                self.address_check = None;
            }
            return;
        }
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
        ui.painter().rect(rect, CornerRadius::same(6), ui.visuals().extreme_bg_color, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        // Breadcrumb segments
        let mut segs: Vec<PathBuf> = self.folder.ancestors().map(|a| a.to_path_buf()).collect();
        segs.reverse();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(6.0, 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.set_clip_rect(rect.shrink(1.0));
        child.spacing_mut().item_spacing.x = 0.0;
        child.label(RichText::new(I::FOLDER).color(p.muted));
        child.add_space(4.0);
        // If too long, show only the trailing segments.
        let total_len: usize = segs.iter().map(|s| seg_name(s).len() + 3).sum();
        let max_chars = (width / 7.5) as usize;
        let mut skip = 0;
        if total_len > max_chars {
            let mut len = total_len;
            while skip + 1 < segs.len() && len > max_chars {
                len -= seg_name(&segs[skip]).len() + 3;
                skip += 1;
            }
            child.label(RichText::new("...").color(p.faint));
        }
        for (i, s) in segs.iter().enumerate().skip(skip) {
            if i > skip || skip > 0 {
                child.label(RichText::new(format!(" {} ", I::CARET_RIGHT)).color(p.faint).size(10.0));
            }
            let last = i == segs.len() - 1;
            let b = child.add(egui::Button::new(RichText::new(seg_name(s)).color(if last { p.text } else { p.muted })).frame(false).small());
            if b.clicked() && !last {
                ev.push(BrowserEvent::Navigate(s.clone()));
            }
        }
        if resp.clicked() {
            self.address = Some(self.folder.display().to_string());
        }
        resp.on_hover_text("Click to type a path");
    }

    pub fn sidebar(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<BrowserEvent>) {
        let p = core.pal;
        let favs = core.settings.favorites.clone();
        // A short sidebar (large interface size, small window) keeps the tree only.
        // A short window keeps the room for the folder tree.
        let show_preview = core.settings.show_preview_pane && ui.available_height() >= 460.0;
        let mut tree_bottom: Option<f32> = None;
        if show_preview {
            // Never let the preview take more than ~60% of a short sidebar.
            let max_h = safe::safe_clamp(safe::finite_or(ui.available_height(), 0.0) * 0.6, 180.0, PREVIEW_TEXT_H + PREVIEW_MAX_H + 24.0);
            // Tall enough for a picture above the file details.
            let min_h = (PREVIEW_TEXT_H + 150.0).min(max_h);
            let preview_h = safe::safe_clamp(core.settings.preview_height, min_h, max_h);
            let r = egui::Panel::bottom("preview-pane")
                .resizable(true)
                .default_size(preview_h)
                .size_range(min_h..=max_h)
                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 8)))
                .show(ui, |ui| {
                    // Content must never ask for more than the panel has, or a
                    // resizable panel grows a little every frame.
                    let h = ui.available_height();
                    ui.set_max_height(h);
                    // Nothing may draw above the panel onto the tree.
                    ui.set_clip_rect(ui.max_rect().expand2(Vec2::new(12.0, 8.0)).intersect(ui.clip_rect()));
                    self.preview_pane(ui, core, ev);
                });
            tree_bottom = Some(r.response.rect.min.y);
        }
        // The tree gets exactly the space above the preview pane (a bottom panel
        // only moves the cursor, which a scroll area would ignore).
        let mut rect = ui.available_rect_before_wrap();
        if let Some(b) = tree_bottom {
            rect.max.y = rect.max.y.min(b - 2.0).max(rect.min.y);
        }
        let mut tree_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Min)));
        tree_ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        self.tree.set_show_hidden(core.settings.show_hidden_files);
        self.tree.os_drop = self.os_drop.clone();
        // A click in the tree gives it the keyboard (a click in the grid takes it back).
        if pressed_in(ui, rect) {
            self.tree.focused = true;
        }
        let ctx = ui.ctx().clone();
        let shown = self.tree_focused() && !widgets::wants_keyboard(&ctx);
        let keys = shown && !self.suppress_keys && !egui::Popup::is_any_open(&ctx);
        let tree_action = self.tree.ui(&mut tree_ui, &self.folder.clone(), &favs, &p, shown, keys);
        self.drop_zones.append(&mut self.tree.drop_zones);
        ui.advance_cursor_after_rect(rect);
        if let Some(a) = tree_action {
            ev.push(match a {
                TreeAction::Navigate(path) => BrowserEvent::Navigate(path),
                TreeAction::AddFavorite(path) => BrowserEvent::AddFavorite(path),
                TreeAction::RemoveFavorite(path) => BrowserEvent::RemoveFavorite(path),
                TreeAction::NewFolderIn(path) => BrowserEvent::NewFolderIn(path),
                TreeAction::DropFiles { target, files, copy } => BrowserEvent::DropFiles { target, files, copy },
            });
        }
    }

    fn preview_pane(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<BrowserEvent>) {
        let p = core.pal;
        let Some(entry) = self.focus.and_then(|i| self.item(i)).cloned() else {
            widgets::empty_state(ui, &p, I::IMAGE, "No file selected", "Pick a picture or video to see it here.", None);
            return;
        };
        let avail = ui.available_size();
        // The text block below the picture is about 90 points tall (one line
        // more when the tag row wraps); the picture gets what is left (at most
        // 180 points) and is dropped when that is too little.
        let text_h = PREVIEW_TEXT_H + if entry.is_media() && super::tagrow::wraps(avail.x, PREVIEW_TAG_SIZE) { PREVIEW_TAG_SIZE + 6.0 } else { 0.0 };
        let img_h = (avail.y - text_h).min(PREVIEW_MAX_H);
        let mut dims = core.meta.get(&entry.path).and_then(|m| m.dims);
        if img_h >= 40.0 {
            self.preview_image(ui, core, &entry, Vec2::new(avail.x, img_h), &mut dims);
            ui.add_space(space::M);
        }
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add(egui::Label::new(RichText::new(&entry.name).font(text::body_strong()).color(p.text)).truncate());
        let mut line = Vec::new();
        if let Some((w, h)) = dims {
            line.push(format!("{w} × {h}"));
        }
        if entry.is_media() {
            line.push(catalog::human_size(entry.size));
        }
        line.push(if entry.is_folder() { "Folder".to_string() } else { crate::formats::type_name(&entry.ext) });
        ui.add(egui::Label::new(RichText::new(line.join("  ·  ")).color(p.muted).size(text::SMALL)).truncate());
        ui.add(egui::Label::new(RichText::new(catalog::format_time(entry.modified)).color(p.faint).size(text::SMALL)).truncate());
        if entry.is_media() {
            ui.add_space(space::XS);
            // A click works like the key: on the selected files, with a notice and undo.
            if let Some(c) = super::tagrow::tag_row(ui, core.tags.get(&entry.path), PREVIEW_TAG_SIZE, &p) {
                ev.push(BrowserEvent::Command(c));
            }
        }
    }

    /// The preview picture, aspect-fit to `size` (the pane's width, at most 180
    /// points tall) with rounded corners, centered horizontally.
    fn preview_image(&self, ui: &mut Ui, core: &mut Core, entry: &Entry, size: Vec2, dims: &mut Option<(u32, u32)>) {
        let p = core.pal;
        let cr = CornerRadius::same(radius::CARD);
        let key = ThumbKey::new(&entry.path, entry.size, entry.modified);
        let ready = if entry.is_media() {
            match core.thumbs.get(&key) {
                Thumb::Ready(t) => Some((t.tex.id(), t.tex.size_vec2(), t.source_dims, fade_in(ui.ctx(), t.ready_at))),
                Thumb::Pending => None,
                Thumb::Failed => None,
            }
        } else {
            None
        };
        if let Some((id, ts, source, alpha)) = ready {
            let s = cap_upscale((size.x / ts.x).min(size.y / ts.y), ts, source);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(size.x, ts.y * s), Sense::hover());
            let r = Rect::from_center_size(rect.center(), ts * s);
            if dims.is_none() {
                *dims = source;
            }
            ui.painter().add(egui::epaint::RectShape::filled(r, cr, Color32::WHITE.gamma_multiply(alpha)).with_texture(id, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))));
            return;
        }
        // Placeholder well: a folder, a thumbnail on the way or one that failed.
        let (rect, _) = ui.allocate_exact_size(Vec2::new(size.x, size.y.min(120.0)), Sense::hover());
        ui.painter().rect_filled(rect, cr, p.faint_bg);
        let (icon, font, color) = if !entry.is_media() {
            (I::FOLDER, theme::icon_fill(54.0), p.accent.gamma_multiply(0.8))
        } else if matches!(core.thumbs.get(&key), Thumb::Failed) {
            (I::IMAGE_BROKEN, FontId::proportional(28.0), p.faint)
        } else {
            (I::HOURGLASS, FontId::proportional(22.0), p.faint)
        };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, font, color);
    }

    pub fn central(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<BrowserEvent>) {
        let p = core.pal;
        // Mouse back / forward buttons go back and forward through folders, as in Explorer.
        if !self.suppress_keys && !super::overlay_open(ui.ctx()) {
            let (back, fwd) = ui.input(|i| (i.pointer.button_clicked(egui::PointerButton::Extra1), i.pointer.button_clicked(egui::PointerButton::Extra2)));
            if back {
                ev.push(BrowserEvent::Command(Command::GoBack));
            }
            if fwd {
                ev.push(BrowserEvent::Command(Command::GoForward));
            }
        }
        // A click in the grid (or the details list) gives it the keyboard back from the tree.
        if pressed_in(ui, ui.max_rect()) {
            self.tree.focused = false;
        }
        if let Some(err) = &self.error {
            widgets::error_state(ui, &p, "Can't open this folder", err, None);
            return;
        }
        if let Some((devices, scenes)) = self.project {
            project_bar(ui, devices, scenes, &p, ev);
        }
        // Files dragged in from another program: Ctrl or Shift over the empty
        // area copies or moves them into this folder (the app decides; the
        // folders inside are zones of their own, noted while they are drawn).
        let area = ui.available_rect_before_wrap();
        if let Some(h) = &self.os_drop {
            self.drop_zones.push((area.intersect(ui.clip_rect()), Zone::Background(self.folder.clone())));
            if h.on_background(area) {
                let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("browser-drop-area")));
                painter.with_clip_rect(area).rect(area.shrink(3.0), CornerRadius::same(radius::CARD), p.accent.gamma_multiply(0.08), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            }
        }
        if self.items.is_empty() {
            if !self.loading && self.filters_on() && !self.entries.is_empty() {
                // Every file is hidden by a filter: say so, with the way back.
                let body = "Every file in this folder is hidden by the filters.";
                if widgets::empty_state(ui, &p, I::FUNNEL, "No files match the filters", body, Some("Clear filters")).is_some_and(|r| r.on_hover_text("Show every file in the folder again").clicked()) {
                    self.clear_filters();
                }
                return;
            }
            if self.loading {
                ui.centered_and_justified(|ui| ui.spinner());
            } else {
                widgets::empty_state(ui, &p, I::IMAGES, "No images or videos in this folder", "Drop files or folders here, or pick a folder on the left.", None);
            }
            return;
        }
        match core.settings.browser_view {
            BrowserView::Thumbnails => self.grid(ui, core, ev),
            BrowserView::Details => self.details(ui, core, ev),
        }
        self.drag_out_check(ui, ev);
        self.keyboard(ui, core, ev);
    }

    fn grid(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<BrowserEvent>) {
        let p = core.pal;
        // Rows are exactly one cell apart (scrolling to the focus and the
        // rubber band compute row positions from this).
        ui.spacing_mut().item_spacing.y = 0.0;
        let ts = core.settings.thumb_size.clamp(64.0, 512.0);
        let captions = core.settings.caption();
        let caption_h = match captions {
            ThumbCaption::None => 0.0,
            ThumbCaption::Name => 24.0,
            ThumbCaption::NameDetails | ThumbCaption::NameDate => 36.0,
        };
        let pad = 8.0;
        let cell = Vec2::new(ts + pad * 2.0, ts + pad * 2.0 + caption_h);
        let avail_w = ui.available_width() - 12.0;
        let cols = ((avail_w / cell.x).floor() as usize).max(1);
        // Stretch cells to use the full width evenly.
        let cell = Vec2::new(avail_w / cols as f32, cell.y);
        let rows = self.items.len().div_ceil(cols);
        let n = self.items.len();

        // Ctrl + wheel resizes thumbnails.
        let (ctrl, wheel) = ui.input(|i| (i.modifiers.ctrl, super::wheel_delta(i)));
        if ctrl && wheel != 0.0 && ui.rect_contains_pointer(ui.max_rect()) {
            core.settings.thumb_size = (core.settings.thumb_size * (1.0 + wheel * 0.0015)).clamp(80.0, 384.0);
        }

        let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("grid", &self.folder));
        // Dragging empty space draws a selection rectangle, so it does not scroll.
        scroll = if ctrl {
            scroll.scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::DRAG)
        } else {
            scroll.scroll_source(egui::scroll_area::ScrollSource::SCROLL_BAR | egui::scroll_area::ScrollSource::MOUSE_WHEEL)
        };
        if self.scroll_to_focus {
            if let Some(f) = self.focus {
                let row = f / cols;
                let y = row as f32 * (cell.y + ui.spacing().item_spacing.y);
                let id = ui.make_persistent_id(egui::IdSalt::new(("grid", &self.folder)));
                let offset = egui::scroll_area::State::load(ui.ctx(), id).map(|s| s.clamped_offset().y).unwrap_or(0.0);
                let view_h = ui.available_height();
                if y < offset {
                    scroll = scroll.vertical_scroll_offset(y);
                } else if y + cell.y > offset + view_h {
                    scroll = scroll.vertical_scroll_offset(y + cell.y - view_h);
                }
            }
            self.scroll_to_focus = false;
        }
        // While thumbnails are dragged, holding the pointer near the top or bottom
        // edge scrolls, so files can be arranged across a long folder.
        let grid_rect = ui.available_rect_before_wrap();
        let dragging = egui::DragAndDrop::has_payload_of_type::<DragFiles>(ui.ctx());
        if dragging || self.band.is_some() {
            if let Some(pos) = ui.input(|i| i.pointer.hover_pos()).filter(|q| grid_rect.x_range().contains(q.x)) {
                let edge = 56.0;
                let dy = if (grid_rect.min.y - 4.0..grid_rect.min.y + edge).contains(&pos.y) {
                    pos.y - (grid_rect.min.y + edge)
                } else if (grid_rect.max.y - edge..grid_rect.max.y + 4.0).contains(&pos.y) {
                    pos.y - (grid_rect.max.y - edge)
                } else {
                    0.0
                };
                if dy != 0.0 {
                    let id = ui.make_persistent_id(egui::IdSalt::new(("grid", &self.folder)));
                    let offset = egui::scroll_area::State::load(ui.ctx(), id).map(|s| s.clamped_offset().y).unwrap_or(0.0);
                    scroll = scroll.vertical_scroll_offset((offset + dy * 0.35).max(0.0));
                    ui.ctx().request_repaint();
                }
            }
        }
        let mut reorder: Option<(Vec<PathBuf>, Option<usize>, bool)> = None;
        let mut clicked: Option<(usize, egui::Modifiers)> = None;
        let mut double: Option<usize> = None;
        let mut ctx_menu_for: Option<usize> = None;
        // Near a window edge egui can still report a cell under the window as hovered.
        let pointer_here = super::pointer_on_layer(ui);
        if egui::DragAndDrop::has_payload_of_type::<DragFiles>(ui.ctx()) {
            self.tips_after_drag = false;
        } else if ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
            self.tips_after_drag = true;
        }
        // No grid tooltips at all while a window is open: one that was already showing
        // when the window opened would otherwise stay on top of it.
        let tips = pointer_here && self.tips_after_drag && self.band.is_none() && !super::overlay_open(ui.ctx());
        // Registered before the cells so cells take precedence for clicks.
        let bg = ui.interact(ui.available_rect_before_wrap(), ui.scope_id().with("grid-bg"), Sense::click_and_drag());
        let sole = self.selected.len() <= 1;
        // Files dragged in from another program: the folder tiles on screen.
        let os = self.os_drop.clone();
        let mut zones: Vec<(Rect, Zone)> = Vec::new();
        let mut shown = 0..0;
        let out = scroll.show_rows(ui, cell.y, rows, |ui, range| {
            shown = range.clone();
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for row in range {
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    for c in 0..cols {
                        let i = row * cols + c;
                        if i >= n {
                            break;
                        }
                        let entry = &self.entries[self.items[i]];
                        let (rect, resp) = ui.allocate_exact_size(cell, Sense::click_and_drag());
                        let selected = self.selected.contains(&entry.path);
                        let focused = self.focus == Some(i);
                        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListItem, true, selected, cell_label(entry, (!entry.is_folder()).then(|| core.tags.get(&entry.path)))));
                        if focused && !self.tree_focused() {
                            widgets::list_focus(ui, &resp);
                        }
                        self.paint_cell(ui, core, entry, rect, ts, pad, captions, selected, focused, sole, resp.hovered() && pointer_here, self.is_cut(&entry.path), &p);
                        let mut drop_here = entry.is_folder() && resp.dnd_hover_payload::<DragFiles>().is_some();
                        if let (Some(h), true) = (&os, entry.is_folder()) {
                            let shown = rect.intersect(ui.clip_rect());
                            if shown.is_positive() {
                                zones.push((shown, Zone::Folder(entry.path.clone())));
                                drop_here |= h.on_folder(&entry.path, shown);
                            }
                        }
                        if drop_here {
                            ui.painter().rect_stroke(rect.shrink(4.0), CornerRadius::same(radius::CARD), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                        }
                        if resp.clicked() {
                            clicked = Some((i, ui.input(|inp| inp.modifiers)));
                        }
                        if resp.double_clicked() {
                            double = Some(i);
                        }
                        if resp.secondary_clicked() {
                            ctx_menu_for = Some(i);
                        }
                        if resp.drag_started() {
                            let files = if selected { self.selected_paths() } else { vec![entry.path.clone()] };
                            resp.dnd_set_drag_payload(DragFiles(files));
                        }
                        if entry.is_folder() {
                            if let Some(files) = resp.dnd_release_payload::<DragFiles>() {
                                // Explorer's rule, as for files dragged in from outside.
                                let m = ui.input(|inp| inp.modifiers);
                                let copy = crate::droptarget::drop_op(&files.0, &entry.path, m.ctrl, m.shift) == DropOp::Copy;
                                ev.push(BrowserEvent::DropFiles { target: entry.path.clone(), files: files.0.clone(), copy });
                            }
                        } else {
                            // Dropping on a file arranges: before it on its left half,
                            // after it on its right half.
                            let after = ui.input(|inp| inp.pointer.interact_pos()).is_some_and(|q| q.x > rect.center().x);
                            if resp.dnd_hover_payload::<DragFiles>().is_some() {
                                let x = if after { rect.max.x - 1.5 } else { rect.min.x + 1.5 };
                                let painter = ui.painter();
                                painter.line_segment([Pos2::new(x, rect.min.y + 4.0), Pos2::new(x, rect.max.y - 4.0)], Stroke::new(3.0, p.accent));
                                painter.circle_filled(Pos2::new(x, rect.min.y + 4.0), 4.0, p.accent);
                            }
                            if let Some(files) = resp.dnd_release_payload::<DragFiles>() {
                                reorder = Some((files.0.clone(), Some(i), after));
                            }
                        }
                        // A folder's tooltip would only repeat its caption.
                        let folder_tip_redundant = entry.is_folder() && captions != ThumbCaption::None && self.fit_name(ui, &entry.name, cell.x - 16.0) == entry.name;
                        if !tips || folder_tip_redundant {
                            continue;
                        }
                        let dims = core.meta.get(&entry.path).and_then(|m| m.dims);
                        let tip_entry = entry;
                        let sub = tip_entry.path.parent().filter(|d| *d != self.folder.as_path()).and_then(|d| d.strip_prefix(&self.folder).ok()).map(|d| d.display().to_string());
                        resp.on_hover_ui_at_pointer(|ui| {
                            ui.label(RichText::new(&tip_entry.name).strong());
                            if let Some(sub) = &sub {
                                ui.label(format!("in {sub}"));
                            }
                            if let Some((w, h)) = dims {
                                ui.label(format!("{w} × {h}"));
                            }
                            if tip_entry.is_media() {
                                ui.label(format!("{}  ·  {}", catalog::human_size(tip_entry.size), catalog::format_time(tip_entry.modified)));
                            }
                        });
                    }
                });
            }
        });
        self.prefetch_thumbs(core, shown, rows, cols);
        self.grid_origin = out.inner_rect.min - out.state.clamped_offset();
        self.drop_zones.append(&mut zones);
        self.rubber_band(ui, &bg, cell, cols, &p);
        // Dropped on the empty space after the last thumbnail: to the end.
        if reorder.is_none() {
            if let Some(files) = bg.dnd_release_payload::<DragFiles>() {
                reorder = Some((files.0.clone(), None, false));
            }
        }
        if let Some((files, target, after)) = reorder {
            self.arrange(core, &files, target, after);
        }
        if dragging {
            paint_drag_badge(ui, egui::DragAndDrop::payload::<DragFiles>(ui.ctx()).map(|f| f.0.len()).unwrap_or(0), &p);
        }
        // Clicking empty space clears the selection.
        if bg.clicked() && clicked.is_none() && !ui.input(|i| i.modifiers.ctrl || i.modifiers.shift) {
            self.selected.clear();
        }
        self.handle_clicks(clicked, double, ev);
        if let Some(i) = ctx_menu_for {
            let path = self.entries[self.items[i]].path.clone();
            if !self.selected.contains(&path) {
                self.selected.clear();
                self.selected.insert(path);
                self.focus = Some(i);
            }
        }
        self.context_menu(ui, &bg, ev, ctx_menu_for.is_some());
    }

    /// Drag on empty grid space draws a rectangle and selects the thumbnails it
    /// touches (Ctrl keeps the earlier selection). Works across virtualized rows
    /// from cell geometry, and the grid scrolls when the pointer nears an edge.
    fn rubber_band(&mut self, ui: &Ui, bg: &egui::Response, cell: Vec2, cols: usize, p: &Palette) {
        let pointer = ui.input(|i| i.pointer.interact_pos());
        if bg.drag_started() {
            if let Some(pos) = pointer {
                let base = if ui.input(|i| i.modifiers.ctrl) { self.selected.clone() } else { HashSet::new() };
                self.band = Some((pos - self.grid_origin.to_vec2(), base));
            }
        }
        let Some((start, base)) = &self.band else { return };
        if !bg.dragged() && !bg.drag_started() {
            self.band = None;
            return;
        }
        let Some(pos) = pointer else { return };
        let now = pos - self.grid_origin.to_vec2();
        let band = Rect::from_two_pos(*start, now);
        // Cell (row, col) covers x 6 + col*w .. +w, y row*h .. +h in content coordinates.
        let col_of = |x: f32| (((x - 6.0) / cell.x).floor().max(0.0) as usize).min(cols.saturating_sub(1));
        let (c0, c1) = (col_of(band.min.x), col_of(band.max.x));
        let (r0, r1) = ((band.min.y / cell.y).floor().max(0.0) as usize, (band.max.y / cell.y).floor().max(0.0) as usize);
        let mut sel = base.clone();
        for r in r0..=r1 {
            for c in c0..=c1 {
                let i = r * cols + c;
                if let Some(e) = self.items.get(i).map(|&e| &self.entries[e]) {
                    if !e.is_folder() && Rect::from_min_size(Pos2::new(6.0 + c as f32 * cell.x, r as f32 * cell.y), cell).shrink(8.0).intersects(band) {
                        sel.insert(e.path.clone());
                    }
                }
            }
        }
        self.selected = sel;
        let screen = band.translate(self.grid_origin.to_vec2());
        let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("grid-band")));
        let clip = bg.rect;
        painter.with_clip_rect(clip).rect(screen, CornerRadius::same(2), p.accent.gamma_multiply(0.12), Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
    }

    /// Put `files` (from this folder) before or after display item `target`, or at
    /// the end, in the folder's custom order, and switch to that order.
    pub fn arrange(&mut self, core: &mut Core, files: &[PathBuf], target: Option<usize>, after: bool) {
        if self.recursive {
            core.toasts.info("Arranging works inside one folder: turn off Include subfolders first.");
            return;
        }
        let target_path = target.and_then(|i| self.items.get(i)).map(|&e| self.entries[e].path.clone());
        if target_path.as_ref().is_some_and(|t| files.contains(t)) {
            return;
        }
        let moving: Vec<String> = files
            .iter()
            .filter(|f| f.parent() == Some(self.folder.as_path()))
            .filter_map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        if moving.is_empty() {
            return;
        }
        // The order on screen, including files hidden by a filter (they keep their places).
        let order: Vec<String> = self.entries.iter().filter(|e| !e.is_folder()).map(|e| e.name.clone()).collect();
        let target_name = target_path.as_ref().and_then(|t| t.file_name()).map(|n| n.to_string_lossy().into_owned());
        let arranged = lumen_core::order::move_names(&order, &moving, target_name.as_deref(), after);
        let was_active = core.orders.is_active(&self.folder);
        if arranged == order && was_active {
            return;
        }
        self.arranged = Some((self.folder.clone(), core.orders.get(&self.folder).map(|v| v.to_vec()), was_active));
        core.orders.set(&self.folder, arranged);
        if !was_active {
            core.toasts.info("This folder now has a custom order: the viewer and slideshow follow it. Other folders keep their sort.");
        }
        self.rebuild(core);
    }

    /// Move the selected files (or the focused one) one place earlier (`step` < 0)
    /// or later in the custom order, past the neighbouring file.
    pub fn nudge(&mut self, core: &mut Core, step: i32) {
        let is_file = |b: &Browser, i: usize| !b.entries[b.items[i]].is_folder();
        // Display positions of the moving files, found in one pass (selections can be large).
        let mut idx: Vec<usize> = (0..self.items.len()).filter(|&i| is_file(self, i) && self.selected.contains(&self.entries[self.items[i]].path)).collect();
        if idx.is_empty() {
            match self.focus.filter(|&i| i < self.items.len() && is_file(self, i)) {
                Some(i) => idx.push(i),
                None => return,
            }
        }
        let files: Vec<PathBuf> = idx.iter().map(|&i| self.entries[self.items[i]].path.clone()).collect();
        let moving: HashSet<usize> = idx.iter().copied().collect();
        let (first, last) = (idx[0], idx[idx.len() - 1]);
        let target = if step < 0 {
            (0..first).rev().find(|&i| is_file(self, i) && !moving.contains(&i))
        } else {
            (last + 1..self.items.len()).find(|&i| is_file(self, i) && !moving.contains(&i))
        };
        let Some(t) = target else { return };
        self.arrange(core, &files, Some(t), step > 0);
        if let Some(i) = self.focused_path().and_then(|p| self.index_of(&p)) {
            self.focus = Some(i);
        }
        self.scroll_to_focus = true;
    }

    /// Back to name order and forget this folder's custom order.
    pub fn reset_order(&mut self, core: &mut Core) {
        core.orders.clear(&self.folder);
        self.rebuild(core);
    }

    /// An in-app file drag (onto tree folders) that leaves the window becomes a
    /// Windows drag, so files can be dropped on Explorer or other programs.
    fn drag_out_check(&mut self, ui: &mut Ui, ev: &mut Vec<BrowserEvent>) {
        let ctx = ui.ctx().clone();
        let Some(files) = egui::DragAndDrop::payload::<DragFiles>(&ctx) else { return };
        let rect = ctx.content_rect();
        let (down, pos) = ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
        let outside = match pos {
            Some(p) => !rect.shrink(3.0).contains(p),
            None => true,
        };
        if down && outside && !files.0.is_empty() {
            egui::DragAndDrop::clear_payload(&ctx);
            ev.push(BrowserEvent::DragOut(files.0.clone()));
        }
    }

    fn handle_clicks(&mut self, clicked: Option<(usize, egui::Modifiers)>, double: Option<usize>, ev: &mut Vec<BrowserEvent>) {
        if let Some((i, m)) = clicked {
            let path = self.entries[self.items[i]].path.clone();
            if m.shift {
                let a = clamp_anchor(self.anchor, i, self.items.len());
                if !m.ctrl {
                    self.selected.clear();
                }
                for j in a.min(i)..=a.max(i) {
                    self.selected.insert(self.entries[self.items[j]].path.clone());
                }
            } else if m.ctrl {
                if !self.selected.remove(&path) {
                    self.selected.insert(path);
                }
                self.anchor = Some(i);
            } else {
                self.selected.clear();
                self.selected.insert(path);
                self.anchor = Some(i);
            }
            self.focus = Some(i);
        }
        if let Some(i) = double {
            ev.push(BrowserEvent::Open(i));
        }
    }

    /// A grid caption's name shortened in the middle to fit `width` (measured
    /// once per name and cell width).
    fn fit_name(&self, ui: &Ui, name: &str, width: f32) -> String {
        self.fitted.borrow_mut().get(width, ui.ctx().pixels_per_point(), false, name, || super::compare::middle_ellipsis(ui, name, &FontId::proportional(CAPTION_NAME), width))
    }

    /// Ask for the thumbnails of about a screen of rows below `shown` and half a
    /// screen above, nearest first. Called after the visible cells: a later
    /// request in a frame is served later, so the screen in view comes first.
    fn prefetch_thumbs(&self, core: &mut Core, shown: std::ops::Range<usize>, rows: usize, cols: usize) {
        let page = shown.len().max(1);
        let below = shown.end..(shown.end + page).min(rows);
        let above = shown.start.saturating_sub(page.div_ceil(2))..shown.start;
        for row in below.chain(above.rev()) {
            for &e in self.items.iter().skip(row * cols).take(cols) {
                let entry = &self.entries[e];
                if !entry.is_folder() {
                    let _ = core.thumbs.get(&ThumbKey::new(&entry.path, entry.size, entry.modified));
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_cell(&self, ui: &mut Ui, core: &mut Core, entry: &Entry, rect: Rect, ts: f32, pad: f32, captions: ThumbCaption, selected: bool, focused: bool, sole_selection: bool, hovered: bool, cut: bool, p: &Palette) {
        if !ui.is_rect_visible(rect) {
            return;
        }
        let painter = ui.painter();
        // One selected style (soft accent fill + 2 pt accent ring), a hover fill,
        // and the focus ring outside the card once the user moves with the keys
        // (left out when the focused cell is the only selected one: its ring says it).
        let card = rect.shrink(4.0);
        let cr = CornerRadius::same(radius::CARD);
        let hover = if p.dark { p.hover.gamma_multiply(0.6) } else { p.hover };
        let bg = if selected { p.selected_bg } else if hovered { hover } else { Color32::TRANSPARENT };
        painter.rect_filled(card, cr, bg);
        if selected {
            painter.rect_stroke(card, cr, Stroke::new(2.0, p.accent_text), egui::StrokeKind::Inside);
        }
        if focused && !(selected && sole_selection) && widgets::keyboard_focus_visible(ui.ctx()) {
            widgets::paint_focus_ring(painter, card, radius::CARD, p);
        }
        // A cut file (Ctrl+X) is drawn faded until it is pasted, as in Explorer.
        let mut faded = painter.clone();
        if cut {
            faded.multiply_opacity(0.4);
        }
        let painter = &faded;
        let img_area = Rect::from_min_size(Pos2::new(rect.center().x - ts / 2.0, rect.min.y + pad), Vec2::splat(ts));
        let mut dims = None;
        // Where the picture is drawn: the badges sit on its corners.
        let mut pic = img_area;
        match entry.kind {
            EntryKind::Folder => {
                painter.text(img_area.center(), Align2::CENTER_CENTER, I::FOLDER, super::theme::icon_fill(ts * 0.55), p.accent.gamma_multiply(0.85));
                // Like FastStone: the first pictures inside, fanned out on the folder.
                match self.peek.get(&entry.path) {
                    Some(imgs) if !imgs.is_empty() => {
                        let side = ts * 0.28;
                        let n = imgs.len() as f32;
                        for (k, e) in imgs.iter().enumerate() {
                            let key = ThumbKey::new(&e.path, e.size, e.modified);
                            let Thumb::Ready(t) = core.thumbs.get(&key) else { continue };
                            let tsz = t.tex.size_vec2();
                            let s = (side / tsz.x).min(side / tsz.y);
                            let c = img_area.center() + Vec2::new((k as f32 - (n - 1.0) / 2.0) * side * 0.66, ts * 0.06 + (k as f32 - (n - 1.0) / 2.0).abs() * ts * 0.02);
                            let r = Rect::from_center_size(c, tsz * s);
                            painter.rect_filled(r.expand(2.5).translate(Vec2::new(0.0, 1.5)), CornerRadius::same(3), Color32::from_black_alpha(80));
                            painter.rect_filled(r.expand(2.0), CornerRadius::same(2), Color32::WHITE);
                            let mut mesh = egui::Mesh::with_texture(t.tex.id());
                            mesh.add_rect_with_uv(r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                            painter.add(egui::Shape::mesh(mesh));
                        }
                    }
                    Some(_) => {}
                    None => ui.ctx().request_repaint_after(std::time::Duration::from_millis(250)),
                }
            }
            _ => {
                let key = ThumbKey::new(&entry.path, entry.size, entry.modified);
                match core.thumbs.get(&key) {
                    Thumb::Ready(t) => {
                        dims = t.source_dims;
                        let tsz = t.tex.size_vec2();
                        let s = cap_upscale((ts / tsz.x).min(ts / tsz.y), tsz, t.source_dims);
                        let r = Rect::from_center_size(img_area.center(), tsz * s);
                        pic = r;
                        // Fades in over the skeleton, rounded, on a soft shadow.
                        let alpha = fade_in(ui.ctx(), t.ready_at);
                        if alpha < 1.0 {
                            paint_skeleton(painter, img_area, ts, 1.0 - alpha, ui.input(|i| i.time), p);
                        }
                        let tcr = CornerRadius::same(THUMB_RADIUS);
                        let shadow = egui::Shadow { offset: [0, 2], blur: 6, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }).gamma_multiply(alpha) };
                        painter.add(shadow.as_shape(r, tcr));
                        painter.add(egui::epaint::RectShape::filled(r, tcr, Color32::WHITE.gamma_multiply(alpha)).with_texture(t.tex.id(), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))));
                        if entry.kind == EntryKind::Video {
                            painter.circle_filled(r.center(), 16.0, Color32::from_black_alpha(140));
                            painter.text(r.center() + Vec2::new(1.5, 0.0), Align2::CENTER_CENTER, I::PLAY, super::theme::icon_fill(16.0), Color32::WHITE);
                        }
                    }
                    Thumb::Pending => {
                        paint_skeleton(painter, img_area, ts, 1.0, ui.input(|i| i.time), p);
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                    }
                    Thumb::Failed => {
                        let icon = if entry.kind == EntryKind::Video { I::FILM_STRIP } else { I::IMAGE_BROKEN };
                        painter.text(img_area.center(), Align2::CENTER_CENTER, icon, FontId::proportional(ts * 0.3), p.faint);
                        painter.text(img_area.center() + Vec2::new(0.0, ts * 0.25), Align2::CENTER_CENTER, entry.ext.to_uppercase(), FontId::proportional(11.0), p.faint);
                    }
                }
            }
        }
        // Badges on the picture's top corners, each a dark 18 pt pill: flag and
        // color label on the left, the stars on the right. A picture too small
        // to hold them (a tiny icon, a thin panorama) uses the square thumbnail
        // area instead.
        if entry.is_media() {
            let tag = core.tags.get(&entry.path);
            let box_ = if pic.width() >= 96.0 && pic.height() >= 40.0 { pic } else { img_area };
            let (inset, h) = (5.0, 18.0);
            let top = box_.min.y + inset;
            let pill_bg = Color32::from_black_alpha(150);
            let mut w = 0.0;
            if tag.flagged {
                w += 16.0;
            }
            if tag.label > 0 {
                w += 14.0;
            }
            if w > 0.0 {
                let pill = Rect::from_min_size(Pos2::new(box_.min.x + inset, top), Vec2::new(w + 6.0, h));
                painter.rect_filled(pill, CornerRadius::same(radius::SMALL), pill_bg);
                let mut x = pill.min.x + 3.0;
                if tag.flagged {
                    painter.text(Pos2::new(x + 8.0, pill.center().y), Align2::CENTER_CENTER, I::FLAG, super::theme::icon_fill(11.5), p.accent);
                    x += 16.0;
                }
                if tag.label > 0 {
                    let c = crate::tags::LABEL_COLORS[tag.label as usize % 6];
                    painter.circle_filled(Pos2::new(x + 7.0, pill.center().y), 5.0, Color32::from_rgb(c[0], c[1], c[2]));
                }
            }
            if tag.rating > 0 {
                let stars: String = I::STAR.repeat(tag.rating as usize);
                let galley = painter.layout_no_wrap(stars, super::theme::icon_fill(10.5), Color32::from_rgb(250, 196, 60));
                let pill = Rect::from_min_size(Pos2::new(box_.max.x - inset - galley.size().x - 10.0, top), Vec2::new(galley.size().x + 10.0, h));
                painter.rect_filled(pill, CornerRadius::same(radius::SMALL), pill_bg);
                painter.galley(Pos2::new(pill.min.x + 5.0, pill.center().y - galley.size().y / 2.0), galley, Color32::WHITE);
            }
        }
        if captions != ThumbCaption::None {
            let name_rect = Rect::from_min_max(Pos2::new(rect.min.x + 8.0, img_area.max.y + 4.0), Pos2::new(rect.max.x - 8.0, rect.max.y - 4.0));
            // One line; a long name loses its middle, so its start and its
            // extension stay readable (the tooltip has the whole name).
            let font = FontId::proportional(CAPTION_NAME);
            let shown = self.fit_name(ui, &entry.name, name_rect.width());
            let galley = ui.painter().layout_no_wrap(shown, font, p.text);
            let painter = ui.painter().with_clip_rect(Rect::from_min_max(name_rect.min, Pos2::new(name_rect.max.x, name_rect.min.y + 17.0)));
            painter.galley(Pos2::new(name_rect.center().x - galley.size().x / 2.0, name_rect.min.y), galley, p.text);
            if captions == ThumbCaption::Name {
                return;
            }
            let sub = if !entry.is_media() {
                "Folder".into()
            } else if captions == ThumbCaption::NameDate {
                if entry.kind == EntryKind::Image {
                    core.meta.request(&entry.path);
                }
                let taken = core.meta.get(&entry.path).and_then(|m| m.taken);
                match taken.and_then(|t| chrono::DateTime::from_timestamp(t, 0)) {
                    Some(dt) => dt.naive_utc().format("%Y-%m-%d %H:%M").to_string(),
                    None => catalog::format_time(entry.modified),
                }
            } else {
                let d = dims.or_else(|| core.meta.get(&entry.path).and_then(|m| m.dims));
                let size = catalog::human_size(entry.size);
                match d {
                    Some((w, h)) => {
                        // Narrow cells: drop the file size, then the dimensions.
                        let full = format!("{w}×{h}  ·  {size}");
                        let ppp = ui.ctx().pixels_per_point();
                        self.fitted.borrow_mut().get(name_rect.width(), ppp, true, &full, || {
                            let font = FontId::proportional(text::CAPTION);
                            let fits = |t: &str| ui.painter().layout_no_wrap(t.to_string(), font.clone(), p.faint).size().x <= name_rect.width();
                            let dims_only = format!("{w}×{h}");
                            if fits(&full) {
                                full.clone()
                            } else if fits(&dims_only) {
                                dims_only
                            } else {
                                size
                            }
                        })
                    }
                    None => size,
                }
            };
            ui.painter().with_clip_rect(name_rect).text(Pos2::new(name_rect.center().x, name_rect.min.y + 25.0), Align2::CENTER_CENTER, sub, FontId::proportional(text::CAPTION), p.faint);
        }
    }

    fn details(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<BrowserEvent>) {
        let mut reorder: Option<(Vec<PathBuf>, Option<usize>, bool)> = None;
        let mut folder_drop: Option<(PathBuf, Vec<PathBuf>, bool)> = None;
        use egui_extras::TableBuilder;
        let p = core.pal;
        let n = self.items.len();
        let mut clicked = None;
        let mut double = None;
        let mut ctx_for = None;
        let mut sort_click: Option<SortKey> = None;
        let bg = ui.interact(ui.available_rect_before_wrap(), ui.scope_id().with("details-bg"), Sense::click());
        // Columns by priority: a narrow list keeps name, size, date and rating.
        let avail = ui.available_width();
        let cols: Vec<DetailCol> = DetailCol::ALL
            .into_iter()
            .filter(|c| match c {
                DetailCol::Dimensions => avail >= 700.0,
                DetailCol::Type => avail >= 820.0,
                DetailCol::Taken => avail >= 960.0,
                _ => true,
            })
            .collect();
        let full_x = ui.max_rect().x_range();
        let mut head_bottom = None;
        // Files dragged in from another program: the folder rows on screen.
        let os = self.os_drop.clone();
        let mut zones: Vec<(Rect, Zone)> = Vec::new();
        ui.scope(|ui| {
            // Rows sit edge to edge (the zebra marks them), and column lines show only
            // while a resize handle is hovered or dragged.
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.visuals_mut().widgets.noninteractive.bg_stroke = Stroke::NONE;
            let mut table = TableBuilder::new(ui)
                .id_salt(("details", cols.len()))
                .striped(true)
                .resizable(true)
                .sense(Sense::click_and_drag())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
            for c in &cols {
                table = table.column(c.column());
            }
            if self.scroll_to_focus {
                if let Some(f) = self.focus {
                    table = table.scroll_to_row(f, None);
                }
                self.scroll_to_focus = false;
            }
            let sk = self.sort_key(core);
            let desc = core.settings.sort_desc;
            table
                .header(size::CONTROL, |mut h| {
                    for c in &cols {
                        h.col(|ui| {
                            let Some(key) = c.sort_key() else { return };
                            let sorted = key == sk;
                            let color = if sorted { p.text } else { p.muted };
                            let mut job = egui::text::LayoutJob::default();
                            let fmt = |font: FontId, color: Color32| egui::TextFormat { font_id: font, color, valign: egui::Align::Center, ..Default::default() };
                            job.append(c.title(), 0.0, fmt(theme::semibold(text::SMALL), color));
                            if sorted {
                                job.append(if desc { I::CARET_DOWN } else { I::CARET_UP }, 4.0, fmt(FontId::proportional(size::ICON_CARET - 2.0), p.muted));
                            }
                            let add = |ui: &mut Ui| ui.add(egui::Label::new(job).sense(Sense::click()).selectable(false)).on_hover_cursor(egui::CursorIcon::PointingHand);
                            let r = if c.right_aligned() {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.add_space(space::L);
                                    add(ui)
                                })
                                .inner
                            } else {
                                add(ui)
                            };
                            if r.clicked() {
                                sort_click = Some(key);
                            }
                        });
                    }
                    head_bottom = Some(h.response().rect.bottom());
                })
                .body(|body| {
                    body.rows(size::LIST_ROW, n, |mut row| {
                        let i = row.index();
                        let entry = self.entries[self.items[i]].clone();
                        let selected = self.selected.contains(&entry.path);
                        row.set_selected(selected);
                        if entry.kind == EntryKind::Image {
                            core.meta.request(&entry.path);
                        }
                        let qm = core.meta.get(&entry.path);
                        let cut = self.is_cut(&entry.path);
                        // The visible part of the row (it may be scrolled half out of view).
                        let mut clip: Option<Rect> = None;
                        for c in &cols {
                            row.col(|ui| {
                                clip = Some(ui.clip_rect());
                                let muted = |ui: &mut Ui, t: String| {
                                    ui.add(egui::Label::new(RichText::new(t).color(p.muted)).truncate().selectable(false));
                                };
                                match c {
                                    DetailCol::Icon => self.row_icon(ui, core, &entry, cut, &p),
                                    DetailCol::Name => {
                                        // A cut file (Ctrl+X) is faded until it is pasted.
                                        let color = if cut { p.text.gamma_multiply(0.45) } else { p.text };
                                        ui.add(egui::Label::new(RichText::new(&entry.name).color(color)).truncate().selectable(false));
                                    }
                                    DetailCol::Size => {
                                        if entry.is_media() {
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                ui.add_space(space::L);
                                                muted(ui, catalog::human_size(entry.size));
                                            });
                                        }
                                    }
                                    DetailCol::Type => muted(ui, if entry.is_folder() { "Folder".into() } else { crate::formats::type_name(&entry.ext) }),
                                    DetailCol::Dimensions => {
                                        if let Some((w, h)) = qm.and_then(|m| m.dims) {
                                            muted(ui, format!("{w} × {h}"));
                                        }
                                    }
                                    DetailCol::Modified => muted(ui, catalog::format_time(entry.modified)),
                                    DetailCol::Taken => {
                                        if let Some(dt) = qm.and_then(|m| m.taken).and_then(|t| chrono::DateTime::from_timestamp(t, 0)) {
                                            muted(ui, dt.format("%Y-%m-%d %H:%M").to_string());
                                        }
                                    }
                                    DetailCol::Rating => {
                                        let r = core.tags.get(&entry.path).rating;
                                        if r > 0 {
                                            ui.label(RichText::new(I::STAR.repeat(r as usize)).font(theme::icon_fill(11.0)).color(p.star));
                                        }
                                    }
                                }
                            });
                        }
                        let resp = row.response();
                        if resp.clicked() {
                            clicked = Some((i, resp.ctx.input(|inp| inp.modifiers)));
                        }
                        if resp.double_clicked() {
                            double = Some(i);
                        }
                        if resp.secondary_clicked() {
                            ctx_for = Some(i);
                        }
                        if resp.drag_started() {
                            let files = if selected { self.selected_paths() } else { vec![entry.path.clone()] };
                            resp.dnd_set_drag_payload(DragFiles(files));
                        }
                        if entry.is_folder() {
                            let shown = clip.map(|c| {
                                let (y0, y1) = (resp.rect.min.y.max(c.min.y), resp.rect.max.y.min(c.max.y));
                                Rect::from_x_y_ranges(resp.rect.x_range(), y0..=y1.max(y0))
                            });
                            let mut drop_here = resp.dnd_hover_payload::<DragFiles>().is_some();
                            if let (Some(h), Some(shown)) = (&os, shown.filter(|r| r.is_positive())) {
                                zones.push((shown, Zone::Folder(entry.path.clone())));
                                drop_here |= h.on_folder(&entry.path, shown);
                            }
                            if drop_here {
                                let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("details-drop"));
                                let painter = resp.ctx.layer_painter(layer).with_clip_rect(shown.unwrap_or(resp.rect));
                                painter.rect_stroke(resp.rect.shrink(1.0), CornerRadius::same(radius::SMALL), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                            }
                            if let Some(files) = resp.dnd_release_payload::<DragFiles>() {
                                // Explorer's rule, as for files dragged in from outside.
                                let m = resp.ctx.input(|inp| inp.modifiers);
                                let copy = crate::droptarget::drop_op(&files.0, &entry.path, m.ctrl, m.shift) == DropOp::Copy;
                                folder_drop = Some((entry.path.clone(), files.0.clone(), copy));
                            }
                        } else {
                            // Dropping on a row arranges: above it on its upper half, below on its lower half.
                            let after = resp.ctx.input(|inp| inp.pointer.interact_pos()).is_some_and(|q| q.y > resp.rect.center().y);
                            if resp.dnd_hover_payload::<DragFiles>().is_some() {
                                let y = if after { resp.rect.max.y } else { resp.rect.min.y };
                                let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("details-insert"));
                                resp.ctx.layer_painter(layer).hline(resp.rect.x_range(), y, Stroke::new(2.5, p.accent));
                            }
                            if let Some(files) = resp.dnd_release_payload::<DragFiles>() {
                                reorder = Some((files.0.clone(), Some(i), after));
                            }
                        }
                    });
                });
        });
        self.drop_zones.append(&mut zones);
        if let Some((target, files, copy)) = folder_drop {
            ev.push(BrowserEvent::DropFiles { target, files, copy });
        }
        if let Some((files, target, after)) = reorder {
            self.arrange(core, &files, target, after);
        }
        if let Some(y) = head_bottom {
            ui.painter().hline(full_x, y, Stroke::new(1.0, p.border));
        }
        if let Some(k) = sort_click {
            if self.sort_key(core) == k {
                core.settings.sort_desc = !core.settings.sort_desc;
            } else {
                self.choose_sort(core, k);
                core.settings.sort_desc = false;
            }
            self.resort_needed = true;
        }
        self.handle_clicks(clicked, double, ev);
        if let Some(i) = ctx_for {
            let path = self.entries[self.items[i]].path.clone();
            if !self.selected.contains(&path) {
                self.selected.clear();
                self.selected.insert(path);
                self.focus = Some(i);
            }
        }
        self.context_menu(ui, &bg, ev, ctx_for.is_some());
    }

    /// The details row's first column: a 20 pt thumbnail (folder icon for folders,
    /// a type icon while the thumbnail loads or when it failed).
    fn row_icon(&self, ui: &mut Ui, core: &mut Core, entry: &Entry, cut: bool, p: &Palette) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
        // A cut file (Ctrl+X) is faded until it is pasted.
        let fade = if cut { 0.4 } else { 1.0 };
        let icon = |icon: &str, font: FontId, color: Color32| ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, font, color.gamma_multiply(fade));
        match entry.kind {
            EntryKind::Folder => {
                icon(I::FOLDER, theme::icon_fill(16.0), p.accent.gamma_multiply(0.85));
            }
            kind => {
                let key = ThumbKey::new(&entry.path, entry.size, entry.modified);
                match core.thumbs.get(&key) {
                    Thumb::Ready(t) => {
                        let ts = t.tex.size_vec2();
                        let s = (rect.width() / ts.x).min(rect.height() / ts.y);
                        let r = Rect::from_center_size(rect.center(), ts * s);
                        let shape = egui::epaint::RectShape::filled(r, CornerRadius::same(2), Color32::WHITE.gamma_multiply(fade)).with_texture(t.tex.id(), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)));
                        ui.painter().add(shape);
                    }
                    _ => {
                        icon(if kind == EntryKind::Video { I::FILM_STRIP } else { I::IMAGE }, FontId::proportional(size::ICON), p.faint);
                    }
                }
            }
        }
    }

    fn context_menu(&mut self, ui: &mut Ui, bg: &egui::Response, ev: &mut Vec<BrowserEvent>, open_now: bool) {
        let popup_id = ui.scope_id().with("item-context");
        let has_sel = !self.selected.is_empty() || self.focus.is_some();
        let build = |ui: &mut Ui, ev: &mut Vec<BrowserEvent>| {
            let item = |ui: &mut Ui, cmd: Command, ev: &mut Vec<BrowserEvent>| {
                if crate::ui::tips::menu_tip(widgets::menu_item(ui, cmd.icon(), &cmd.label(), &cmd.shortcut()), cmd).clicked() {
                    ev.push(BrowserEvent::Command(cmd));
                    ui.close();
                }
            };
            if has_sel {
                item(ui, Command::OpenViewer, ev);
                item(ui, Command::Compare, ev);
                item(ui, Command::Slideshow, ev);
                ui.separator();
                item(ui, Command::CutFiles, ev);
                item(ui, Command::CopyFiles, ev);
                item(ui, Command::CopyTo, ev);
                item(ui, Command::MoveTo, ev);
                item(ui, Command::Rename, ev);
                item(ui, Command::Delete, ev);
                ui.separator();
                item(ui, Command::RotateLeft, ev);
                item(ui, Command::RotateRight, ev);
                super::tagrow::rate_tag_menu(ui, |ui, c| item(ui, c, ev));
                widgets::submenu(ui, I::WRENCH, "Tools", |ui| {
                    item(ui, Command::BatchConvert, ev);
                    item(ui, Command::BatchRename, ev);
                    item(ui, Command::ContactSheet, ev);
                    item(ui, Command::FindDuplicates, ev);
                    item(ui, Command::SetWallpaper, ev);
                    item(ui, Command::OpenWithEditor, ev);
                    ui.separator();
                    item(ui, Command::CreateMultiPage, ev);
                    item(ui, Command::ImageStrip, ev);
                    item(ui, Command::CreateZip, ev);
                    item(ui, Command::Print, ev);
                    ui.separator();
                    item(ui, Command::EditComment, ev);
                    item(ui, Command::RemoveMetadata, ev);
                    item(ui, Command::ChangeDates, ev);
                    item(ui, Command::ExportXmp, ev);
                    item(ui, Command::ExportMetadataCsv, ev);
                });
                ui.separator();
                item(ui, Command::ShowInExplorer, ev);
                item(ui, Command::Share, ev);
                item(ui, Command::CopyPath, ev);
                item(ui, Command::Properties, ev);
            } else {
                item(ui, Command::PasteFiles, ev);
                item(ui, Command::NewFolder, ev);
                item(ui, Command::Refresh, ev);
                item(ui, Command::SelectAll, ev);
                item(ui, Command::SelectFlagged, ev);
                item(ui, Command::AddFavorite, ev);
            }
        };
        let mut popup = egui::Popup::context_menu(bg).id(popup_id);
        if open_now {
            // A right-click on a file (the empty space behind opens it by itself):
            // open at the pointer. `Popup::open_id` stores no position, and a
            // context menu without one is never shown.
            popup = popup.open_memory(egui::SetOpenCommand::Bool(true));
        }
        popup.show(|ui| {
            ui.set_min_width(240.0);
            build(ui, ev);
        });
    }

    fn keyboard(&mut self, ui: &mut Ui, _core: &mut Core, ev: &mut Vec<BrowserEvent>) {
        // The folder tree (F6) or a text field has the keyboard.
        if self.suppress_keys || widgets::wants_keyboard(ui.ctx()) || self.items.is_empty() || self.tree_focused() {
            return;
        }
        let cols = self.current_cols(ui, _core);
        let n = self.items.len();
        let (mods, keys) = ui.input(|i| (i.modifiers, i.events.clone()));
        let mut moved = None;
        let cur = self.focus.unwrap_or(0).min(n - 1);
        for e in &keys {
            match e {
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    if modifiers.alt {
                        continue;
                    }
                    match key {
                        Key::ArrowRight => moved = Some((cur + 1).min(n - 1)),
                        Key::ArrowLeft => moved = Some(cur.saturating_sub(1)),
                        Key::ArrowDown => moved = Some((cur + cols).min(n - 1)),
                        Key::ArrowUp => moved = Some(cur.saturating_sub(cols)),
                        Key::PageDown => moved = Some((cur + cols * 4).min(n - 1)),
                        Key::PageUp => moved = Some(cur.saturating_sub(cols * 4)),
                        Key::Home if !modifiers.ctrl => moved = Some(0),
                        Key::End if !modifiers.ctrl => moved = Some(n - 1),
                        Key::Enter => {
                            if self.focus.is_some() {
                                ev.push(BrowserEvent::Open(cur));
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if let Some(i) = moved {
            let path = self.entries[self.items[i]].path.clone();
            if mods.shift {
                let a = clamp_anchor(self.anchor, cur, self.items.len());
                self.selected.clear();
                for j in a.min(i)..=a.max(i) {
                    self.selected.insert(self.entries[self.items[j]].path.clone());
                }
            } else if !mods.ctrl {
                self.selected.clear();
                self.selected.insert(path);
                self.anchor = Some(i);
            }
            self.focus = Some(i);
            self.scroll_to_focus = true;
        }
    }

    /// True within 900 ms of the last type-ahead letter: further letters extend
    /// the search instead of firing single-letter commands.
    pub fn typeahead_active(&self) -> bool {
        !self.typeahead.0.is_empty() && self.typeahead.1.elapsed().as_millis() < 900
    }

    /// Begin a type-ahead search with `c` (called by the app when a letter key
    /// is not bound to a command).
    pub fn typeahead_start(&mut self, c: &str) {
        self.typeahead = (String::new(), Instant::now());
        self.typeahead_push(c);
    }

    /// Extend the type-ahead search (the app routes all text here while it is active).
    pub fn typeahead_push(&mut self, c: &str) {
        self.typeahead.0.push_str(&c.to_lowercase());
        self.typeahead.1 = Instant::now();
        let q = self.typeahead.0.clone();
        if let Some(i) = self.items.iter().position(|&e| self.entries[e].name.to_lowercase().starts_with(&q)) {
            self.focus = Some(i);
            self.selected.clear();
            self.selected.insert(self.entries[self.items[i]].path.clone());
            self.anchor = Some(i);
            self.scroll_to_focus = true;
        }
    }

    fn current_cols(&self, ui: &Ui, core: &Core) -> usize {
        if core.settings.browser_view == BrowserView::Details {
            return 1;
        }
        let ts = core.settings.thumb_size.clamp(64.0, 512.0);
        let cell_w = ts + 16.0;
        (((ui.max_rect().width() - 12.0) / cell_w).floor() as usize).max(1)
    }

    pub fn status_text(&self, core: &Core) -> String {
        let (files, folders) = self.counts;
        let mut s = count_text(files, folders, self.total_files, self.filters_on());
        if self.recursive {
            s += if self.truncated { "   ·   with subfolders (first 50,000)" } else { "   ·   with subfolders" };
        }
        if !self.selected.is_empty() {
            let (n, bytes) = selection_totals(&self.entries, &self.selected);
            if n > 0 {
                s += &format!("   ·   {n} selected ({})", catalog::human_size(bytes));
            }
            // How to compare, where people look when they select images.
            let key = if (1..=4).contains(&n) { Command::Compare.shortcut() } else { String::new() };
            if !key.is_empty() {
                match n {
                    1 => s += &format!("   ·   Tip: Ctrl+click 2 to 4 images, then press {key} to compare them side by side"),
                    2..=4 => s += &format!("   ·   Press {key} to compare side by side"),
                    _ => {}
                }
            }
        }
        if core.meta.pending() > 0 {
            s += &format!("   ·   reading metadata... {}", core.meta.pending());
        }
        s
    }
}

/// A flat toolbar button with an icon and a label (and a caret when it opens a
/// menu): no frame until hovered, like [`widgets::icon_button`]. An empty label
/// leaves the icon (and caret) only.
fn tool_button(ui: &mut Ui, icon: &str, label: &str, menu: bool) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let mut atoms = egui::Atoms::new(RichText::new(icon).size(size::ICON_TOOLBAR));
    if !label.is_empty() {
        atoms.push_right(RichText::new(label).font(text::body()));
    }
    if menu {
        atoms.push_right(RichText::new(I::CARET_DOWN).size(size::ICON_CARET).color(p.muted));
    }
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 8.0;
        ui.add(egui::Button::new(atoms).frame_when_inactive(false).min_size(Vec2::new(30.0, 30.0)))
    })
    .inner
}

/// The details view's columns, in display order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DetailCol {
    Icon,
    Name,
    Size,
    Type,
    Dimensions,
    Modified,
    Taken,
    Rating,
}

impl DetailCol {
    const ALL: [DetailCol; 8] = [DetailCol::Icon, DetailCol::Name, DetailCol::Size, DetailCol::Type, DetailCol::Dimensions, DetailCol::Modified, DetailCol::Taken, DetailCol::Rating];

    fn title(self) -> &'static str {
        match self {
            DetailCol::Icon => "",
            DetailCol::Name => "Name",
            DetailCol::Size => "Size",
            DetailCol::Type => "Type",
            DetailCol::Dimensions => "Dimensions",
            DetailCol::Modified => "Modified",
            DetailCol::Taken => "Date taken",
            DetailCol::Rating => "Rating",
        }
    }

    fn sort_key(self) -> Option<SortKey> {
        match self {
            DetailCol::Icon => None,
            DetailCol::Name => Some(SortKey::Name),
            DetailCol::Size => Some(SortKey::Size),
            DetailCol::Type => Some(SortKey::Type),
            DetailCol::Dimensions => Some(SortKey::Dimensions),
            DetailCol::Modified => Some(SortKey::Modified),
            DetailCol::Taken => Some(SortKey::DateTaken),
            DetailCol::Rating => Some(SortKey::Rating),
        }
    }

    fn right_aligned(self) -> bool {
        self == DetailCol::Size
    }

    fn column(self) -> egui_extras::Column {
        use egui_extras::Column;
        match self {
            DetailCol::Icon => Column::exact(28.0),
            DetailCol::Name => Column::remainder().at_least(160.0).clip(true),
            DetailCol::Size => Column::initial(80.0).at_least(56.0),
            DetailCol::Type => Column::initial(110.0).at_least(60.0).clip(true),
            DetailCol::Dimensions => Column::initial(104.0).at_least(60.0).clip(true),
            DetailCol::Modified => Column::initial(130.0).at_least(80.0).clip(true),
            DetailCol::Taken => Column::initial(130.0).at_least(80.0).clip(true),
            DetailCol::Rating => Column::initial(80.0).at_least(72.0),
        }
    }
}

/// The status bar's count: "12 files, 3 folders", or with a filter on
/// "3 of 120 files (filtered)" so the hidden files are not forgotten.
fn count_text(files: usize, folders: usize, total_files: usize, filtered: bool) -> String {
    let plural = |n: usize, w: &str| format!("{n} {w}{}", if n == 1 { "" } else { "s" });
    let files_part = if filtered { format!("{files} of {} (filtered)", plural(total_files, "file")) } else { plural(files, "file") };
    match (files, folders) {
        (0, f) if f > 0 && !filtered => plural(f, "folder"),
        (_, 0) => files_part,
        (_, f) => format!("{files_part}, {}", plural(f, "folder")),
    }
}

/// Corner radius of the pictures in the grid.
const THUMB_RADIUS: u8 = 4;
/// How long a thumbnail takes to fade in once it is ready.
const FADE_MS: f32 = 180.0;

/// Opacity of a thumbnail `ms` milliseconds after it was ready (eased).
fn fade_alpha(ms: f32) -> f32 {
    let t = (ms / FADE_MS).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// [`fade_alpha`] for a texture uploaded at `ready_at`; asks for the next frame until it is opaque.
fn fade_in(ctx: &egui::Context, ready_at: std::time::Instant) -> f32 {
    let a = fade_alpha(ready_at.elapsed().as_secs_f32() * 1000.0);
    if a < 1.0 {
        ctx.request_repaint();
    }
    a
}

/// Placeholder of a thumbnail on its way: a rounded 4:3 card that slowly
/// pulses between the recessed and hover fills, at `opacity`.
fn paint_skeleton(painter: &egui::Painter, img_area: Rect, ts: f32, opacity: f32, time: f64, p: &Palette) {
    let w = ts * 0.86;
    let r = Rect::from_center_size(img_area.center(), Vec2::new(w, w * 0.75));
    let pulse = 0.5 + 0.5 * (time * std::f64::consts::TAU / 1.6).sin() as f32;
    let base = theme::mix(p.faint_bg, p.hover, 0.55);
    painter.rect_filled(r, CornerRadius::same(THUMB_RADIUS), theme::mix(base, p.hover, pulse * 0.6).gamma_multiply(opacity));
}

/// True when a mouse button went down inside `rect` this frame, on `ui`'s own
/// layer (not on a window or menu above it).
/// "This folder is a Lumen project (3 devices, 24 scenes). [Open Workbench]"
fn project_bar(ui: &mut Ui, devices: usize, scenes: usize, p: &Palette, ev: &mut Vec<BrowserEvent>) {
    let plural = |n: usize, noun: &str| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
    egui::Frame::new().fill(p.selected_bg).corner_radius(CornerRadius::same(radius::CARD)).inner_margin(egui::Margin::symmetric(10, 5)).outer_margin(egui::Margin { left: 6, right: 6, top: 4, bottom: 4 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(I::FLASK).size(size::ICON).color(p.accent));
            ui.label(RichText::new(format!("This folder is a Lumen project ({}, {}).", plural(devices, "device"), plural(scenes, "scene"))).color(p.text));
            if ui.button("Open Workbench").on_hover_text(super::tips::command_tip(Command::Workbench)).clicked() {
                ev.push(BrowserEvent::Command(Command::Workbench));
            }
        });
    });
}

/// What a screen reader says for a grid cell: "IMG_0012.jpg, 3 stars,
/// flagged, Red label", or "Holiday, folder".
fn cell_label(entry: &Entry, tag: Option<crate::tags::Tag>) -> String {
    let mut s = entry.name.clone();
    if entry.is_folder() {
        s += ", folder";
    }
    if let Some(t) = tag {
        match t.rating {
            0 => {}
            1 => s += ", 1 star",
            n => s += &format!(", {n} stars"),
        }
        if t.flagged {
            s += ", flagged";
        }
        if let Some(l) = crate::tags::LABEL_NAMES.get(t.label as usize).filter(|_| t.label > 0) {
            s += &format!(", {l} label");
        }
    }
    s
}

fn pressed_in(ui: &Ui, rect: Rect) -> bool {
    ui.input(|i| i.pointer.any_pressed() && i.pointer.press_origin().is_some_and(|p| rect.contains(p))) && super::pointer_on_layer(ui)
}

fn seg_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| p.to_string_lossy().trim_end_matches('\\').to_string())
}

/// Never show a thumbnail larger than twice its source image (a 1x1 or 64x64
/// picture is not blown up to fill the cell). `fit` scales the texture `tex`.
fn cap_upscale(fit: f32, tex: Vec2, source: Option<(u32, u32)>) -> f32 {
    match source {
        Some((w, h)) if w > 0 && h > 0 && tex.x > 0.0 && tex.y > 0.0 => fit.min((2.0 * w as f32 / tex.x).min(2.0 * h as f32 / tex.y)),
        _ => fit,
    }
}

/// The Shift-selection anchor as a valid index into a list of `len` items:
/// a missing or out-of-range anchor (stale after a filter or reload) falls
/// back to `fallback`, itself clamped.
fn clamp_anchor(anchor: Option<usize>, fallback: usize, len: usize) -> usize {
    let last = len.saturating_sub(1);
    match anchor {
        Some(a) if a < len => a,
        _ => fallback.min(last),
    }
}

/// Number and total size of the entries whose path is in `selected` (the
/// status bar shows it every frame).
fn selection_totals(entries: &[Entry], selected: &HashSet<PathBuf>) -> (usize, u64) {
    // A few selected files (the usual case): compare raw path strings, which
    // rejects almost every entry on its length, instead of hashing every
    // listed path each frame. Selected paths are copies of listed paths, so
    // finding all of them this way gives the exact answer; otherwise (a file
    // that is gone, a path spelled differently) fall through to the set lookup.
    if selected.len() <= 32 {
        let sel: Vec<&std::ffi::OsStr> = selected.iter().map(|p| p.as_os_str()).collect();
        let (mut n, mut bytes) = (0usize, 0u64);
        for e in entries {
            let p = e.path.as_os_str();
            if sel.iter().any(|s| *s == p) {
                n += 1;
                bytes += e.size;
            }
        }
        if n == selected.len() {
            return (n, bytes);
        }
    }
    entries.iter().filter(|e| selected.contains(&e.path)).fold((0usize, 0u64), |(n, b), e| (n + 1, b + e.size))
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn entries(n: usize) -> Vec<Entry> {
        (0..n)
            .map(|i| {
                let path = PathBuf::from(format!(r"C:\Users\someone\Pictures\Holiday 2024\IMG_{i:05}.jpg"));
                Entry { name: format!("IMG_{i:05}.jpg"), ext: "jpg".into(), path, kind: EntryKind::Image, size: 1000 + i as u64, modified: None, created: None, hidden: false }
            })
            .collect()
    }

    fn reference(entries: &[Entry], selected: &HashSet<PathBuf>) -> (usize, u64) {
        entries.iter().filter(|e| selected.contains(&e.path)).fold((0usize, 0u64), |(n, b), e| (n + 1, b + e.size))
    }

    #[test]
    fn cell_labels_for_screen_readers() {
        let e = entries(1);
        assert_eq!(cell_label(&e[0], None), "IMG_00000.jpg");
        assert_eq!(cell_label(&e[0], Some(crate::tags::Tag::default())), "IMG_00000.jpg");
        assert_eq!(cell_label(&e[0], Some(crate::tags::Tag { rating: 3, flagged: true, label: 1 })), "IMG_00000.jpg, 3 stars, flagged, Red label");
        assert_eq!(cell_label(&e[0], Some(crate::tags::Tag { rating: 1, flagged: false, label: 0 })), "IMG_00000.jpg, 1 star");
        let folder = Entry { name: "Holiday".into(), ext: String::new(), path: PathBuf::from(r"C:\Holiday"), kind: EntryKind::Folder, size: 0, modified: None, created: None, hidden: false };
        assert_eq!(cell_label(&folder, None), "Holiday, folder");
    }

    #[test]
    fn totals_match_the_set_lookup() {
        let e = entries(300);
        let mut s: HashSet<PathBuf> = HashSet::new();
        assert_eq!(selection_totals(&e, &s), (0, 0));
        for step in [1usize, 7, 31, 97] {
            s = e.iter().step_by(step).map(|e| e.path.clone()).collect();
            assert_eq!(selection_totals(&e, &s), reference(&e, &s), "step {step}");
        }
        // A selected path that is no longer listed (and one spelled differently).
        s = [e[3].path.clone(), PathBuf::from(r"C:\gone.jpg"), PathBuf::from(r"C:/Users/someone/Pictures/Holiday 2024/IMG_00005.jpg")].into_iter().collect();
        assert_eq!(selection_totals(&e, &s), reference(&e, &s));
    }

    /// `cargo test --release -p lumen --no-default-features -- --ignored --nocapture bench_perf_`
    #[test]
    #[ignore]
    fn bench_perf_selection_totals() {
        let e = entries(10_000);
        for k in [1usize, 4, 100, 10_000] {
            let s: HashSet<PathBuf> = e.iter().step_by(e.len() / k).take(k).map(|e| e.path.clone()).collect();
            let n = 200;
            let start = Instant::now();
            for _ in 0..n {
                std::hint::black_box(selection_totals(&e, &s));
            }
            eprintln!("selection_totals 10k entries, {k} selected: {:.3} ms per frame", start.elapsed().as_secs_f64() * 1000.0 / n as f64);
        }
    }
}

#[cfg(test)]
mod caption_tests {
    use super::FittedCaptions;
    use std::cell::Cell;

    #[test]
    fn captions_are_measured_once_per_width() {
        let mut c = FittedCaptions::default();
        let calls = Cell::new(0);
        let fit = |s: &str| {
            calls.set(calls.get() + 1);
            format!("{s}!")
        };
        for _ in 0..3 {
            assert_eq!(c.get(120.0, 1.0, false, "a.jpg", || fit("a")), "a!");
        }
        assert_eq!(calls.get(), 1);
        // Float noise in a cell's width does not count as another width.
        assert_eq!(c.get(120.0 + 1e-4, 1.0, false, "a.jpg", || fit("x")), "a!");
        // Another width, scale or line is measured anew.
        c.get(140.0, 1.0, false, "a.jpg", || fit("b"));
        c.get(120.0, 1.5, false, "a.jpg", || fit("c"));
        assert_eq!(c.get(120.0, 1.0, true, "a.jpg", || fit("d")), "d!");
        assert_eq!(calls.get(), 4);
        // Resizing through many widths does not grow without end.
        for w in 0..100 {
            c.get(200.0 + w as f32, 1.0, false, "a.jpg", || fit("e"));
        }
        assert!(c.maps.len() <= 16);
        c.clear();
        c.get(120.0, 1.0, false, "a.jpg", || fit("f"));
        assert_eq!(calls.get(), 105);
    }
}

#[cfg(test)]
mod anchor_tests {
    use super::clamp_anchor;

    #[test]
    fn thumbnails_fade_in_over_180_ms() {
        use super::fade_alpha;
        assert_eq!(fade_alpha(0.0), 0.0);
        assert!(fade_alpha(90.0) > 0.4 && fade_alpha(90.0) < 0.6);
        assert_eq!(fade_alpha(180.0), 1.0);
        assert_eq!(fade_alpha(5000.0), 1.0);
        assert!(fade_alpha(40.0) < fade_alpha(120.0));
    }

    #[test]
    fn tiny_thumbnails_are_not_blown_up() {
        use super::{cap_upscale, Vec2};
        // 1x1 source in a 1x1 texture, cell would scale it 200x: capped at 2x.
        assert_eq!(cap_upscale(200.0, Vec2::splat(1.0), Some((1, 1))), 2.0);
        // 64x64 source upscaled into a 256 texture: at most 128 px on screen.
        assert_eq!(cap_upscale(1.0, Vec2::splat(256.0), Some((64, 64))), 0.5);
        // Big sources are unaffected.
        assert_eq!(cap_upscale(0.5, Vec2::splat(256.0), Some((4000, 3000))), 0.5);
        assert_eq!(cap_upscale(3.0, Vec2::splat(10.0), None), 3.0);
    }

    #[test]
    fn status_counts_say_how_many_are_hidden() {
        use super::count_text;
        assert_eq!(count_text(12, 0, 12, false), "12 files");
        assert_eq!(count_text(1, 0, 1, false), "1 file");
        assert_eq!(count_text(0, 3, 0, false), "3 folders");
        assert_eq!(count_text(12, 3, 12, false), "12 files, 3 folders");
        assert_eq!(count_text(3, 0, 120, true), "3 of 120 files (filtered)");
        assert_eq!(count_text(0, 0, 1, true), "0 of 1 file (filtered)");
        // "Videos only" keeps the folders: the hidden files are still counted.
        assert_eq!(count_text(0, 2, 7, true), "0 of 7 files (filtered), 2 folders");
    }

    #[test]
    fn anchor_is_clamped_into_range() {
        assert_eq!(clamp_anchor(Some(3), 0, 10), 3);
        assert_eq!(clamp_anchor(Some(10), 2, 10), 2);
        assert_eq!(clamp_anchor(Some(500), 7, 5), 4);
        assert_eq!(clamp_anchor(None, 1, 5), 1);
        assert_eq!(clamp_anchor(None, 9, 0), 0);
    }
}

/// A small "3 files" badge beside the pointer while thumbnails are dragged.
fn paint_drag_badge(ui: &Ui, n: usize, p: &Palette) {
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { return };
    if n == 0 {
        return;
    }
    let text = if n == 1 { "1 file".to_string() } else { format!("{n} files") };
    pointer_badge(ui.ctx(), pos, &text, p);
}

/// A small accent badge beside the pointer at `pos`: what a drag carries, or
/// what dropping it does ("Move to Holiday").
pub fn pointer_badge(ctx: &egui::Context, pos: Pos2, text: &str, p: &Palette) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("browser-drag-badge")));
    let g = painter.layout_no_wrap(text.to_string(), FontId::proportional(12.0), Color32::WHITE);
    let r = Rect::from_min_size(pos + Vec2::new(14.0, 14.0), g.size() + Vec2::new(16.0, 8.0));
    painter.rect_filled(r, CornerRadius::same(8), p.accent);
    painter.galley(r.min + Vec2::new(8.0, 4.0), g, Color32::WHITE);
}

/// The first few images inside folders shown in the grid, listed on one
/// background thread so slow (network) folders never block painting.
struct FolderPeek {
    tx: Option<crossbeam_channel::Sender<PathBuf>>,
    /// Listed folders (`None` while asked but not listed yet), one map so the
    /// two can never disagree.
    found: std::sync::Arc<parking_lot::Mutex<std::collections::HashMap<PathBuf, Option<std::sync::Arc<Vec<Entry>>>>>>,
}

impl FolderPeek {
    /// Images shown per folder.
    const COUNT: usize = 3;

    fn new() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded::<PathBuf>();
        let found: std::sync::Arc<parking_lot::Mutex<std::collections::HashMap<PathBuf, Option<std::sync::Arc<Vec<Entry>>>>>> = Default::default();
        let out = found.clone();
        let spawned = std::thread::Builder::new().name("lumen-folder-peek".into()).spawn(move || {
            crate::bg::background_priority();
            for dir in rx {
                // Forgotten meanwhile (Refresh, or the cache was trimmed): skip.
                if !out.lock().contains_key(&dir) {
                    continue;
                }
                let imgs = std::panic::catch_unwind(|| Self::first_images(&dir)).unwrap_or_default();
                if let Some(slot) = out.lock().get_mut(&dir) {
                    *slot = Some(std::sync::Arc::new(imgs));
                }
            }
        });
        FolderPeek { tx: spawned.ok().map(|_| tx), found }
    }

    /// The first images of `dir` by name, looking at no more than a few thousand
    /// entries (a huge or slow folder still shows something quickly).
    fn first_images(dir: &Path) -> Vec<Entry> {
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut names: Vec<PathBuf> = rd.take(3000).filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| crate::formats::is_image_path(p)).collect();
        names.sort_by(|a, b| catalog::natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
        names.iter().filter_map(|p| Entry::from_path(p)).filter(|e| !e.hidden).take(Self::COUNT).collect()
    }

    /// The images of `dir` once listed; the first call asks for them.
    fn get(&self, dir: &Path) -> Option<std::sync::Arc<Vec<Entry>>> {
        let mut map = self.found.lock();
        if let Some(v) = map.get(dir) {
            return v.clone();
        }
        let Some(tx) = &self.tx else { return Some(Default::default()) };
        if map.len() > 4000 {
            map.clear();
        }
        map.insert(dir.to_path_buf(), None);
        let _ = tx.send(dir.to_path_buf());
        None
    }

    /// Forget the folders inside `parent` so they are listed again (Refresh).
    fn forget_under(&self, parent: &Path) {
        self.found.lock().retain(|d, _| d.parent() != Some(parent));
    }
}
