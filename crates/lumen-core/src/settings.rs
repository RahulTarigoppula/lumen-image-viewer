//! Persistent user settings. Stored as JSON in `%APPDATA%\Lumen\settings.json`,
//! or next to the executable when a `portable.txt` file is present there.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeChoice {
    Dark,
    Light,
    System,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WheelAction {
    Navigate,
    Zoom,
}

/// What the viewer's histogram shows (overlay and info panel).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewerHistogram {
    /// Brightness only.
    Luminance,
    /// Red, green and blue channels.
    Rgb,
    /// Brightness behind the three channels.
    #[default]
    Both,
}

impl ViewerHistogram {
    pub fn label(self) -> &'static str {
        match self {
            ViewerHistogram::Luminance => "Luminance",
            ViewerHistogram::Rgb => "RGB",
            ViewerHistogram::Both => "Luminance + RGB",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ViewerHistogram::Luminance => ViewerHistogram::Rgb,
            ViewerHistogram::Rgb => ViewerHistogram::Both,
            ViewerHistogram::Both => ViewerHistogram::Luminance,
        }
    }
}

/// When a viewer extra is on: only in full screen, always, or never
/// (the edge panels and the caption's camera line).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShowWhen {
    #[default]
    FullScreen,
    Always,
    Never,
}

impl ShowWhen {
    /// On for a viewer that is (`fullscreen`) or is not full screen.
    pub fn applies(self, fullscreen: bool) -> bool {
        match self {
            ShowWhen::FullScreen => fullscreen,
            ShowWhen::Always => true,
            ShowWhen::Never => false,
        }
    }
}

/// Where enlarged pixels are drawn as sharp squares instead of smoothed
/// (from 100% up): image-quality work looks at noise and sharpening.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharpPixels {
    #[default]
    InCompare,
    Everywhere,
    Never,
}

impl SharpPixels {
    pub const ALL: [SharpPixels; 3] = [SharpPixels::InCompare, SharpPixels::Everywhere, SharpPixels::Never];

    pub fn label(self) -> &'static str {
        match self {
            SharpPixels::InCompare => "In Compare",
            SharpPixels::Everywhere => "Everywhere",
            SharpPixels::Never => "Never",
        }
    }

    /// Sharp in Compare (`compare`) or in the viewer.
    pub fn applies(self, compare: bool) -> bool {
        match self {
            SharpPixels::InCompare => compare,
            SharpPixels::Everywhere => true,
            SharpPixels::Never => false,
        }
    }

    /// The choice that flips sharp pixels where the toggle was used (Compare
    /// or the viewer), changing the other place as little as possible.
    pub fn toggled(self, compare: bool) -> SharpPixels {
        match (compare, self.applies(compare)) {
            (true, true) => SharpPixels::Never,
            (true, false) => SharpPixels::InCompare,
            (false, true) => SharpPixels::InCompare,
            (false, false) => SharpPixels::Everywhere,
        }
    }
}

/// How Compare was set up last (view mode, layout, overlays), so the next
/// Compare starts the same way. Names, not types, so this crate does not
/// depend on the UI and an unknown name falls back to the default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompareSetup {
    /// "SideBySide", "Split" or "Difference".
    pub mode: String,
    /// "Auto", "Columns", "Rows" or "Grid".
    pub arrange: String,
    pub sync: bool,
    /// Match pixels instead of framing.
    pub pixel_basis: bool,
    pub histograms: bool,
    pub camera_strip: bool,
    pub pixel_values: bool,
    /// Inspect view name ("Off", "Clipping", ...).
    pub inspect: String,
}

impl Default for CompareSetup {
    fn default() -> Self {
        Self { mode: "SideBySide".into(), arrange: "Auto".into(), sync: true, pixel_basis: false, histograms: false, camera_strip: false, pixel_values: false, inspect: "Off".into() }
    }
}

