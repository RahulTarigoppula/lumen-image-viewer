//! Remappable keyboard shortcuts.
//!
//! A [`Keymap`] holds the bindings of each mode (Global, Browser, Viewer,
//! Compare, the blind test inside Compare and the slideshow). The defaults of every preset are
//! defined once in [`Keymap::preset`]; user changes are stored in
//! `Settings::key_overrides` as "this command in this mode uses exactly these
//! keys". The active keymap is kept in a process-wide slot so that
//! [`Command::shortcut`] text (menus, F1 help, palette) always matches what the
//! keys actually do.
//!
//! Matching is exact: Ctrl+Shift+S never triggers Ctrl+S, Shift+Space never
//! triggers Space. The only exception is Shift on keys that need Shift to be
//! typed at all on common layouts (`+`, `?`, `:` ...). Compare keeps the
//! leniency it always had ([`Keymap::lookup_lenient`]): a key also fires with
//! extra Shift or Alt held when nothing is bound to that exact combination.

use crate::settings::{KeyOverride, Settings};
use crate::ui::commands::Command;
use egui::{Key, KeyboardShortcut, Modifiers};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum KeyMode {
    #[default]
    /// Works everywhere (and while typing, when the shortcut has Ctrl/Alt or is an F-key).
    Global,
    Browser,
    Viewer,
    /// Comparing 2-4 images (and project scenes).
    Compare,
    /// The blind test of a project: these keys win over Compare's while it runs.
    Blind,
    Slideshow,
}

impl KeyMode {
    pub const ALL: [KeyMode; 6] = [KeyMode::Global, KeyMode::Browser, KeyMode::Viewer, KeyMode::Compare, KeyMode::Blind, KeyMode::Slideshow];
    pub fn label(self) -> &'static str {
        match self {
            KeyMode::Global => "Global",
            KeyMode::Browser => "Browser",
            KeyMode::Viewer => "Viewer",
            KeyMode::Compare => "Compare",
            KeyMode::Blind => "Blind test",
            KeyMode::Slideshow => "Slideshow",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            KeyMode::Global => "global",
            KeyMode::Browser => "browser",
            KeyMode::Viewer => "viewer",
            KeyMode::Compare => "compare",
            KeyMode::Blind => "blind",
            KeyMode::Slideshow => "slideshow",
        }
    }
    pub fn from_id(s: &str) -> Option<KeyMode> {
        KeyMode::ALL.into_iter().find(|m| m.id().eq_ignore_ascii_case(s.trim()))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Preset {
    #[default]
    Lumen,
    FastStone,
}

impl Preset {
    pub const ALL: [Preset; 2] = [Preset::Lumen, Preset::FastStone];
    pub fn label(self) -> &'static str {
        match self {
            Preset::Lumen => "Lumen (default)",
            Preset::FastStone => "FastStone compatible",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Preset::Lumen => "lumen",
            Preset::FastStone => "faststone",
        }
    }
    pub fn from_id(s: &str) -> Preset {
        Preset::ALL.into_iter().find(|p| p.id().eq_ignore_ascii_case(s.trim())).unwrap_or_default()
    }
}

pub type Binding = (KeyboardShortcut, Command);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keymap {
    pub global: Vec<Binding>,
    pub browser: Vec<Binding>,
    pub viewer: Vec<Binding>,
    pub compare: Vec<Binding>,
    pub blind: Vec<Binding>,
    pub slideshow: Vec<Binding>,
}

// ---------------------------------------------------------------- defaults

/// Bindings shared by every preset.
fn common(mode: KeyMode) -> Vec<(&'static str, Command)> {
    use Command::*;
    let mut v: Vec<(&'static str, Command)> = match mode {
        KeyMode::Global => vec![
            ("Ctrl+K", CommandPalette),
            ("F11", ToggleFullscreen),
            ("Ctrl+,", Settings),
            ("F12", Settings),
            ("F1", ShortcutsHelp),
            ("Ctrl+Shift+O", OpenFolder),
            ("Ctrl+Shift+W", Workbench),
            ("Ctrl+Shift+X", ShowExif),
            ("Ctrl+Shift+I", ShowMetadata),
            ("Ctrl+O", OpenFile),
            ("Ctrl+Shift+T", ToggleTheme),
            ("Ctrl+Shift+V", OpenVideoMode),
            ("Alt+F4", Exit),
            // Browser panes (address bar, folder tree, files). Global, so F6
            // also leaves the address bar or the filter box while typing.
            ("F6", NextPane),
            ("Shift+F6", PrevPane),
            // Analysis panel (viewer, compare and video). Plain Q is the
            // FastStone flag key, so the panel uses the Q family with modifiers.
            ("Ctrl+Q", ToggleAnalysis),
            ("Shift+Q", RunMetrics),
            #[cfg(feature = "ai")]
            ("Ctrl+Shift+Q", RunAi),
        ],
        KeyMode::Browser => vec![
            ("Enter", OpenViewer),
            ("F5", Refresh),
            ("Backspace", GoUp),
            ("Alt+Up", GoUp),
            ("Alt+Left", GoBack),
            ("Alt+Right", GoForward),
            ("Ctrl+Shift+F", SelectFlagged),
            ("Ctrl+L", FocusAddress),
            ("Alt+D", FocusAddress),
            ("F4", FocusAddress),
            ("Ctrl+Alt+Left", MoveEarlier),
            ("Ctrl+Alt+Right", MoveLater),
            ("Ctrl+A", SelectAll),
            ("Ctrl+D", SelectNone),
            ("Ctrl+I", InvertSelection),
            ("F7", CopyTo),
            ("F8", MoveTo),
            ("Del", Delete),
            ("F2", Rename),
            ("Ctrl+F2", BatchRename),
            ("Ctrl+Shift+N", NewFolder),
            ("Ctrl+Shift+C", CopyPath),
            ("Ctrl+X", CutFiles),
            ("Ctrl+C", CopyFiles),
            ("Ctrl+V", PasteFiles),
            ("Ctrl+Z", Undo),
            ("Ctrl++", ThumbBigger),
            ("Ctrl+=", ThumbBigger),
            ("Ctrl+-", ThumbSmaller),
            ("Ctrl+F", FocusFilter),
            ("F3", BatchConvert),
            ("Ctrl+Shift+D", ToggleDetails),
            ("Ctrl+Shift+P", TogglePreviewPane),
            ("S", Slideshow),
            ("P", Compare),
            ("Q", ToggleFlag),
            ("\\", ToggleFlag),
            ("L", RotateLeft),
            ("R", RotateRight),
            ("E", OpenWithEditor),
            ("Alt+Enter", Properties),
            ("Alt+I", Properties),
            ("Ctrl+P", Print),
            ("W", ShowInExplorer),
            ("Ctrl+Alt+M", OpenGpsMap),
            ("D", EditComment),
            ("Ctrl+Shift+M", CreateMultiPage),
            ("Ctrl+Shift+J", ImageStrip),
            ("Ctrl+Alt+Z", CreateZip),
        ],
        KeyMode::Viewer => vec![
            ("Esc", CloseViewer),
            ("Right", NextImage),
            ("PgDn", NextImage),
            ("Space", NextImage),
            ("Left", PrevImage),
            ("PgUp", PrevImage),
            ("Backspace", PrevImage),
            ("Shift+Space", PrevImage),
            ("Home", FirstImage),
            ("End", LastImage),
            ("+", ZoomIn),
            ("=", ZoomIn),
            ("Ctrl++", ZoomIn),
            ("Ctrl+=", ZoomIn),
            ("-", ZoomOut),
            ("Ctrl+-", ZoomOut),
            ("Ctrl+0", ZoomActual),
            ("/", ZoomFit),
            ("Shift+W", FitWidth),
            ("Shift+H", FitHeight),
            ("Ctrl+Shift+L", ToggleLockZoom),
            ("L", RotateLeft),
            ("R", RotateRight),
            ("N", ToggleSharpPixels),
            ("Ctrl+T", CopyImageText),
            ("X", Crop),
            ("Ctrl+R", Resize),
            ("Ctrl+Shift+R", CanvasSize),
            ("Ctrl+E", AdjustColors),
            ("Ctrl+L", Levels),
            ("Ctrl+M", Curves),
            ("Ctrl+J", Sharpen),
            ("Ctrl+B", Blur),
            ("Ctrl+Shift+E", Effects),
            ("Ctrl+Shift+A", AutoEnhance),
            ("T", DrawBoard),
            ("Shift+T", AddText),
            ("J", CloneStamp),
            ("Shift+J", HealingBrush),
            ("Y", RedEye),
            ("Shift+M", Selection),
            ("B", BlurRegion),
            ("Ctrl+Z", Undo),
            ("Ctrl+Y", Redo),
            ("Ctrl+Shift+Z", Redo),
            ("Ctrl+S", Save),
            ("Ctrl+Shift+S", SaveAs),
            ("Ctrl+C", CopyImage),
            ("Ctrl+V", PasteImage),
            ("Ctrl+P", Print),
            ("I", ToggleInfo),
            ("M", ToggleMagnifier),
            ("F", ToggleFilmstrip),
            ("K", PlayPause),
            (".", NextFrame),
            ("Ctrl+PgDn", NextFrame),
            (",", PrevFrame),
            ("Ctrl+PgUp", PrevFrame),
            // A video in the viewer (Left / Right stay next / previous file).
            ("Shift+Left", SeekBack),
            ("Shift+Right", SeekForward),
            ("E", OpenWithEditor),
            ("Del", Delete),
            ("F2", Rename),
            ("F7", CopyTo),
            ("F8", MoveTo),
            ("S", Slideshow),
            ("P", Compare),
            ("Q", ToggleFlag),
            ("\\", ToggleFlag),
            ("Alt+Enter", Properties),
            ("Alt+I", Properties),
            ("Enter", ToggleFullscreen),
            ("W", ShowInExplorer),
            ("Ctrl+Alt+M", OpenGpsMap),
            ("D", EditComment),
            ("Ctrl+Shift+M", CreateMultiPage),
            ("Ctrl+Shift+J", ImageStrip),
            ("Ctrl+Alt+Z", CreateZip),
        ],
        // The keys Compare has always used (Esc to go back stays fixed).
        KeyMode::Compare => vec![
            ("PgDn", NextScene),
            ("PgUp", PrevScene),
            ("S", ToggleScorecard),
            ("0", Rate(0)),
            ("1", Rate(1)),
            ("2", Rate(2)),
            ("3", Rate(3)),
            ("4", Rate(4)),
            ("5", Rate(5)),
            ("Q", ToggleFlag),
            ("`", ToggleFlag),
            ("K", KeepOnly),
            ("Del", Delete),
            ("Tab", JumpDivider),
            ("Space", JumpDivider),
            ("+", ZoomIn),
            ("=", ZoomIn),
            ("-", ZoomOut),
            ("/", ZoomFit),
            ("Z", ZoomActual),
            ("Left", PanLeft),
            ("Right", PanRight),
            ("Up", PanUp),
            ("Down", PanDown),
            ("B", ViewSideBySide),
            ("W", ViewSplit),
            ("D", ViewDifference),
            ("H", ToggleCameraInfo),
            ("G", ToggleHistogram),
            ("L", ToggleLink),
            ("X", SwapAB),
            ("A", AlignToA),
            ("V", TogglePixelValues),
            ("P", LineProfile),
            ("O", CycleInspect),
            ("N", ToggleSharpPixels),
            ("M", ToggleMarkup),
            ("C", ToggleReview),
            ("?", CompareHelp),
            ("Ctrl+Z", Undo),
            ("Ctrl+Y", Redo),
            ("Ctrl+Shift+Z", Redo),
            ("Ctrl+Shift+E", ExportReport),
        ],
        KeyMode::Blind => vec![("Left", VoteLeft), ("Right", VoteRight), ("Down", VoteSame), ("Space", VoteSame)],
        // Esc (leave the slideshow) stays fixed.
        KeyMode::Slideshow => vec![
            ("Space", SlideshowPause),
            ("P", SlideshowPause),
            ("Right", NextImage),
            ("PgDn", NextImage),
            ("N", NextImage),
            ("Left", PrevImage),
            ("PgUp", PrevImage),
            ("Backspace", PrevImage),
            ("Home", FirstImage),
            ("End", LastImage),
            ("+", SlideshowSlower),
            ("=", SlideshowSlower),
            ("-", SlideshowFaster),
            ("C", SlideshowCaption),
            ("K", SlideshowKenBurns),
            ("S", SlideshowShuffle),
            ("L", SlideshowLoop),
            ("M", SlideshowSound),
            ("H", SlideshowHelp),
            ("?", SlideshowHelp),
        ],
    };
    if matches!(mode, KeyMode::Browser | KeyMode::Viewer) {
        const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
        const ALT_DIGITS: [&str; 10] = ["Alt+0", "Alt+1", "Alt+2", "Alt+3", "Alt+4", "Alt+5", "Alt+6", "Alt+7", "Alt+8", "Alt+9"];
        for n in 0..=5u8 {
            v.push((DIGITS[n as usize], Rate(n)));
        }
        for n in 1..=4u8 {
            v.push((DIGITS[n as usize + 5], Label(n)));
        }
        v.push((ALT_DIGITS[1], OpenWithEditor));
        for n in 2..=9u8 {
            v.push((ALT_DIGITS[n as usize], OpenWithEditorN(n)));
        }
    }
    v
}

/// Extra bindings of the Lumen preset (keys FastStone uses differently or not at all).
/// V, O and G mean in the viewer what they mean in Compare; the flips and the
/// wallpaper have no key (menus and the palette).
fn lumen_extras(mode: KeyMode) -> Vec<(&'static str, Command)> {
    use Command::*;
    match mode {
        KeyMode::Global | KeyMode::Compare | KeyMode::Blind | KeyMode::Slideshow => vec![],
        KeyMode::Browser => vec![("Space", ToggleFlag), ("`", ToggleFlag)],
        KeyMode::Viewer => vec![
            ("Z", ZoomActual),
            ("C", Crop),
            ("`", ToggleFlag),
            ("V", TogglePixelValues),
            ("Shift+V", TogglePixelValues),
            ("O", CycleInspect),
            ("Shift+O", CycleInspect),
            ("G", ToggleHistogram),
            ("Ctrl+H", ToggleHistogram),
        ],
    }
}

/// Extra bindings of the FastStone-compatible preset.
fn faststone_extras(mode: KeyMode) -> Vec<(&'static str, Command)> {
    use Command::*;
    match mode {
        KeyMode::Global | KeyMode::Compare | KeyMode::Blind | KeyMode::Slideshow => vec![],
        KeyMode::Browser => vec![("Ctrl+W", SetWallpaper)],
        KeyMode::Viewer => vec![
            ("A", ZoomActual),
            ("H", FlipHorizontal),
            ("V", FlipVertical),
            ("Shift+V", TogglePixelValues),
            ("Shift+O", CycleInspect),
            ("Ctrl+H", ToggleHistogram),
            ("Ctrl+W", SetWallpaper),
        ],
    }
}