/// What the second line of the viewer caption shows (camera settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptionFields {
    pub exposure: bool,
    pub aperture: bool,
    pub iso: bool,
    pub focal: bool,
    pub taken: bool,
    pub camera: bool,
    pub lens: bool,
}

impl Default for CaptionFields {
    fn default() -> Self {
        CaptionFields { exposure: true, aperture: true, iso: true, focal: true, taken: true, camera: false, lens: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FitMode {
    /// Shrink large images to fit, show small images at 100%.
    FitLarge,
    /// Always scale to fit the window (enlarges small images too).
    FitAlways,
    /// Fill the window (crop overflow).
    Fill,
    FitWidth,
    FitHeight,
    Actual,
}

impl FitMode {
    pub fn label(self) -> &'static str {
        match self {
            FitMode::FitLarge => "Fit large images",
            FitMode::FitAlways => "Fit all images",
            FitMode::Fill => "Fill window",
            FitMode::FitWidth => "Fit width",
            FitMode::FitHeight => "Fit height",
            FitMode::Actual => "Actual size (100%)",
        }
    }
    pub const ALL: [FitMode; 6] = [
        FitMode::FitLarge,
        FitMode::FitAlways,
        FitMode::Fill,
        FitMode::FitWidth,
        FitMode::FitHeight,
        FitMode::Actual,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Created,
    Type,
    Dimensions,
    DateTaken,
    Rating,
    Flagged,
    ColorLabel,
    /// The order the user arranged by dragging thumbnails (per folder).
    Custom,
}

impl SortKey {
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Name",
            SortKey::Size => "File size",
            SortKey::Modified => "Date modified",
            SortKey::Created => "Date created",
            SortKey::Type => "Type",
            SortKey::Dimensions => "Dimensions",
            SortKey::DateTaken => "Date taken (EXIF)",
            SortKey::Rating => "Rating",
            SortKey::Flagged => "Flagged",
            SortKey::ColorLabel => "Color label",
            SortKey::Custom => "Custom order (drag to arrange)",
        }
    }
    pub const ALL: [SortKey; 11] = [
        SortKey::Name,
        SortKey::Size,
        SortKey::Modified,
        SortKey::Created,
        SortKey::Type,
        SortKey::Dimensions,
        SortKey::DateTaken,
        SortKey::Rating,
        SortKey::Flagged,
        SortKey::ColorLabel,
        SortKey::Custom,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserView {
    Thumbnails,
    Details,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SlideshowSettings {
    pub interval_secs: f32,
    pub transition: String,
    pub transition_secs: f32,
    pub random_order: bool,
    pub loop_show: bool,
    pub include_subfolders: bool,
    pub show_caption: bool,
    pub ken_burns: bool,
    pub fit: FitMode,
    /// Videos in the slideshow play their sound (off: they play muted).
    pub video_sound: bool,
    /// Longest time one video plays before the next slide, in seconds
    /// (0: until it ends).
    pub video_max_secs: f32,
}

impl Default for SlideshowSettings {
    fn default() -> Self {
        Self {
            interval_secs: 4.0,
            transition: "Crossfade".into(),
            transition_secs: 0.8,
            random_order: false,
            loop_show: true,
            include_subfolders: false,
            show_caption: true,
            ken_burns: false,
            fit: FitMode::FitAlways,
            video_sound: false,
            video_max_secs: 0.0,
        }
    }
}

/// Videos played in the viewer.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoSettings {
    /// A video opened on its own (Enter, double-click, Explorer) opens in
    /// video mode instead of playing in the viewer.
    pub open_in_video_mode: bool,
    /// Sound volume, 1.0 as recorded.
    pub volume: f32,
    pub muted: bool,
    /// Start again from the beginning at the end.
    pub repeat: bool,
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self { open_in_video_mode: false, volume: 1.0, muted: false, repeat: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub accent: [u8; 3],
    pub ui_scale: f32,
    pub wheel_action: WheelAction,
    pub fit_mode: FitMode,
    pub open_viewer_fullscreen: bool,
    pub viewer_background: [u8; 3],
    pub checkerboard_alpha: bool,
    /// Before 2.3: false showed sharp pixels from 200% up everywhere. Read
    /// with [`Settings::sharp_pixels`].
    pub smooth_zoom_in: bool,
    /// Where pixels are sharp when zoomed in (`None`: from `smooth_zoom_in`).
    pub sharp_pixels: Option<SharpPixels>,
    /// Compare's last view setup (`None`: the defaults).
    pub compare_setup: Option<CompareSetup>,
    pub animate_zoom: bool,
    /// Viewer and Compare: a small overview with the visible part framed
    /// while the image is larger than the window (drag it to pan).
    pub zoom_navigator: bool,
    pub loop_navigation: bool,
    /// Viewer: after rating, flagging or labelling, go on to the next image.
    pub advance_after_tag: bool,
    pub preload_neighbors: bool,
    pub cache_budget_mb: u64,
    pub thumb_size: f32,
    pub thumb_disk_cache: bool,
    pub show_thumb_captions: bool,
    pub show_hidden_files: bool,
    pub sort_key: SortKey,
    pub sort_desc: bool,
    pub folders_first: bool,
    pub browser_view: BrowserView,
    pub show_folders_in_grid: bool,
    pub confirm_delete: bool,
    pub jpeg_quality: u8,
    pub keep_exif_on_save: bool,
    pub lossless_jpeg_rotate: bool,
    /// The crop tool's Lossless choice for JPEGs (last used).
    pub lossless_crop: bool,
    pub color_manage: bool,
    /// Viewer: show camera RAW files by their embedded JPEG instead of
    /// developing the raw data (see `decode::set_raw_embedded`).
    pub raw_embedded_jpeg: bool,
    pub magnifier_zoom: f32,
    pub magnifier_size: f32,
    pub last_folder: Option<PathBuf>,
    pub favorites: Vec<PathBuf>,
    pub recent_folders: Vec<PathBuf>,
    pub tree_width: f32,
    pub preview_height: f32,
    pub show_preview_pane: bool,
    /// Viewer: the Info panel is open when Lumen starts. Settings files from
    /// before 2.2 call it `show_info_overlay` (it also showed the caption in
    /// full screen then). Since 2.3 only read while `viewer_panels` was never
    /// saved; see [`Settings::start_panels`].
    #[serde(alias = "show_info_overlay")]
    pub info_panel_on_start: bool,
    /// Viewer: open the info panel, filmstrip and histogram as they were when
    /// Lumen last closed.
    pub remember_viewer_panels: bool,
    /// The viewer's panels when Lumen last closed (`None` until first saved).
    pub viewer_panels: Option<ViewerPanels>,
    /// Viewer: the caption (position, name, size, zoom, rating, flag, label)
    /// shows in full screen too. In a window it always shows.
    pub fullscreen_caption: bool,
    /// Viewer: a second caption line with the camera settings.
    pub caption_exif: ShowWhen,
    /// Which camera settings that line shows.
    pub caption_fields: CaptionFields,
    pub slideshow: SlideshowSettings,
    /// Videos in the viewer: where they open, volume and repeat.
    pub video: VideoSettings,
    pub window_maximized: bool,
    /// Size of the window when it was last closed un-maximized (points).
    pub window_size: Option<[f32; 2]>,
    /// Top-left corner of the window when it was last closed (un-maximized,
    /// or of the monitor it was maximized on), in screen pixels. Used only
    /// while it is still on a connected monitor.
    pub window_pos: Option<[i32; 2]>,
    pub first_run_done: bool,
    /// Camera comparison projects opened lately (their folders), most recent first.
    pub recent_projects: Vec<PathBuf>,
    pub copy_move_targets: Vec<PathBuf>,
    pub external_editors: Vec<ExternalEditor>,
    /// Hand files opened from Explorer to the already running Lumen window
    /// instead of starting a second instance.
    pub reuse_window: bool,
    /// Keyboard preset id ("lumen" or "faststone"); see `ui::keymap::Preset`.
    pub keymap_preset: String,
    /// User changes on top of the preset: per mode and command, the exact keys.
    pub key_overrides: Vec<KeyOverride>,
    /// Text under thumbnails in the browser grid.
    pub thumb_caption: ThumbCaption,
    /// Viewer: slide-in panels when the mouse touches a screen edge. Kept for
    /// settings files from before 2.2 (on meant everywhere); `edge_panel_mode`
    /// says when, once chosen. Read both with [`Settings::edge_panels`].
    pub edge_panels: bool,
    pub edge_panel_mode: Option<ShowWhen>,
    /// Viewer histogram: luminance, RGB or both (click the histogram to switch).
    pub viewer_histogram: ViewerHistogram,
    /// Skip the "this sends the coordinates to openstreetmap.org" confirmation.
    pub gps_map_no_confirm: bool,
    /// Company branding of every report, unless a project has its own.
    pub report_branding: crate::report::Branding,
    /// Remote AI analysis settings (`lumen_ai::AiSettings`, read by the app).
    /// Kept as raw JSON so this crate does not depend on the AI client, and a
    /// build without the `ai` feature keeps them unchanged.
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub ai: serde_json::Value,
}

/// Which viewer panels are open (remembered between runs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewerPanels {
    pub info: bool,
    pub filmstrip: bool,
    pub histogram: bool,
}

/// How many recent projects are kept.
pub const RECENT_PROJECTS: usize = 5;

/// "In `mode`, `command` uses exactly `keys`" (empty = unbound). Plain strings so a
/// renamed command or unknown key never makes the whole settings file unreadable.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyOverride {
    pub mode: String,
    pub command: String,
    pub keys: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThumbCaption {
    None,
    Name,
    #[default]
    NameDetails,
    NameDate,
}

impl ThumbCaption {
    pub const ALL: [ThumbCaption; 4] = [ThumbCaption::None, ThumbCaption::Name, ThumbCaption::NameDetails, ThumbCaption::NameDate];
    pub fn label(self) -> &'static str {
        match self {
            ThumbCaption::None => "None",
            ThumbCaption::Name => "File name",
            ThumbCaption::NameDetails => "Name, dimensions and size",
            ThumbCaption::NameDate => "Name and date",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct ExternalEditor {
    pub name: String,
    pub exe: PathBuf,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Dark,
            accent: [86, 156, 255],
            ui_scale: 1.0,
            wheel_action: WheelAction::Navigate,
            fit_mode: FitMode::FitLarge,
            open_viewer_fullscreen: false,
            viewer_background: [14, 14, 16],
            checkerboard_alpha: true,
            smooth_zoom_in: true,
            sharp_pixels: None,
            compare_setup: None,
            animate_zoom: true,
            zoom_navigator: true,
            loop_navigation: false,
            advance_after_tag: false,
            preload_neighbors: true,
            cache_budget_mb: 1536,
            thumb_size: 168.0,
            thumb_disk_cache: true,
            show_thumb_captions: true,
            show_hidden_files: false,
            sort_key: SortKey::Name,
            sort_desc: false,
            folders_first: true,
            browser_view: BrowserView::Thumbnails,
            show_folders_in_grid: true,
            confirm_delete: true,
            jpeg_quality: 92,
            keep_exif_on_save: true,
            lossless_jpeg_rotate: true,
            lossless_crop: false,
            color_manage: true,
            raw_embedded_jpeg: false,
            magnifier_zoom: 3.0,
            magnifier_size: 260.0,
            last_folder: None,
            favorites: Vec::new(),
            recent_folders: Vec::new(),
            tree_width: 260.0,
            preview_height: 260.0,
            show_preview_pane: true,
            info_panel_on_start: false,
            remember_viewer_panels: true,
            viewer_panels: None,
            fullscreen_caption: true,
            caption_exif: ShowWhen::FullScreen,
            caption_fields: CaptionFields::default(),
            slideshow: SlideshowSettings::default(),
            video: VideoSettings::default(),
            window_maximized: true,
            window_size: None,
            window_pos: None,
            first_run_done: false,
            recent_projects: Vec::new(),
            copy_move_targets: Vec::new(),
            external_editors: Vec::new(),
            reuse_window: true,
            keymap_preset: "lumen".into(),
            key_overrides: Vec::new(),
            thumb_caption: ThumbCaption::NameDetails,
            edge_panels: true,
            edge_panel_mode: None,
            viewer_histogram: ViewerHistogram::Both,
            gps_map_no_confirm: false,
            report_branding: crate::report::Branding::default(),
            ai: serde_json::Value::Null,
        }
    }
}

/// Directory holding settings, tags database and caches.
pub fn data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("portable.txt").exists() {
                return dir.join("LumenData");
            }
        }
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Lumen")
}

pub fn cache_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join("portable.txt").exists() {
                return dir.join("LumenData").join("cache");
            }
        }
    }
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Lumen")
}