/// Commands that only do something in Compare (they are listed and bound in
/// the Compare tab only).
pub const COMPARE_ONLY: [Command; 21] = [
    Command::PanLeft,
    Command::PanRight,
    Command::PanUp,
    Command::PanDown,
    Command::ViewSideBySide,
    Command::ViewSplit,
    Command::ViewDifference,
    Command::JumpDivider,
    Command::ToggleLink,
    Command::SwapAB,
    Command::AlignToA,
    Command::ToggleCameraInfo,
    Command::LineProfile,
    Command::ToggleMarkup,
    Command::ToggleReview,
    Command::ExportReport,
    Command::KeepOnly,
    Command::NextScene,
    Command::PrevScene,
    Command::ToggleScorecard,
    Command::CompareHelp,
];

/// The blind test's votes.
pub const BLIND_ONLY: [Command; 3] = [Command::VoteLeft, Command::VoteRight, Command::VoteSame];

/// Default keys added after people could change their keys (2.3: the
/// viewer's V, O and G of the Lumen preset, as in Compare). Where a user's own
/// binding already has the key in that mode, the user's binding keeps it.
const LATER_DEFAULTS: [(KeyMode, &str, Command); 3] = [
    (KeyMode::Viewer, "V", Command::TogglePixelValues),
    (KeyMode::Viewer, "O", Command::CycleInspect),
    (KeyMode::Viewer, "G", Command::ToggleHistogram),
];

/// Commands that only do something in the slideshow.
pub const SLIDESHOW_ONLY: [Command; 9] = Command::SLIDESHOW;

/// The commands that can have keys in `mode`, in the order the keyboard
/// editor and the shortcuts window list them.
pub fn commands_of(mode: KeyMode) -> Vec<Command> {
    use Command::*;
    match mode {
        KeyMode::Compare => {
            let mut v = vec![ZoomIn, ZoomOut, ZoomFit, ZoomActual, PanLeft, PanRight, PanUp, PanDown, ViewSideBySide, ViewSplit, ViewDifference, JumpDivider, ToggleLink, SwapAB, AlignToA, ToggleHistogram, ToggleCameraInfo, TogglePixelValues, CycleInspect, ToggleSharpPixels, LineProfile, ToggleMarkup, ToggleReview, Undo, Redo, ExportReport];
            v.extend((0..=5).map(Rate));
            v.extend([ToggleFlag, KeepOnly, Delete, PrevScene, NextScene, ToggleScorecard, CompareHelp]);
            v
        }
        KeyMode::Blind => BLIND_ONLY.to_vec(),
        KeyMode::Slideshow => vec![
            SlideshowPause,
            NextImage,
            PrevImage,
            FirstImage,
            LastImage,
            SlideshowSlower,
            SlideshowFaster,
            SlideshowCaption,
            SlideshowKenBurns,
            SlideshowShuffle,
            SlideshowLoop,
            SlideshowSound,
            SlideshowHelp,
        ],
        _ => Command::all().into_iter().filter(|c| !COMPARE_ONLY.contains(c) && !BLIND_ONLY.contains(c) && !SLIDESHOW_ONLY.contains(c)).collect(),
    }
}

impl Keymap {
    pub fn preset(p: Preset) -> Keymap {
        let mut km = Keymap::default();
        for mode in KeyMode::ALL {
            let mut list = common(mode);
            list.extend(match p {
                Preset::Lumen => lumen_extras(mode),
                Preset::FastStone => faststone_extras(mode),
            });
            let out = km.bindings_mut(mode);
            for (s, c) in list {
                let sc = parse_shortcut(s).unwrap_or_else(|| panic!("bad default shortcut {s}"));
                out.push((sc, c));
            }
        }
        km
    }

    /// The preset chosen in settings with the user's overrides applied.
    pub fn from_settings(s: &Settings) -> Keymap {
        let mut km = Keymap::preset(Preset::from_id(&s.keymap_preset));
        let mut overridden: Vec<(KeyMode, Command)> = Vec::new();
        for o in &s.key_overrides {
            let (Some(mode), Some(cmd)) = (KeyMode::from_id(&o.mode), Command::from_id(&o.command)) else { continue };
            let keys: Vec<KeyboardShortcut> = o.keys.iter().filter_map(|k| parse_shortcut(k)).collect();
            km.set_keys(mode, cmd, keys);
            overridden.push((mode, cmd));
        }
        // A key the user already gave another command keeps doing that: a
        // newer default on the same key steps aside.
        for (mode, key, cmd) in LATER_DEFAULTS {
            let Some(k) = parse_shortcut(key) else { continue };
            let taken = km.bindings(mode).iter().any(|(s, c)| *s == k && *c != cmd && overridden.contains(&(mode, *c)));
            if taken && !overridden.contains(&(mode, cmd)) {
                km.bindings_mut(mode).retain(|(s, c)| !(*s == k && *c == cmd));
            }
        }
        km
    }

    pub fn bindings(&self, mode: KeyMode) -> &[Binding] {
        match mode {
            KeyMode::Global => &self.global,
            KeyMode::Browser => &self.browser,
            KeyMode::Viewer => &self.viewer,
            KeyMode::Compare => &self.compare,
            KeyMode::Blind => &self.blind,
            KeyMode::Slideshow => &self.slideshow,
        }
    }

    pub fn bindings_mut(&mut self, mode: KeyMode) -> &mut Vec<Binding> {
        match mode {
            KeyMode::Global => &mut self.global,
            KeyMode::Browser => &mut self.browser,
            KeyMode::Viewer => &mut self.viewer,
            KeyMode::Compare => &mut self.compare,
            KeyMode::Blind => &mut self.blind,
            KeyMode::Slideshow => &mut self.slideshow,
        }
    }

    pub fn keys_for(&self, mode: KeyMode, cmd: Command) -> Vec<KeyboardShortcut> {
        self.bindings(mode).iter().filter(|(_, c)| *c == cmd).map(|(s, _)| *s).collect()
    }

    /// Replace every binding of `cmd` in `mode` with `keys`.
    pub fn set_keys(&mut self, mode: KeyMode, cmd: Command, keys: Vec<KeyboardShortcut>) {
        let list = self.bindings_mut(mode);
        let pos = list.iter().position(|(_, c)| *c == cmd);
        list.retain(|(_, c)| *c != cmd);
        // A separate cursor: skipped duplicates must not advance the insert
        // position past the end of the list.
        let mut at = pos.unwrap_or(list.len()).min(list.len());
        for k in keys {
            let k = normalize(k);
            if !list.iter().any(|(s, c)| *s == k && *c == cmd) {
                list.insert(at.min(list.len()), (k, cmd));
                at += 1;
            }
        }
    }

    /// Commands bound to exactly this shortcut in `mode`.
    pub fn commands_for(&self, mode: KeyMode, sc: KeyboardShortcut) -> Vec<Command> {
        let sc = normalize(sc);
        let mut v: Vec<Command> = self.bindings(mode).iter().filter(|(s, _)| *s == sc).map(|(_, c)| *c).collect();
        v.dedup();
        v
    }

    /// Other commands that would fire for `sc` when pressed in `mode` (same mode, or
    /// Global vs a mode). Used for the conflict warning in the keyboard editor.
    /// Blind test keys win over Compare's while a test runs, by design, so the
    /// two are not checked against each other.
    pub fn conflicts(&self, mode: KeyMode, sc: KeyboardShortcut, cmd: Command) -> Vec<(KeyMode, Command)> {
        let modes: &[KeyMode] = match mode {
            KeyMode::Global => &KeyMode::ALL,
            KeyMode::Browser => &[KeyMode::Browser, KeyMode::Global],
            KeyMode::Viewer => &[KeyMode::Viewer, KeyMode::Global],
            KeyMode::Compare => &[KeyMode::Compare, KeyMode::Global],
            KeyMode::Blind => &[KeyMode::Blind, KeyMode::Global],
            KeyMode::Slideshow => &[KeyMode::Slideshow, KeyMode::Global],
        };
        let mut out = Vec::new();
        for &m in modes {
            for c in self.commands_for(m, sc) {
                if !(m == mode && c == cmd) {
                    out.push((m, c));
                }
            }
        }
        out
    }

    /// Find the command for a key press in `mode` (exact modifier match).
    pub fn lookup(&self, mode: KeyMode, key: Key, mods: Modifiers) -> Option<Command> {
        self.bindings(mode).iter().find(|(s, _)| matches(s, key, mods)).map(|(_, c)| *c)
    }

    /// Like [`Keymap::lookup`], but when nothing is bound to the exact
    /// combination, extra Shift or Alt are ignored (Ctrl still has to match):
    /// how Compare has always read its keys, so Shift+V still shows pixel values.
    pub fn lookup_lenient(&self, mode: KeyMode, key: Key, mods: Modifiers) -> Option<Command> {
        self.lookup(mode, key, mods).or_else(|| self.bindings(mode).iter().find(|(s, _)| matches_lenient(s, key, mods)).map(|(_, c)| *c))
    }