/// Rename a data file that failed to parse to `<name>.bad-<timestamp>.json`
/// next to it, so defaults can be used without overwriting the user's data.
/// Returns the new path.
pub fn quarantine_bad_file(path: &Path) -> Option<PathBuf> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let dir = path.parent()?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut target = dir.join(format!("{stem}.bad-{stamp}.json"));
    let mut n = 1;
    while target.exists() {
        target = dir.join(format!("{stem}.bad-{stamp}-{n}.json"));
        n += 1;
    }
    std::fs::rename(path, &target).ok()?;
    Some(target)
}

impl Settings {
    fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(s) => s,
                Err(e) => {
                    // Keep the unreadable file so the next save does not destroy it.
                    log::warn!("settings.json is unreadable ({e}); using defaults");
                    quarantine_bad_file(&path);
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    /// Save on the background writer thread. The file is replaced atomically
    /// with its content flushed to disk first, so a crash or power cut never
    /// leaves a damaged or empty settings.json.
    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            crate::persist::write_later(Self::path(), text.into_bytes(), None);
        }
    }

    /// Save now on this thread (on exit), after any background save still running.
    pub fn save_now(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = crate::persist::write_now(&Self::path(), text.as_bytes());
        }
    }

    /// Caption shown under thumbnails (`None` also clears the legacy on/off switch).
    pub fn caption(&self) -> ThumbCaption {
        if self.show_thumb_captions {
            self.thumb_caption
        } else {
            ThumbCaption::None
        }
    }

    pub fn set_thumb_caption(&mut self, c: ThumbCaption) {
        self.show_thumb_captions = c != ThumbCaption::None;
        if c != ThumbCaption::None {
            self.thumb_caption = c;
        }
    }

    /// When the viewer's edge panels pop up. A file from before the choice
    /// existed: on means full screen only (in a window the edges belong to the
    /// window), off stays off.
    pub fn edge_panels(&self) -> ShowWhen {
        self.edge_panel_mode.unwrap_or(if self.edge_panels { ShowWhen::FullScreen } else { ShowWhen::Never })
    }

    pub fn set_edge_panels(&mut self, m: ShowWhen) {
        self.edge_panel_mode = Some(m);
        self.edge_panels = m != ShowWhen::Never;
    }

    /// Where pixels are sharp when zoomed in. A file from before the choice
    /// existed: smoothing turned off meant sharp everywhere.
    pub fn sharp_pixels(&self) -> SharpPixels {
        self.sharp_pixels.unwrap_or(if self.smooth_zoom_in { SharpPixels::InCompare } else { SharpPixels::Everywhere })
    }

    pub fn set_sharp_pixels(&mut self, m: SharpPixels) {
        self.sharp_pixels = Some(m);
        self.smooth_zoom_in = m != SharpPixels::Everywhere;
    }

    /// The viewer panels to open at start: the last ones while they are
    /// remembered (a file from before 2.3: the info panel as "on start" said),
    /// otherwise none.
    pub fn start_panels(&self) -> ViewerPanels {
        if !self.remember_viewer_panels {
            return ViewerPanels::default();
        }
        self.viewer_panels.unwrap_or(ViewerPanels { info: self.info_panel_on_start, ..ViewerPanels::default() })
    }

    /// Note a project folder as the most recent one.
    pub fn push_recent_project(&mut self, root: &std::path::Path) {
        self.recent_projects.retain(|p| p != root);
        self.recent_projects.insert(0, root.to_path_buf());
        self.recent_projects.truncate(RECENT_PROJECTS);
    }

    pub fn push_recent(&mut self, folder: &std::path::Path) {
        self.recent_folders.retain(|p| p != folder);
        self.recent_folders.insert(0, folder.to_path_buf());
        self.recent_folders.truncate(15);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_histogram_cycles_and_defaults() {
        let mut m = ViewerHistogram::Luminance;
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push(m);
            m = m.next();
        }
        assert_eq!(m, ViewerHistogram::Luminance);
        assert!(seen.contains(&ViewerHistogram::Rgb) && seen.contains(&ViewerHistogram::Both));
        // Settings saved before the option existed load with the default.
        let s: Settings = serde_json::from_str(r#"{"thumb_size": 200.0}"#).unwrap();
        assert_eq!(s.viewer_histogram, ViewerHistogram::Both);
        let s: Settings = serde_json::from_str(r#"{"viewer_histogram": "Rgb"}"#).unwrap();
        assert_eq!(s.viewer_histogram, ViewerHistogram::Rgb);
    }

    #[test]
    fn info_overlay_setting_splits_and_migrates() {
        // Before 2.2 one switch opened the Info panel and showed the caption in full screen.
        let s: Settings = serde_json::from_str(r#"{"show_info_overlay": true}"#).unwrap();
        assert!(s.info_panel_on_start && s.fullscreen_caption);
        let s: Settings = serde_json::from_str(r#"{"show_info_overlay": false}"#).unwrap();
        assert!(!s.info_panel_on_start && s.fullscreen_caption);
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(!s.info_panel_on_start && s.fullscreen_caption);
        assert_eq!(s.caption_exif, ShowWhen::FullScreen);
        assert!(s.caption_fields.exposure && s.caption_fields.taken && !s.caption_fields.camera);
        let s: Settings = serde_json::from_str(r#"{"caption_fields": {"camera": true}}"#).unwrap();
        assert!(s.caption_fields.camera && s.caption_fields.iso);
        // Saved again under the new names, it reads back the same.
        let s = Settings { info_panel_on_start: true, fullscreen_caption: false, caption_exif: ShowWhen::Always, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert!(back.info_panel_on_start && !back.fullscreen_caption);
        assert_eq!(back.caption_exif, ShowWhen::Always);
    }

    #[test]
    fn viewer_panels_are_remembered_and_migrate() {
        // Before 2.3: only the info panel had an "on start" switch.
        let s: Settings = serde_json::from_str(r#"{"info_panel_on_start": true}"#).unwrap();
        assert!(s.remember_viewer_panels);
        assert_eq!(s.start_panels(), ViewerPanels { info: true, filmstrip: false, histogram: false });
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.start_panels(), ViewerPanels::default());
        // Saved panels win; off starts with none.
        let mut s = Settings { info_panel_on_start: true, viewer_panels: Some(ViewerPanels { info: false, filmstrip: true, histogram: true }), ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.start_panels(), ViewerPanels { info: false, filmstrip: true, histogram: true });
        s.remember_viewer_panels = false;
        assert_eq!(s.start_panels(), ViewerPanels::default());
    }

    #[test]
    fn recent_projects_keep_five_newest_first() {
        let mut s = Settings::default();
        for i in 0..7 {
            s.push_recent_project(Path::new(&format!("C:/p{i}")));
        }
        s.push_recent_project(Path::new("C:/p4"));
        let names: Vec<String> = s.recent_projects.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(names, ["C:/p4", "C:/p6", "C:/p5", "C:/p3", "C:/p2"]);
        let s: Settings = serde_json::from_str(r#"{"window_pos": [-1900, 40]}"#).unwrap();
        assert_eq!(s.window_pos, Some([-1900, 40]));
    }

    #[test]
    fn edge_panels_choice_migrates_the_old_switch() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.edge_panels(), ShowWhen::FullScreen);
        let s: Settings = serde_json::from_str(r#"{"edge_panels": true}"#).unwrap();
        assert_eq!(s.edge_panels(), ShowWhen::FullScreen);
        let s: Settings = serde_json::from_str(r#"{"edge_panels": false}"#).unwrap();
        assert_eq!(s.edge_panels(), ShowWhen::Never);
        let mut s = Settings::default();
        s.set_edge_panels(ShowWhen::Always);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.edge_panels(), ShowWhen::Always);
        assert!(back.edge_panels);
        s.set_edge_panels(ShowWhen::Never);
        assert!(!s.edge_panels);
        assert!(ShowWhen::FullScreen.applies(true) && !ShowWhen::FullScreen.applies(false));
        assert!(ShowWhen::Always.applies(false) && !ShowWhen::Never.applies(true));
    }

    #[test]
    fn sharp_pixels_migrates_and_toggles() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.sharp_pixels(), SharpPixels::InCompare);
        let s: Settings = serde_json::from_str(r#"{"smooth_zoom_in": false}"#).unwrap();
        assert_eq!(s.sharp_pixels(), SharpPixels::Everywhere);
        let mut s = Settings::default();
        s.set_sharp_pixels(SharpPixels::Never);
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.sharp_pixels(), SharpPixels::Never);
        assert!(SharpPixels::InCompare.applies(true) && !SharpPixels::InCompare.applies(false));
        // The toggle flips the place it is used in.
        for m in SharpPixels::ALL {
            for compare in [true, false] {
                assert_ne!(m.toggled(compare).applies(compare), m.applies(compare), "{m:?} compare={compare}");
            }
        }
        assert_eq!(SharpPixels::InCompare.toggled(false), SharpPixels::Everywhere);
        assert_eq!(SharpPixels::Everywhere.toggled(false), SharpPixels::InCompare);
    }

    #[test]
    fn compare_setup_defaults_and_round_trips() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert!(s.compare_setup.is_none());
        let d = CompareSetup::default();
        assert!(d.sync && d.mode == "SideBySide" && d.inspect == "Off");
        let c: CompareSetup = serde_json::from_str(r#"{"histograms": true}"#).unwrap();
        assert!(c.histograms && c.sync && c.arrange == "Auto");
        let s = Settings { compare_setup: Some(CompareSetup { mode: "Split".into(), pixel_values: true, ..Default::default() }), ..Default::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.compare_setup, s.compare_setup);
    }

    #[test]
    fn report_branding_defaults_and_round_trips() {
        // Settings from before branding: no branding, Lumen's look.
        let s: Settings = serde_json::from_str(r#"{"thumb_size": 200.0, "keymap_preset": "lumen"}"#).unwrap();
        assert!(s.report_branding.is_empty());
        let branding = crate::report::Branding { company: "Acme".into(), logo: r"C:\Users\x\AppData\Roaming\Lumen\report-logo.png".into(), accent: Some([10, 20, 30]), footer: "Confidential".into() };
        let s = Settings { report_branding: branding, ..Default::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string_pretty(&s).unwrap()).unwrap();
        assert_eq!(back.report_branding, s.report_branding);
    }
}