    /// Plain letters bound without modifiers in `mode` (they must not start type-ahead).
    pub fn bound_letters(&self, mode: KeyMode) -> Vec<char> {
        self.bindings(mode)
            .iter()
            .filter(|(s, _)| s.modifiers.is_none())
            .filter_map(|(s, _)| {
                let n = s.logical_key.name();
                let mut ch = n.chars();
                match (ch.next(), ch.next()) {
                    (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
                    _ => None,
                }
            })
            .collect()
    }

    /// Overrides that turn `preset` into this keymap (stored in settings).
    pub fn diff_from(&self, preset: Preset) -> Vec<KeyOverride> {
        let base = Keymap::preset(preset);
        let mut out = Vec::new();
        for mode in KeyMode::ALL {
            for cmd in Command::all() {
                let mine = self.keys_for(mode, cmd);
                if mine != base.keys_for(mode, cmd) {
                    out.push(KeyOverride { mode: mode.id().to_string(), command: cmd.id(), keys: mine.iter().map(|k| format_shortcut(k)).collect() });
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------- active keymap

static ACTIVE: LazyLock<RwLock<Arc<Keymap>>> = LazyLock::new(|| RwLock::new(Arc::new(Keymap::preset(Preset::Lumen))));
static CONTEXT: AtomicU8 = AtomicU8::new(1);
static CAPTURING: AtomicBool = AtomicBool::new(false);

/// Make the keymap described by `settings` the active one.
pub fn install(settings: &Settings) {
    let km = Keymap::from_settings(settings);
    if let Ok(mut g) = ACTIVE.write() {
        *g = Arc::new(km);
    }
}

pub fn active() -> Arc<Keymap> {
    ACTIVE.read().map(|g| g.clone()).unwrap_or_else(|_| Arc::new(Keymap::preset(Preset::Lumen)))
}

/// Which mode's bindings `Command::shortcut()` shows first (set by the app each frame).
pub fn set_context(mode: KeyMode) {
    CONTEXT.store(mode as u8, Ordering::Relaxed);
}

fn context() -> KeyMode {
    match CONTEXT.load(Ordering::Relaxed) {
        0 => KeyMode::Global,
        2 => KeyMode::Viewer,
        3 => KeyMode::Compare,
        4 => KeyMode::Blind,
        5 => KeyMode::Slideshow,
        _ => KeyMode::Browser,
    }
}

/// True while the keyboard editor waits for a key: app shortcuts are suspended.
pub fn set_capturing(on: bool) {
    CAPTURING.store(on, Ordering::Relaxed);
}

pub fn capturing() -> bool {
    CAPTURING.load(Ordering::Relaxed)
}

/// Shortcut text of `cmd` for menus: current mode first, then Global, then the other mode.
/// In Compare only the keys that work there are shown.
pub fn shortcut_text(cmd: Command) -> String {
    let km = active();
    let ctx = context();
    if matches!(ctx, KeyMode::Compare | KeyMode::Blind) {
        return [KeyMode::Compare, KeyMode::Blind, KeyMode::Global].into_iter().map(|m| mode_text(&km, m, cmd)).find(|t| !t.is_empty()).unwrap_or_default();
    }
    if ctx == KeyMode::Slideshow || SLIDESHOW_ONLY.contains(&cmd) {
        return [KeyMode::Slideshow, KeyMode::Global].into_iter().map(|m| mode_text(&km, m, cmd)).find(|t| !t.is_empty()).unwrap_or_default();
    }
    let order: [KeyMode; 3] = match ctx {
        KeyMode::Viewer => [KeyMode::Viewer, KeyMode::Global, KeyMode::Browser],
        _ => [KeyMode::Browser, KeyMode::Global, KeyMode::Viewer],
    };
    for m in order.iter().take(2) {
        let keys = km.keys_for(*m, cmd);
        if !keys.is_empty() {
            return join_keys(&keys, cmd, *m);
        }
    }
    let keys = km.keys_for(order[2], cmd);
    join_keys(&keys, cmd, order[2])
}

/// Shortcut text of `cmd` in exactly `mode` ("" when unbound).
pub fn mode_text(km: &Keymap, mode: KeyMode, cmd: Command) -> String {
    join_keys(&km.keys_for(mode, cmd), cmd, mode)
}

/// A tooltip with the command's keys in `mode` from the active keymap:
/// "Swap A and B  (X)", or just the text when the command has no key.
pub fn tip(text: &str, mode: KeyMode, cmd: Command) -> String {
    let keys = mode_text(&active(), mode, cmd);
    if keys.is_empty() {
        text.to_string()
    } else {
        format!("{text}  ({keys})")
    }
}

fn join_keys(keys: &[KeyboardShortcut], cmd: Command, mode: KeyMode) -> String {
    let mut parts: Vec<String> = keys.iter().take(2).map(format_shortcut).collect();
    if cmd == Command::CycleFit && mode == KeyMode::Viewer {
        parts.push("*".into());
    }
    parts.join(" / ")
}

// ---------------------------------------------------------------- matching

/// Keys that need Shift to be typed on common layouts: Shift is ignored for them.
fn shift_free(key: Key) -> bool {
    matches!(key, Key::Plus | Key::Colon | Key::Questionmark | Key::Pipe | Key::Exclamationmark | Key::OpenCurlyBracket | Key::CloseCurlyBracket)
}

/// Ctrl is stored as `command` only, so equal shortcuts compare equal.
pub fn normalize(sc: KeyboardShortcut) -> KeyboardShortcut {
    let m = sc.modifiers;
    let mut n = Modifiers::NONE;
    n.alt = m.alt;
    n.shift = m.shift && !shift_free(sc.logical_key);
    n.command = m.command || m.ctrl || m.mac_cmd;
    KeyboardShortcut::new(n, sc.logical_key)
}

/// Exact match of a key press against a binding.
pub fn matches(sc: &KeyboardShortcut, key: Key, mods: Modifiers) -> bool {
    if key != sc.logical_key {
        return false;
    }
    let want = sc.modifiers;
    let ctrl = mods.ctrl || mods.command || mods.mac_cmd;
    let want_ctrl = want.ctrl || want.command || want.mac_cmd;
    mods.alt == want.alt && ctrl == want_ctrl && (mods.shift == want.shift || shift_free(key))
}

/// A key press that holds at least the binding's Shift and Alt (extra ones
/// allowed) and exactly its Ctrl, like egui's `consume_key`.
fn matches_lenient(sc: &KeyboardShortcut, key: Key, mods: Modifiers) -> bool {
    if key != sc.logical_key {
        return false;
    }
    let want = sc.modifiers;
    let ctrl = mods.ctrl || mods.command || mods.mac_cmd;
    let want_ctrl = want.ctrl || want.command || want.mac_cmd;
    ctrl == want_ctrl && (!want.alt || mods.alt) && (!want.shift || mods.shift || shift_free(key))
}

/// Shortcuts that may fire while a text field has keyboard focus.
pub fn works_while_typing(sc: &KeyboardShortcut) -> bool {
    let m = sc.modifiers;
    m.command || m.ctrl || m.alt || is_function_key(sc.logical_key)
}

fn is_function_key(k: Key) -> bool {
    let n = k.name();
    n.len() >= 2 && n.starts_with('F') && n[1..].chars().all(|c| c.is_ascii_digit())
}

/// Remove matching key presses from this frame's input and return their commands.
/// `lookup` gets each pressed key with its modifiers.
pub fn consume(input: &mut egui::InputState, mut lookup: impl FnMut(Key, Modifiers) -> Option<Command>) -> Vec<Command> {
    let mut out = Vec::new();
    input.events.retain(|e| {
        if let egui::Event::Key { key, pressed: true, modifiers, .. } = e {
            if let Some(c) = lookup(*key, *modifiers) {
                out.push(c);
                return false;
            }
        }
        true
    });
    out
}

// ---------------------------------------------------------------- text form

/// ASCII key name used in menus and settings.json.
pub fn key_label(k: Key) -> &'static str {
    match k {
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDn",
        Key::Escape => "Esc",
        Key::Delete => "Del",
        Key::Insert => "Ins",
        Key::Plus => "+",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::Backtick => "`",
        Key::Semicolon => ";",
        Key::Quote => "'",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Colon => ":",
        Key::Pipe => "|",
        Key::Questionmark => "?",
        Key::Exclamationmark => "!",
        Key::OpenCurlyBracket => "{",
        Key::CloseCurlyBracket => "}",
        other => other.name(),
    }
}

pub fn format_shortcut(sc: &KeyboardShortcut) -> String {
    let m = sc.modifiers;
    let mut s = String::new();
    if m.command || m.ctrl || m.mac_cmd {
        s += "Ctrl+";
    }
    if m.alt {
        s += "Alt+";
    }
    if m.shift {
        s += "Shift+";
    }
    s += key_label(sc.logical_key);
    s
}

pub fn parse_key(name: &str) -> Option<Key> {
    if name.is_empty() {
        return None;
    }
    Key::ALL
        .iter()
        .copied()
        .find(|k| key_label(*k) == name || k.name().eq_ignore_ascii_case(name))
        .or_else(|| Key::from_name(name))
}

/// Parse "Ctrl+Shift+K", "Alt+2", "Ctrl++", "\\" ...
pub fn parse_shortcut(s: &str) -> Option<KeyboardShortcut> {
    let mut rest = s.trim();
    let mut m = Modifiers::NONE;
    loop {
        let lower = rest.to_ascii_lowercase();
        let strip = ["ctrl+", "control+", "cmd+", "alt+", "shift+"].iter().find(|p| lower.starts_with(**p) && rest.len() > p.len()).copied();
        match strip {
            Some(p) => {
                match p {
                    "alt+" => m.alt = true,
                    "shift+" => m.shift = true,
                    _ => m.command = true,
                }
                rest = &rest[p.len()..];
            }
            None => break,
        }
    }
    parse_key(rest).map(|k| normalize(KeyboardShortcut::new(m, k)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_and_have_no_duplicates() {
        for p in Preset::ALL {
            let km = Keymap::preset(p);
            for mode in KeyMode::ALL {
                let list = km.bindings(mode);
                assert!(!list.is_empty());
                for (i, (a, ca)) in list.iter().enumerate() {
                    for (b, cb) in &list[i + 1..] {
                        assert!(a != b, "{p:?} {mode:?}: {} bound to both {ca:?} and {cb:?}", format_shortcut(a));
                    }
                }
            }
            // Global shortcuts must not be shadowed by a mode binding.
            for (g, gc) in &km.global {
                for mode in [KeyMode::Browser, KeyMode::Viewer, KeyMode::Compare, KeyMode::Blind, KeyMode::Slideshow] {
                    assert!(km.commands_for(mode, *g).is_empty(), "{p:?}: global {} ({gc:?}) also bound in {mode:?}", format_shortcut(g));
                }
            }
        }
    }

    #[test]
    fn faststone_parity() {
        for p in Preset::ALL {
            let km = Keymap::preset(p);
            let has = |mode, s: &str, c: Command| km.commands_for(mode, parse_shortcut(s).unwrap()).contains(&c);
            for mode in [KeyMode::Browser, KeyMode::Viewer] {
                assert!(has(mode, "Q", Command::ToggleFlag));
                assert!(has(mode, "\\", Command::ToggleFlag));
                assert!(has(mode, "W", Command::ShowInExplorer));
                assert!(has(mode, "Alt+I", Command::Properties));
                assert!(has(mode, "Ctrl+Alt+M", Command::OpenGpsMap));
                assert!(has(mode, "D", Command::EditComment));
                for n in 2..=9u8 {
                    assert!(has(mode, &format!("Alt+{n}"), Command::OpenWithEditorN(n)));
                }
            }
            assert!(has(KeyMode::Global, "F12", Command::Settings));
            assert!(has(KeyMode::Viewer, "Shift+W", Command::FitWidth));
            assert!(has(KeyMode::Viewer, "Shift+H", Command::FitHeight));
            assert!(has(KeyMode::Viewer, "Ctrl+PgDn", Command::NextFrame));
            assert!(has(KeyMode::Viewer, "Ctrl+PgUp", Command::PrevFrame));
            assert!(has(KeyMode::Viewer, "K", Command::PlayPause));
            // Videos in the viewer: arrows keep stepping files, Shift+arrows seek.
            assert!(has(KeyMode::Viewer, "Right", Command::NextImage));
            assert!(has(KeyMode::Viewer, "Shift+Left", Command::SeekBack));
            assert!(has(KeyMode::Viewer, "Shift+Right", Command::SeekForward));
        }
    }

    #[test]
    fn browser_print_and_pane_keys() {
        for p in Preset::ALL {
            let km = Keymap::preset(p);
            let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
            assert_eq!(km.lookup(KeyMode::Browser, Key::P, ctrl), Some(Command::Print), "{p:?}");
            assert_eq!(km.lookup(KeyMode::Browser, Key::P, ctrl | Modifiers::SHIFT), Some(Command::TogglePreviewPane), "{p:?}");
            assert_eq!(km.lookup(KeyMode::Browser, Key::L, Modifiers::NONE), Some(Command::RotateLeft), "{p:?}");
            assert_eq!(km.lookup(KeyMode::Browser, Key::R, Modifiers::NONE), Some(Command::RotateRight), "{p:?}");
            assert_eq!(km.lookup(KeyMode::Global, Key::F6, Modifiers::NONE), Some(Command::NextPane), "{p:?}");
            assert_eq!(km.lookup(KeyMode::Global, Key::F6, Modifiers::SHIFT), Some(Command::PrevPane), "{p:?}");
            // F6 must work while typing (it leaves the address bar).
            assert!(works_while_typing(&km.keys_for(KeyMode::Global, Command::NextPane)[0]));
        }
    }

    #[test]
    fn labels_follow_keymap() {
        let km = Keymap::preset(Preset::Lumen);
        assert_eq!(mode_text(&km, KeyMode::Viewer, Command::ZoomActual), "Ctrl+0 / Z");
        assert_eq!(mode_text(&km, KeyMode::Viewer, Command::PlayPause), "K");
        assert_eq!(mode_text(&km, KeyMode::Viewer, Command::ToggleFlag), "Q / \\");
        assert_eq!(mode_text(&km, KeyMode::Global, Command::Settings), "Ctrl+, / F12");
        assert_eq!(mode_text(&km, KeyMode::Viewer, Command::TogglePixelValues), "V / Shift+V");
        assert_eq!(mode_text(&km, KeyMode::Viewer, Command::CycleInspect), "O / Shift+O");
        assert_eq!(mode_text(&km, KeyMode::Viewer, Command::ToggleHistogram), "G / Ctrl+H");
        assert_eq!(mode_text(&km, KeyMode::Viewer, Command::FlipHorizontal), "");
        assert_eq!(mode_text(&km, KeyMode::Slideshow, Command::SlideshowPause), "Space / P");
        assert_eq!(mode_text(&km, KeyMode::Slideshow, Command::SlideshowHelp), "H / ?");
    }

    #[test]
    fn viewer_keys_mean_what_they_mean_in_compare() {
        let km = Keymap::preset(Preset::Lumen);
        let none = Modifiers::NONE;
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        for (key, cmd) in [(Key::V, Command::TogglePixelValues), (Key::O, Command::CycleInspect), (Key::G, Command::ToggleHistogram)] {
            assert_eq!(km.lookup(KeyMode::Viewer, key, none), Some(cmd), "{key:?}");
            assert_eq!(km.lookup(KeyMode::Compare, key, none), Some(cmd), "{key:?}");
        }
        // The old keys still work.
        assert_eq!(km.lookup(KeyMode::Viewer, Key::V, Modifiers::SHIFT), Some(Command::TogglePixelValues));
        assert_eq!(km.lookup(KeyMode::Viewer, Key::O, Modifiers::SHIFT), Some(Command::CycleInspect));
        assert_eq!(km.lookup(KeyMode::Viewer, Key::H, ctrl), Some(Command::ToggleHistogram));
        // Flips (they write to the file) and the wallpaper have no key; menus and the palette keep them.
        assert_eq!(km.lookup(KeyMode::Viewer, Key::H, none), None);
        for mode in KeyMode::ALL {
            assert!(km.keys_for(mode, Command::FlipHorizontal).is_empty() && km.keys_for(mode, Command::FlipVertical).is_empty(), "{mode:?}");
            assert!(km.keys_for(mode, Command::SetWallpaper).is_empty(), "{mode:?}");
            assert!(km.lookup(mode, Key::W, ctrl).is_none(), "{mode:?}");
        }
        assert!(commands_of(KeyMode::Viewer).contains(&Command::FlipHorizontal));
        assert!(commands_of(KeyMode::Viewer).contains(&Command::SetWallpaper));
        // FastStone keeps its keys.
        let fs = Keymap::preset(Preset::FastStone);
        assert_eq!(fs.lookup(KeyMode::Viewer, Key::H, none), Some(Command::FlipHorizontal));
        assert_eq!(fs.lookup(KeyMode::Viewer, Key::V, none), Some(Command::FlipVertical));
        assert_eq!(fs.lookup(KeyMode::Viewer, Key::V, Modifiers::SHIFT), Some(Command::TogglePixelValues));
        assert_eq!(fs.lookup(KeyMode::Viewer, Key::H, ctrl), Some(Command::ToggleHistogram));
        assert_eq!(fs.lookup(KeyMode::Viewer, Key::W, ctrl), Some(Command::SetWallpaper));
        assert_eq!(fs.lookup(KeyMode::Browser, Key::W, ctrl), Some(Command::SetWallpaper));
    }

    #[test]
    fn saved_keys_survive_the_new_viewer_defaults() {
        // A 2.2 settings file: H and V flips kept by hand, G given to the info panel.
        let json = r#"{"key_overrides":[
            {"mode":"viewer","command":"FlipHorizontal","keys":["H"]},
            {"mode":"viewer","command":"FlipVertical","keys":["V"]},
            {"mode":"viewer","command":"ToggleInfo","keys":["I","G"]}]}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        let km = Keymap::from_settings(&s);
        let none = Modifiers::NONE;
        assert_eq!(km.lookup(KeyMode::Viewer, Key::H, none), Some(Command::FlipHorizontal));
        assert_eq!(km.lookup(KeyMode::Viewer, Key::V, none), Some(Command::FlipVertical));
        assert_eq!(km.lookup(KeyMode::Viewer, Key::G, none), Some(Command::ToggleInfo));
        assert_eq!(km.commands_for(KeyMode::Viewer, parse_shortcut("V").unwrap()), vec![Command::FlipVertical]);
        assert_eq!(km.commands_for(KeyMode::Viewer, parse_shortcut("G").unwrap()), vec![Command::ToggleInfo]);
        // The new commands keep their other keys, and the untouched O is new.
        assert_eq!(km.keys_for(KeyMode::Viewer, Command::TogglePixelValues), vec![parse_shortcut("Shift+V").unwrap()]);
        assert_eq!(km.keys_for(KeyMode::Viewer, Command::ToggleHistogram), vec![parse_shortcut("Ctrl+H").unwrap()]);
        assert_eq!(km.lookup(KeyMode::Viewer, Key::O, none), Some(Command::CycleInspect));
        // Without overrides everyone gets the new keys.
        assert_eq!(Keymap::from_settings(&Settings::default()), Keymap::preset(Preset::Lumen));
        // A key changed on purpose to V stays with V's command after a save.
        let mut km2 = Keymap::preset(Preset::Lumen);
        km2.set_keys(KeyMode::Viewer, Command::TogglePixelValues, vec![parse_shortcut("Alt+V").unwrap()]);
        let s2 = Settings { key_overrides: km2.diff_from(Preset::Lumen), ..Settings::default() };
        assert_eq!(Keymap::from_settings(&s2).lookup(KeyMode::Viewer, Key::V, none), None);
    }

    #[test]
    fn slideshow_keys_come_from_the_keymap() {
        for p in Preset::ALL {
            let km = Keymap::preset(p);
            let none = Modifiers::NONE;
            assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::Space, none), Some(Command::SlideshowPause));
            assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::ArrowRight, none), Some(Command::NextImage));
            assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::Backspace, none), Some(Command::PrevImage));
            assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::Plus, Modifiers::SHIFT), Some(Command::SlideshowSlower));
            assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::Questionmark, Modifiers::SHIFT), Some(Command::SlideshowHelp));
            assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::Escape, none), None);
            // Every bound command is listed in the Slideshow tab and F1, and only there.
            for (sc, c) in &km.slideshow {
                assert!(commands_of(KeyMode::Slideshow).contains(c), "{c:?}");
                assert!(km.conflicts(KeyMode::Slideshow, *sc, *c).is_empty(), "{}", format_shortcut(sc));
            }
            for c in SLIDESHOW_ONLY {
                assert!(!km.keys_for(KeyMode::Slideshow, c).is_empty(), "{c:?} has no key");
                assert!(!commands_of(KeyMode::Viewer).contains(&c) && !Command::palette().contains(&c), "{c:?}");
            }
        }
        // Remapped and saved like any other key.
        let mut km = Keymap::preset(Preset::Lumen);
        km.set_keys(KeyMode::Slideshow, Command::SlideshowKenBurns, vec![parse_shortcut("B").unwrap()]);
        let s = Settings { key_overrides: km.diff_from(Preset::Lumen), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        let km = Keymap::from_settings(&back);
        assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::B, Modifiers::NONE), Some(Command::SlideshowKenBurns));
        assert_eq!(km.lookup_lenient(KeyMode::Slideshow, Key::K, Modifiers::NONE), None);
    }

    #[test]
    fn exact_modifier_matching() {
        let km = Keymap::preset(Preset::Lumen);
        let shift = Modifiers::SHIFT;
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        assert_eq!(km.lookup(KeyMode::Viewer, Key::Space, shift), Some(Command::PrevImage));
        assert_eq!(km.lookup(KeyMode::Viewer, Key::Space, Modifiers::NONE), Some(Command::NextImage));
        assert_eq!(km.lookup(KeyMode::Viewer, Key::S, ctrl | shift), Some(Command::SaveAs));
        assert_eq!(km.lookup(KeyMode::Viewer, Key::S, ctrl), Some(Command::Save));
        // Shift+8 ("*") must not set a color label.
        assert_eq!(km.lookup(KeyMode::Viewer, Key::Num8, shift), None);
        assert_eq!(km.lookup(KeyMode::Viewer, Key::Num2, Modifiers::ALT), Some(Command::OpenWithEditorN(2)));
        // "+" typed with Shift on a US layout still zooms.
        assert_eq!(km.lookup(KeyMode::Viewer, Key::Plus, shift), Some(Command::ZoomIn));
        assert_eq!(km.lookup(KeyMode::Browser, Key::Plus, ctrl | shift), Some(Command::ThumbBigger));
    }

    #[test]
    fn shortcut_text_roundtrip() {
        for p in Preset::ALL {
            let km = Keymap::preset(p);
            for mode in KeyMode::ALL {
                for (s, _) in km.bindings(mode) {
                    let text = format_shortcut(s);
                    assert!(text.is_ascii(), "{text}");
                    assert_eq!(parse_shortcut(&text), Some(*s), "{text}");
                }
            }
        }
    }

    #[test]
    fn overrides_roundtrip_through_settings_json() {
        let mut s = Settings::default();
        let mut km = Keymap::from_settings(&s);
        assert_eq!(km, Keymap::preset(Preset::Lumen));
        km.set_keys(KeyMode::Viewer, Command::ZoomActual, vec![parse_shortcut("Shift+A").unwrap()]);
        km.set_keys(KeyMode::Browser, Command::Slideshow, vec![]);
        s.key_overrides = km.diff_from(Preset::Lumen);
        assert_eq!(s.key_overrides.len(), 2);
        let json = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        let km2 = Keymap::from_settings(&back);
        assert_eq!(km2.keys_for(KeyMode::Viewer, Command::ZoomActual), vec![parse_shortcut("Shift+A").unwrap()]);
        assert!(km2.keys_for(KeyMode::Browser, Command::Slideshow).is_empty());
        assert_eq!(km2.diff_from(Preset::Lumen).len(), 2);
    }

    #[test]
    fn set_keys_with_duplicates_does_not_panic() {
        let mut km = Keymap::preset(Preset::Lumen);
        let q = parse_shortcut("Q").unwrap();
        let w = parse_shortcut("Shift+Q").unwrap();
        // Duplicates in the middle and at the end of the list.
        km.set_keys(KeyMode::Viewer, Command::ZoomIn, vec![q, q, q, w, w, q]);
        assert_eq!(km.keys_for(KeyMode::Viewer, Command::ZoomIn), vec![q, w]);
        // A command that is bound last in the list, with duplicates.
        let last = km.viewer.last().unwrap().1;
        km.set_keys(KeyMode::Viewer, last, vec![w, w, w, q]);
        assert_eq!(km.keys_for(KeyMode::Viewer, last), vec![w, q]);
        // An unbound command into an empty list.
        km.viewer.clear();
        km.set_keys(KeyMode::Viewer, Command::ZoomOut, vec![q, q, w]);
        assert_eq!(km.keys_for(KeyMode::Viewer, Command::ZoomOut), vec![q, w]);
    }

    #[test]
    fn from_settings_never_panics_on_odd_overrides() {
        let json = r#"{"keymap_preset":"nonsense","key_overrides":[
            {"mode":"viewer","command":"ZoomIn","keys":["Q","Q","Q","Ctrl+Q","ctrl+q","","+","Ctrl+","Shift+Shift+","é","Ctrl+é"]},
            {"mode":"viewer","command":"ZoomIn","keys":["Q","Q"]},
            {"mode":"global","command":"Settings","keys":["F12","F12","F12"]},
            {"mode":"browser","command":"OpenWithEditorN(99)","keys":["A"]},
            {"mode":"nope","command":"ZoomIn","keys":["A"]},
            {"mode":"viewer","command":"","keys":[]}
        ]}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        let km = Keymap::from_settings(&s);
        assert_eq!(km.keys_for(KeyMode::Viewer, Command::ZoomIn), vec![parse_shortcut("Q").unwrap()]);
        assert_eq!(km.keys_for(KeyMode::Global, Command::Settings), vec![parse_shortcut("F12").unwrap()]);
    }

    #[test]
    fn old_settings_without_keymap_fields_load() {
        let s: Settings = serde_json::from_str(r#"{"theme":"Light"}"#).unwrap();
        assert_eq!(Keymap::from_settings(&s), Keymap::preset(Preset::Lumen));
        // Unknown commands and keys in overrides are ignored, not fatal.
        let s: Settings = serde_json::from_str(r#"{"key_overrides":[{"mode":"viewer","command":"NoSuchCommand","keys":["Q"]},{"mode":"viewer","command":"ZoomIn","keys":["Bogus+"]}]}"#).unwrap();
        let km = Keymap::from_settings(&s);
        assert!(km.keys_for(KeyMode::Viewer, Command::ZoomIn).is_empty());
    }

    /// The keys Compare read directly (`consume_key`) before it used the
    /// keymap, and N for sharp pixels (2.3).
    const OLD_COMPARE_KEYS: [(&str, Command); 43] = [
        ("PgDn", Command::NextScene),
        ("PgUp", Command::PrevScene),
        ("S", Command::ToggleScorecard),
        ("0", Command::Rate(0)),
        ("1", Command::Rate(1)),
        ("2", Command::Rate(2)),
        ("3", Command::Rate(3)),
        ("4", Command::Rate(4)),
        ("5", Command::Rate(5)),
        ("Q", Command::ToggleFlag),
        ("`", Command::ToggleFlag),
        ("K", Command::KeepOnly),
        ("Del", Command::Delete),
        ("Tab", Command::JumpDivider),
        ("Space", Command::JumpDivider),
        ("+", Command::ZoomIn),
        ("=", Command::ZoomIn),
        ("-", Command::ZoomOut),
        ("/", Command::ZoomFit),
        ("Z", Command::ZoomActual),
        ("Left", Command::PanLeft),
        ("Right", Command::PanRight),
        ("Up", Command::PanUp),
        ("Down", Command::PanDown),
        ("B", Command::ViewSideBySide),
        ("W", Command::ViewSplit),
        ("D", Command::ViewDifference),
        ("H", Command::ToggleCameraInfo),
        ("G", Command::ToggleHistogram),
        ("L", Command::ToggleLink),
        ("X", Command::SwapAB),
        ("A", Command::AlignToA),
        ("V", Command::TogglePixelValues),
        ("P", Command::LineProfile),
        ("O", Command::CycleInspect),
        ("N", Command::ToggleSharpPixels),
        ("M", Command::ToggleMarkup),
        ("C", Command::ToggleReview),
        ("?", Command::CompareHelp),
        ("Ctrl+Z", Command::Undo),
        ("Ctrl+Y", Command::Redo),
        ("Ctrl+Shift+Z", Command::Redo),
        ("Ctrl+Shift+E", Command::ExportReport),
    ];

    #[test]
    fn compare_defaults_are_the_old_keys() {
        let shift = Modifiers::SHIFT;
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        for p in Preset::ALL {
            let km = Keymap::preset(p);
            assert_eq!(km.compare.len(), OLD_COMPARE_KEYS.len(), "{p:?}: extra or missing Compare keys");
            for (k, c) in OLD_COMPARE_KEYS {
                assert_eq!(km.commands_for(KeyMode::Compare, parse_shortcut(k).unwrap()), vec![c], "{p:?}: {k}");
            }
            let blind: Vec<(String, Command)> = km.blind.iter().map(|(s, c)| (format_shortcut(s), *c)).collect();
            let want = [("Left", Command::VoteLeft), ("Right", Command::VoteRight), ("Down", Command::VoteSame), ("Space", Command::VoteSame)];
            assert_eq!(blind, want.map(|(k, c)| (k.to_string(), c)).to_vec());
            // Compare read keys like egui's consume_key: extra Shift / Alt still
            // fire the plain key, Ctrl does not.
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::V, shift), Some(Command::TogglePixelValues));
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::B, Modifiers::ALT), Some(Command::ViewSideBySide));
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::ArrowLeft, shift), Some(Command::PanLeft));
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::V, ctrl), None);
            assert_eq!(km.lookup_lenient(KeyMode::Blind, Key::Space, shift), Some(Command::VoteSame));
            // An exact binding wins over the lenient one.
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::Z, ctrl | shift), Some(Command::Redo));
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::Z, ctrl), Some(Command::Undo));
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::Z, Modifiers::NONE), Some(Command::ZoomActual));
            // "?" is typed with Shift on most layouts.
            assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::Questionmark, shift), Some(Command::CompareHelp));
            // Every bound Compare command is one the Compare tab lists.
            for (_, c) in km.compare.iter().chain(&km.blind) {
                assert!(commands_of(KeyMode::Compare).contains(c) || commands_of(KeyMode::Blind).contains(c), "{c:?}");
            }
        }
    }

    #[test]
    fn compare_conflicts_are_detected() {
        let km = Keymap::preset(Preset::Lumen);
        let b = parse_shortcut("B").unwrap();
        // B is Side by side: giving it to Link too is a conflict inside Compare,
        // but not with the viewer's B (another mode).
        assert_eq!(km.conflicts(KeyMode::Compare, b, Command::ToggleLink), vec![(KeyMode::Compare, Command::ViewSideBySide)]);
        assert!(km.conflicts(KeyMode::Compare, b, Command::ViewSideBySide).is_empty());
        // Global keys work in Compare too.
        assert_eq!(km.conflicts(KeyMode::Compare, parse_shortcut("Ctrl+Q").unwrap(), Command::SwapAB), vec![(KeyMode::Global, Command::ToggleAnalysis)]);
        assert!(km.conflicts(KeyMode::Global, parse_shortcut("X").unwrap(), Command::Settings).contains(&(KeyMode::Compare, Command::SwapAB)));
        // Blind test keys replace Compare's while a test runs, on purpose.
        assert!(km.conflicts(KeyMode::Blind, parse_shortcut("Left").unwrap(), Command::VoteLeft).is_empty());
        assert_eq!(km.conflicts(KeyMode::Blind, parse_shortcut("Right").unwrap(), Command::VoteLeft), vec![(KeyMode::Blind, Command::VoteRight)]);
        // The defaults have none.
        for mode in [KeyMode::Compare, KeyMode::Blind] {
            for (sc, c) in km.bindings(mode) {
                assert!(km.conflicts(mode, *sc, *c).is_empty(), "{mode:?} {} ({c:?})", format_shortcut(sc));
            }
        }
    }

    #[test]
    fn remapped_compare_key_fires_and_the_old_one_does_not() {
        let mut s = Settings::default();
        let mut km = Keymap::from_settings(&s);
        km.set_keys(KeyMode::Compare, Command::SwapAB, vec![parse_shortcut("Y").unwrap()]);
        s.key_overrides = km.diff_from(Preset::Lumen);
        assert_eq!(s.key_overrides, vec![KeyOverride { mode: "compare".into(), command: "SwapAB".into(), keys: vec!["Y".into()] }]);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        let km = Keymap::from_settings(&back);
        assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::Y, Modifiers::NONE), Some(Command::SwapAB));
        assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::X, Modifiers::NONE), None);
        // Other modes keep their keys.
        assert_eq!(km.lookup(KeyMode::Viewer, Key::Y, Modifiers::NONE), Some(Command::RedEye));
        // Through a frame's input: Y fires and is taken, X is left alone.
        let mut input = egui::InputState::default();
        for key in [Key::X, Key::Y] {
            input.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        }
        let fired = consume(&mut input, |k, m| km.lookup_lenient(KeyMode::Compare, k, m));
        assert_eq!(fired, vec![Command::SwapAB]);
        assert!(matches!(input.events.as_slice(), [egui::Event::Key { key: Key::X, .. }]));
        // Resetting brings X back.
        let mut km = km;
        km.set_keys(KeyMode::Compare, Command::SwapAB, Keymap::preset(Preset::Lumen).keys_for(KeyMode::Compare, Command::SwapAB));
        assert!(km.diff_from(Preset::Lumen).is_empty());
        assert_eq!(km.lookup_lenient(KeyMode::Compare, Key::X, Modifiers::NONE), Some(Command::SwapAB));
    }

    #[test]
    fn settings_from_before_compare_keys_load_unchanged() {
        // A 2.1 settings file with viewer and browser overrides.
        let json = r#"{"theme":"Dark","keymap_preset":"faststone","key_overrides":[
            {"mode":"viewer","command":"ZoomActual","keys":["Shift+A"]},
            {"mode":"browser","command":"Slideshow","keys":[]}]}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        let km = Keymap::from_settings(&s);
        let base = Keymap::preset(Preset::FastStone);
        assert_eq!(km.compare, base.compare);
        assert_eq!(km.blind, base.blind);
        assert_eq!(km.keys_for(KeyMode::Viewer, Command::ZoomActual), vec![parse_shortcut("Shift+A").unwrap()]);
        assert_eq!(km.diff_from(Preset::FastStone).len(), 2);
        // Saved again, nothing about Compare is added.
        let again = serde_json::to_string(&Settings { key_overrides: km.diff_from(Preset::FastStone), ..s }).unwrap();
        assert!(!again.contains("\"compare\""));
    }

    #[test]
    fn compare_tab_lists_only_compare_commands() {
        let compare = commands_of(KeyMode::Compare);
        for c in COMPARE_ONLY {
            assert!(compare.contains(&c), "{c:?}");
            assert!(!commands_of(KeyMode::Viewer).contains(&c) && !commands_of(KeyMode::Global).contains(&c), "{c:?}");
        }
        for c in BLIND_ONLY {
            assert!(!compare.contains(&c) && commands_of(KeyMode::Blind).contains(&c));
        }
        // Each command is listed once.
        for mode in KeyMode::ALL {
            let v = commands_of(mode);
            for (i, c) in v.iter().enumerate() {
                assert!(!v[i + 1..].contains(c), "{mode:?}: {c:?} twice");
            }
        }
    }
}
