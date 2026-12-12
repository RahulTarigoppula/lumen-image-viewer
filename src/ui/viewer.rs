//! Viewer mode: smooth zoom/pan on images of any size, magnifier, crop, live
//! preview editing, info panel, filmstrip and animation playback.

use super::commands::Command;
use super::roi::{AxisSnap, ImageTransform, RoiEditor, RoiOptions, RoiSnap};
use super::safe::{safe_clamp, sane_zoom};
use super::icons as I;
use super::theme::{self, size, text, Palette};
use super::tips;
use super::widgets;
use crate::app::Core;
use crate::catalog;
use crate::edit::{EditSession, EditTool, Histogram, HistogramPaint, ToolUiCtx};
use crate::loader::{LoadState, LoadedImage};
use crate::render::{self, GpuImage};
use crate::settings::{CaptionFields, FitMode, ShowWhen, ViewerHistogram, WheelAction};
use crate::thumbs::{Thumb, ThumbKey};
use crossbeam_channel::Receiver;
use egui::{Align2, Color32, CornerRadius, FontId, Key, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum ViewerEvent {
    Command(Command),
    Close,
    /// Crop the JPEG file `path` in place without re-encoding it: (x, y, w,
    /// h) in the file's displayed pixels.
    LosslessCrop { path: PathBuf, rect: (u32, u32, u32, u32) },
}

struct Anim {
    path: PathBuf,
    frame: usize,
    next_at: Instant,
    playing: bool,
    /// One texture per frame when the whole animation is small enough
    /// (no re-upload on every loop), otherwise a single reused texture.
    frame_tex: Vec<Option<egui::TextureHandle>>,
    tex: Option<egui::TextureHandle>,
    shown_frame: usize,
    /// Number of frames this state was built for (`frame_tex` is empty for
    /// large animations, so its length cannot stand in for this).
    frame_count: usize,
}

impl Anim {
    /// Whether this playback state belongs to a different animation.
    fn is_stale(&self, path: &Path, frame_count: usize) -> bool {
        self.path != path || self.frame_count != frame_count
    }
}

/// Cache all frames of an animation as textures when it has at most this many pixels in total.
const ANIM_CACHE_PIXELS: u64 = 24_000_000;

/// The screen-sized working copy a tool previews on, prepared off the UI thread.
struct ToolBase {
    image: Arc<RgbaImage>,
    scale: f32,
    histogram: Histogram,
}

struct ActiveTool {
    tool: Box<dyn EditTool>,
    base: Option<ToolBase>,
    base_rx: Option<Receiver<ToolBase>>,
    version: u64,
    preview: Option<GpuImage>,
    preview_version: u64,
    rx: Option<Receiver<(u64, RgbaImage)>>,
    running: Option<u64>,
    final_rx: Option<Receiver<RgbaImage>>,
    show_original: bool,
    error: Option<String>,
    /// The user changed something (parameters, strokes, shapes) since the tool
    /// opened or was reset: closing it without Apply asks first.
    touched: bool,
    /// The tool's how-to text from its last frame (the header's (i) tooltip).
    hints: Vec<String>,
}

impl ActiveTool {
    fn scale(&self) -> f32 {
        self.base.as_ref().map(|b| b.scale).unwrap_or(1.0)
    }
}

/// Identifies what a cached `GpuImage` was built from. Keying decoded images by
/// the pyramid allocation means a re-decode of the same path (lossless rotate,
/// external change) always gets a fresh texture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GpuKey {
    Decoded(usize),
    Edit(u64),
}

impl GpuKey {
    fn decoded(l: &LoadedImage) -> Self {
        GpuKey::Decoded(Arc::as_ptr(&l.pyramid[0]) as usize)
    }
}

/// A GPU copy kept for an image that is not on screen (the one just left, or
/// a neighbour pre-warmed while the viewer is idle).
struct SpareGpu {
    path: PathBuf,
    key: GpuKey,
    img: GpuImage,
    /// Its tiles for the view it will open with are uploaded.
    warm: bool,
}

/// What was painted for the file on screen, so the next picture can fade in over it.
#[derive(Clone)]
enum FadeSrc {
    /// The full image (in `gpu` or, once stepped away from, `gpu_spare`).
    Gpu(GpuKey),
    /// A thumbnail, quick preview or animation frame.
    Tex(egui::TextureHandle),
}

#[derive(Clone)]
struct Drawn {
    path: PathBuf,
    /// The full image, not a thumbnail or quick preview.
    full: bool,
    src: FadeSrc,
    rect: Rect,
    zoom: f32,
    nearest: bool,
    /// The egui pass it was painted in (a gap means it is no longer on screen).
    pass: u64,
}

struct Fade {
    from: Drawn,
    start: Instant,
}

/// Length of the crossfade between pictures.
const FADE_SECS: f32 = 0.14;
/// Loading spinners show only once a load has taken this long.
const SPINNER_DELAY: Duration = Duration::from_millis(250);

/// Whether going from what was painted (`last_path`, `last_full`) to
/// (`path`, `full`) crossfades: another file, or the full image replacing
/// the thumbnail or quick preview.
fn fade_wanted(last_path: &Path, last_full: bool, path: &Path, full: bool) -> bool {
    last_path != path || (!last_full && full)
}

/// Opacity of the incoming picture `secs` into a crossfade (ease-out).
fn fade_alpha(secs: f32) -> f32 {
    let t = (secs / FADE_SECS).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// GPU copies kept besides the image on screen (so about three in all).
const GPU_SPARES: usize = 2;
/// Most texture memory the spare copies may hold together.
const GPU_SPARE_BYTES: u64 = 512 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Edge {
    Top,
    Right,
    Bottom,
    Left,
}

/// Which edge of `view` the pointer is within `margin` points of (nearest wins).
pub fn edge_at(view: Rect, pos: Pos2, margin: f32) -> Option<Edge> {
    if !view.is_positive() || pos.x < view.min.x - 1.0 || pos.x > view.max.x + 1.0 || pos.y < view.min.y - 1.0 || pos.y > view.max.y + 1.0 {
        return None;
    }
    let d = [(Edge::Top, pos.y - view.min.y), (Edge::Right, view.max.x - pos.x), (Edge::Bottom, view.max.y - pos.y), (Edge::Left, pos.x - view.min.x)];
    d.iter().filter(|(_, v)| *v <= margin).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(e, _)| *e)
}

/// Pop-out edge panel state (FastStone-style full-screen panels).
#[derive(Default)]
struct EdgeState {
    dwell: Option<(Edge, Instant)>,
    open: Option<Edge>,
    /// Last opened edge, kept while the panel fades out.
    shown: Option<Edge>,
    panel_rect: Option<Rect>,
}

const EDGE_MARGIN: f32 = 6.0;
/// Long enough that passing the pointer over an edge does not pop a panel.
const EDGE_DWELL: Duration = Duration::from_millis(400);

/// Width of the tool and crop panels (every tool gets the same width).
const TOOL_PANEL_W: f32 = 320.0;
/// Below this window width the Info panel hides by itself (the picture would
/// get too little room); it comes back when the window grows.
pub const INFO_MIN_WINDOW: f32 = 700.0;

/// Width range of the Info panel in a window `window_w` wide: 220 to 520
/// points, never more than 40% of the window.
pub fn info_panel_range(window_w: f32) -> (f32, f32) {
    let max = safe_clamp(window_w * 0.4, 160.0, 520.0);
    (220.0_f32.min(max), max)
}
/// Height of a filmstrip thumbnail cell.
const FILM_CELL_H: f32 = 64.0;

/// Captions of `Command::EDIT_GROUPS`, in the same order.
pub const EDIT_GROUP_NAMES: [&str; 5] = ["Rotate & flip", "Crop & size", "Adjust", "Text & frame", "Draw & retouch"];

/// Wheel delta in points per mouse-wheel notch.
pub const WHEEL_NOTCH: f32 = 40.0;

/// Turns wheel / touchpad scrolling into whole navigation steps. A mouse steps
/// once per notch; a precision touchpad swipe steps once per gesture.
#[derive(Default, Debug)]
pub struct WheelNav {
    acc: f32,
    last: Option<f64>,
    latched: bool,
}

impl WheelNav {
    /// Feed this frame's vertical delta (points, + = up). Returns -1, 0 or +1.
    pub fn feed(&mut self, delta: f32, precise: bool, now: f64) -> i32 {
        if delta == 0.0 {
            return 0;
        }
        let idle = self.last.map(|t| now - t > 0.3).unwrap_or(true);
        if idle || (self.acc != 0.0 && self.acc.signum() != delta.signum()) {
            self.acc = 0.0;
            self.latched = false;
        }
        self.last = Some(now);
        if self.latched {
            return 0;
        }
        self.acc += delta;
        let threshold = if precise { WHEEL_NOTCH * 1.5 } else { WHEEL_NOTCH * 0.9 };
        if self.acc.abs() >= threshold {
            let s = self.acc.signum() as i32;
            if precise {
                // One image per touchpad swipe: wait for the gesture to end.
                self.latched = true;
                self.acc = 0.0;
            } else {
                self.acc = (self.acc - self.acc.signum() * WHEEL_NOTCH).clamp(-WHEEL_NOTCH * 0.5, WHEEL_NOTCH * 0.5);
            }
            return s;
        }
        0
    }
}

/// True for scroll events from a precision touchpad (smooth deltas) rather
/// than a notched mouse wheel. On Windows both arrive as line deltas; wheels
/// report whole notches.
pub fn is_precise_scroll(unit: egui::MouseWheelUnit, delta: Vec2) -> bool {
    match unit {
        egui::MouseWheelUnit::Point => true,
        egui::MouseWheelUnit::Line => {
            let frac = |v: f32| (v - v.round()).abs() > 0.01;
            delta.x != 0.0 || frac(delta.y) || (delta.y != 0.0 && delta.y.abs() < 1.0)
        }
        egui::MouseWheelUnit::Page => false,
    }
}

/// Scroll / gesture input of one frame, with ctrl-wheel and pinch kept apart
/// (egui's `zoom_delta()` folds ctrl+wheel in, which would count it twice).
#[derive(Default, Debug, Clone, Copy)]
pub struct ScrollInput {
    /// Vertical wheel delta in points (all sources).
    pub wheel: f32,
    /// Delta of precise (touchpad) events, both axes, in points.
    pub precise: Vec2,
    pub any_precise: bool,
    /// Pinch zoom factor from touch screens / gesture events (1 = none).
    pub pinch: f32,
    /// Two-finger touch-screen pan in points.
    pub touch_pan: Vec2,
}

pub fn scroll_input(i: &egui::InputState) -> ScrollInput {
    let mut s = ScrollInput { pinch: 1.0, ..Default::default() };
    let mut gesture_zoom = 1.0;
    for e in &i.raw.events {
        match e {
            egui::Event::MouseWheel { unit, delta, .. } => {
                let k = match unit {
                    egui::MouseWheelUnit::Point => 1.0,
                    egui::MouseWheelUnit::Line => WHEEL_NOTCH,
                    egui::MouseWheelUnit::Page => 400.0,
                };
                s.wheel += delta.y * k;
                if is_precise_scroll(*unit, *delta) {
                    s.any_precise = true;
                    s.precise += *delta * k;
                }
            }
            egui::Event::Zoom(f) => gesture_zoom *= *f,
            _ => {}
        }
    }
    match i.multi_touch() {
        Some(t) => {
            s.pinch = t.zoom_delta;
            s.touch_pan = t.translation_delta;
        }
        None => s.pinch = gesture_zoom,
    }
    s
}

/// Image point (pixels) for a normalized centre when the zoom ratio is locked.
pub fn locked_center(norm: Vec2, img: (u32, u32)) -> Vec2 {
    Vec2::new(norm.x.clamp(0.0, 1.0) * img.0 as f32, norm.y.clamp(0.0, 1.0) * img.1 as f32)
}

pub struct CropState {
    /// The area (in pixels of the displayed image; rescaled when that changes,
    /// e.g. right after a rotate).
    pub roi: RoiEditor,
    /// The area the crop started with (in the same pixels): anything else is the user's work.
    initial: [f32; 4],
    /// Lossless crop of an unedited JPEG: its block grid, or why it cannot
    /// be done. `None` for other files and for edited images.
    lossless: Option<Result<LosslessGrid, String>>,
}

/// The block grid of the JPEG being cropped, for lossless crop.
struct LosslessGrid {
    grid: lumen_core::jpeg_lossless::CropGrid,
    /// Pixels of the image shown per displayed pixel of the file (1 unless
    /// the image shown is scaled).
    scale: (f32, f32),
}

impl LosslessGrid {
    /// The grid in the crop tool's pixels.
    fn snap(&self) -> RoiSnap {
        let (ax, ay) = self.grid.axes();
        RoiSnap { x: AxisSnap { step: ax.step as f32 * self.scale.0, from_end: ax.from_end }, y: AxisSnap { step: ay.step as f32 * self.scale.1, from_end: ay.from_end } }
    }

    /// "The left and top edges snap to a 16 px grid".
    fn edges_text(&self) -> String {
        let (ax, ay) = self.grid.axes();
        let step = if ax.step == ay.step { format!("{} px", ax.step) } else { format!("{} × {} px", ax.step, ay.step) };
        let (x, y) = (if ax.from_end { "right" } else { "left" }, if ay.from_end { "bottom" } else { "top" });
        format!("The {x} and {y} edges snap to a {step} grid")
    }
}

impl CropState {
    /// x0, y0, x1, y1 in image pixels.
    pub fn rect(&self) -> [f32; 4] {
        self.roi.rect().unwrap_or(self.initial)
    }

    fn touched(&self) -> bool {
        self.rect() != self.initial || self.roi.aspect().is_some()
    }
}

/// What runs once the user answers the discard prompt with Discard.
enum Pending {
    /// Move by this many images.
    Step(isize),
    /// Leave the viewer.
    Close,
    /// Close the open tool or crop (Esc).
    CancelTool,
    /// Open another tool, or crop, in place of the current one.
    OpenTool(Box<dyn EditTool>),
    StartCrop,
}

pub struct Viewer {
    pub list: Vec<PathBuf>,
    pub index: usize,
    pub zoom: f32,
    pub center: Vec2,
    pub auto_fit: Option<FitMode>,
    zoom_target: Option<(f32, Pos2)>,
    gpu: Option<(PathBuf, GpuKey, GpuImage)>,
    /// Recently shown and pre-warmed neighbours, most recent first.
    gpu_spare: Vec<SpareGpu>,
    /// Direction of the last single step (+1 or -1): preloading looks that way.
    step_dir: isize,
    /// Pyramid of an edited image being built off the UI thread.
    gpu_build: Option<(PathBuf, GpuKey, Receiver<Vec<Arc<RgbaImage>>>)>,
    preview_tex: Option<(PathBuf, egui::TextureHandle)>,
    /// The picture painted last pass and the crossfade away from an earlier one.
    drawn: Option<Drawn>,
    fade: Option<Fade>,
    /// When the file on screen started loading (for the delayed spinner).
    loading_since: Option<(PathBuf, Instant)>,
    anim: Option<Anim>,
    /// The loader keep set from the last `request_loads` (current first).
    keep: Vec<PathBuf>,
    /// After a size-changing edit (crop, resize, rotate): the displayed size
    /// at that moment and the fit mode to re-apply once the new size shows
    /// (the GPU copy of the result is built asynchronously, so fitting at
    /// apply time would fit the old size).
    refit_on_size: Option<((u32, u32), FitMode)>,
    /// Neighbours found too big to keep preloaded (huge panoramas): only
    /// decoded when actually shown.
    no_preload: std::collections::HashSet<PathBuf>,
    pub edit: Option<EditSession>,
    tool: Option<ActiveTool>,
    pub crop: Option<CropState>,
    pub show_info: bool,
    pub show_histogram: bool,
    /// Pixel values under the pointer (Shift+V).
    pub show_pixel: bool,
    /// Clipping, false color, peaking, one channel or a gain map view over the image (Shift+O).
    pub inspect: super::inspect_view::InspectMode,
    inspect_cache: super::inspect_view::InspectCache,
    /// Screen headroom of the HDR rendition view (clamped to each gain map's range).
    hdr_headroom: f32,
    pub show_filmstrip: bool,
    /// A filmstrip thumbnail was dragged to a new place: (moved file, the file it
    /// was dropped on, after it). The app saves it as the folder's custom order.
    pub film_arranged: Option<(PathBuf, PathBuf, bool)>,
    pub magnifier_locked: bool,
    magnifier_active: bool,
    last_activity: Instant,
    last_view_rect: Rect,
    /// The action waiting for the discard prompt (`confirm_discard`).
    pending: Option<Pending>,
    pub confirm_discard: bool,
    /// A text field had keyboard focus when the tool panels were last drawn.
    /// egui drops focus on Esc before this frame's widgets run, so the Esc
    /// that only leaves a field must not also cancel the tool.
    text_was_focused: bool,
    hist_cache: crate::bg::BgSlot<(PathBuf, u64, usize), Histogram>,
    exif_cache: crate::bg::BgSlot<PathBuf, Option<crate::meta::ExifSummary>>,
    /// (size, mtime) per file so thumbnail lookups never stat() every frame.
    stat_cache: FileStats,
    drag_pan: bool,
    /// When the pop-out panels show as the pointer dwells at a window edge.
    pub edge_panels: ShowWhen,
    /// The window is too narrow for the Info panel: it hides (and comes back
    /// when the window grows) unless `info_forced`. Updated every frame.
    info_narrow: bool,
    /// The Info panel was asked for (I) while the window was narrow.
    info_forced: bool,
    /// Keep zoom and (normalized) position when stepping to another image.
    pub lock_zoom: bool,
    /// (zoom, normalized centre) to apply once the next image's size is known.
    pending_lock: Option<(f32, Vec2)>,
    /// Size of the image the current zoom/centre refer to.
    view_img: (u32, u32),
    edge: EdgeState,
    wheel_nav: WheelNav,
    /// The app window is full screen (the bar auto-hides, the menu shows the check).
    is_fullscreen: bool,
    /// The video on screen, played in place of an image.
    video: crate::video::inline::InlineVideo,
}

impl Viewer {
    pub fn new() -> Self {
        Viewer {
            list: Vec::new(),
            index: 0,
            zoom: 1.0,
            center: Vec2::ZERO,
            auto_fit: Some(FitMode::FitLarge),
            zoom_target: None,
            gpu: None,
            gpu_spare: Vec::new(),
            step_dir: 1,
            gpu_build: None,
            preview_tex: None,
            drawn: None,
            fade: None,
            loading_since: None,
            anim: None,
            keep: Vec::new(),
            refit_on_size: None,
            no_preload: Default::default(),
            edit: None,
            tool: None,
            crop: None,
            show_info: false,
            show_histogram: false,
            show_pixel: false,
            inspect: super::inspect_view::InspectMode::Off,
            inspect_cache: Default::default(),
            hdr_headroom: f32::INFINITY,
            show_filmstrip: false,
            film_arranged: None,
            magnifier_locked: false,
            magnifier_active: false,
            last_activity: Instant::now(),
            last_view_rect: Rect::NOTHING,
            pending: None,
            confirm_discard: false,
            text_was_focused: false,
            hist_cache: Default::default(),
            exif_cache: Default::default(),
            stat_cache: Default::default(),
            drag_pan: false,
            edge_panels: ShowWhen::FullScreen,
            info_narrow: false,
            info_forced: false,
            lock_zoom: false,
            pending_lock: None,
            view_img: (0, 0),
            edge: EdgeState::default(),
            wheel_nav: WheelNav::default(),
            is_fullscreen: false,
            video: Default::default(),
        }
    }

    /// The file on screen is a video.
    pub fn showing_video(&self) -> bool {
        self.current().is_some_and(|p| crate::video::is_video_path(p))
    }

    /// Stop the video on screen and free its decoder and sound output (the
    /// viewer is left or covered).
    pub fn stop_video(&mut self) {
        self.video.close();
    }

    /// Playback commands (play / pause, frame steps, seeking, mute) for a
    /// video on screen. False when no video is shown, so they go on to the
    /// animation player.
    pub fn video_command(&mut self, cmd: Command, s: &mut crate::settings::VideoSettings) -> bool {
        let Some(path) = self.current().filter(|p| crate::video::is_video_path(p)).cloned() else { return false };
        self.video.command(&path, cmd, s)
    }

    /// The video player's state for the dev hook.
    pub fn video_state(&self) -> String {
        self.video.state_text()
    }

    /// Toggle "lock zoom ratio" (keep zoom and position while browsing).
    /// Returns the new state.
    pub fn toggle_lock_zoom(&mut self) -> bool {
        self.lock_zoom = !self.lock_zoom;
        self.pending_lock = None;
        self.lock_zoom
    }

    /// The Info panel is on screen: wanted, and the window wide enough (or it
    /// was asked for in the narrow window).
    pub fn info_visible(&self) -> bool {
        self.show_info && (!self.info_narrow || self.info_forced)
    }

    /// I / the Info button: show or hide the Info panel as it looks now. In a
    /// narrow window that hid it, showing it again keeps it for this size.
    pub fn toggle_info(&mut self) {
        if self.info_visible() {
            self.show_info = false;
            self.info_forced = false;
        } else {
            self.show_info = true;
            self.info_forced = self.info_narrow;
        }
    }

    /// What step()/go_to() do with the view: reset to `fit`, or keep the
    /// current zoom and normalized centre when the zoom is locked. A fitted
    /// view stays fitted (the fit mode is the "ratio" then).
    fn after_index_change(&mut self, fit: FitMode) {
        if self.lock_zoom && self.auto_fit.is_none() && self.view_img.0 > 0 && self.view_img.1 > 0 {
            let (zoom, norm) = match self.pending_lock {
                // Stepping again before the previous image loaded: keep the original lock.
                Some(l) => l,
                None => {
                    let z = self.zoom_target.map(|t| t.0).unwrap_or(self.zoom);
                    (z, Vec2::new(self.center.x / self.view_img.0 as f32, self.center.y / self.view_img.1 as f32))
                }
            };
            self.pending_lock = Some((sane_zoom(zoom), norm));
            self.zoom_target = None;
        } else {
            self.pending_lock = None;
            self.reset_view(fit);
        }
    }

    fn thumb_key(&mut self, path: &Path) -> ThumbKey {
        let (size, mtime) = self.stat_cache.get_or_stat(path);
        ThumbKey::new(path, size, mtime)
    }

    /// The thumbnail key of `path` when its file size and date are cached (no file access).
    fn cached_thumb_key(&self, path: &Path) -> Option<ThumbKey> {
        self.stat_cache.get(path).map(|(size, mtime)| ThumbKey::new(path, size, mtime))
    }

    /// File sizes and dates already known (from the browser's listing), so
    /// stepping to a file needs no file access for its thumbnail key.
    pub fn seed_stats<'a>(&mut self, stats: impl IntoIterator<Item = (&'a Path, u64, Option<std::time::SystemTime>)>) {
        for (p, size, mtime) in stats {
            self.stat_cache.map.insert(p.to_path_buf(), (size, mtime));
        }
    }

    /// Drop cached file stats after the file changed on disk.
    pub fn forget_stat(&mut self, path: &Path) {
        self.stat_cache.remove(path);
    }

    pub fn current(&self) -> Option<&PathBuf> {
        self.list.get(self.index)
    }

    /// The next inspect view (Shift+O); the gain map views are skipped for a
    /// file known to have no gain map.
    pub fn cycle_inspect(&mut self) {
        let skip = self.current().is_some_and(|p| self.inspect_cache.lacks_gain_map(p));
        self.inspect = self.inspect.next_for(!skip);
    }

    pub fn open(&mut self, list: Vec<PathBuf>, index: usize, fit: FitMode) {
        self.list = list;
        self.index = index.min(self.list.len().saturating_sub(1));
        self.reset_view(fit);
        self.edit = None;
        self.tool = None;
        self.crop = None;
    }

    pub fn reset_view(&mut self, fit: FitMode) {
        self.auto_fit = Some(fit);
        self.zoom_target = None;
    }

    pub fn is_dirty(&self) -> bool {
        self.edit.as_ref().map(|e| e.is_dirty()).unwrap_or(false)
    }

    pub fn has_tool(&self) -> bool {
        self.tool.is_some() || self.crop.is_some()
    }

    /// An open tool or crop holds changes that are not applied yet.
    pub fn tool_has_work(&self) -> bool {
        self.tool.as_ref().is_some_and(|t| t.touched) || self.crop.as_ref().is_some_and(|c| c.touched())
    }

    /// Anything leaving this image would lose: unsaved edits or unapplied tool work.
    /// Drop the on-screen image's GPU tiles and mip pyramid when it is larger
    /// than `max_bytes` (RGBA), so leaving the viewer frees huge photos.
    pub fn release_gpu_over(&mut self, max_bytes: u64) {
        if self.gpu.as_ref().is_some_and(|(_, _, g)| g.width as u64 * g.height as u64 * 4 > max_bytes) {
            self.gpu = None;
            self.gpu_build = None;
        }
        // The neighbours' decoded images are released too.
        self.gpu_spare.clear();
    }

    /// The title of the open tool (or "Crop") when it holds unapplied work.
    pub fn tool_work_title(&self) -> Option<String> {
        match (&self.tool, &self.crop) {
            (Some(t), _) if t.touched => Some(t.tool.title()),
            (_, Some(c)) if c.touched() => Some("Crop".to_string()),
            _ => None,
        }
    }

    pub fn has_unsaved_work(&self) -> bool {
        self.is_dirty() || self.tool_has_work()
    }

    /// Close the open tool or crop without applying it.
    pub fn close_tool(&mut self) {
        self.tool = None;
        self.crop = None;
    }

    /// Ask before leaving the viewer (unsaved edits or unapplied tool work).
    pub fn confirm_close(&mut self) {
        self.ask(Pending::Close);
    }

    fn ask(&mut self, what: Pending) {
        self.pending = Some(what);
        self.confirm_discard = true;
    }

    /// Undo inside the open edit tool (strokes, points). False when nothing changed.
    pub fn tool_undo(&mut self) -> bool {
        let Some(t) = &mut self.tool else { return false };
        let changed = t.tool.undo();
        if changed {
            t.version += 1;
            t.touched = true;
        }
        changed
    }

    pub fn tool_redo(&mut self) -> bool {
        let Some(t) = &mut self.tool else { return false };
        let changed = t.tool.redo();
        if changed {
            t.version += 1;
            t.touched = true;
        }
        changed
    }

    /// Navigate by `delta` images. Returns false if blocked by unsaved edits
    /// or unapplied tool work (the discard prompt asks first).
    pub fn step(&mut self, delta: isize, wrap: bool, fit: FitMode) -> bool {
        if self.list.is_empty() {
            return true;
        }
        if self.has_unsaved_work() {
            self.ask(Pending::Step(delta));
            return false;
        }
        if delta.abs() == 1 {
            self.step_dir = delta;
        }
        let n = self.list.len() as isize;
        let mut i = self.index as isize + delta;
        if wrap {
            i = i.rem_euclid(n);
        } else {
            i = i.clamp(0, (n - 1).max(0));
        }
        if i as usize != self.index {
            self.index = i as usize;
            self.refit_on_size = None;
            self.edit = None;
            self.tool = None;
            self.crop = None;
            self.after_index_change(fit);
        }
        true
    }

    /// Show image `index` (filmstrip, end of a slideshow); asks first like `step`.
    pub fn go_to(&mut self, index: usize, fit: FitMode) {
        if index >= self.list.len() || index == self.index {
            return;
        }
        if self.has_unsaved_work() {
            self.ask(Pending::Step(index as isize - self.index as isize));
            return;
        }
        self.index = index;
        self.edit = None;
        self.tool = None;
        self.crop = None;
        self.after_index_change(fit);
    }

    /// Remove `path` from the list (after delete/move) and keep a sensible index.
    pub fn remove_path(&mut self, path: &Path) {
        if let Some(pos) = self.list.iter().position(|p| p == path) {
            self.list.remove(pos);
            if self.index > pos || self.index >= self.list.len() {
                self.index = self.index.saturating_sub(1).min(self.list.len().saturating_sub(1));
            }
            self.edit = None;
            self.tool = None;
            self.crop = None;
            self.gpu = None;
            self.gpu_spare.clear();
            self.gpu_build = None;
            self.pending_lock = None;
            self.auto_fit = self.auto_fit.or(Some(FitMode::FitLarge));
        }
    }

    /// After Save as to `path`: show that file (added after the current
    /// image unless the list has it) with no edit session, as if just
    /// opened. The view stays: the saved copy has the edited image's size.
    pub fn show_saved_copy(&mut self, path: &Path) {
        self.index = match self.list.iter().position(|p| p == path) {
            Some(i) => i,
            None => {
                let at = (self.index + 1).min(self.list.len());
                self.list.insert(at, path.to_path_buf());
                at
            }
        };
        self.refit_on_size = None;
        self.edit = None;
        self.tool = None;
        self.crop = None;
    }

    pub fn replace_path(&mut self, from: &Path, to: &Path) {
        for p in self.list.iter_mut() {
            if p == from {
                *p = to.to_path_buf();
            }
        }
        if let Some(e) = &mut self.edit {
            if e.path == from {
                e.path = to.to_path_buf();
            }
        }
        self.gpu = None;
        self.gpu_spare.clear();
    }

    /// [`replace_path`](Self::replace_path) for many (from, to) pairs at
    /// once: one pass over the list, and names swapped between files stay right.
    pub fn replace_paths(&mut self, moves: &[(PathBuf, PathBuf)]) {
        if moves.is_empty() {
            return;
        }
        let to: std::collections::HashMap<&Path, &Path> = moves.iter().map(|(f, t)| (f.as_path(), t.as_path())).collect();
        for p in self.list.iter_mut() {
            if let Some(t) = to.get(p.as_path()) {
                *p = t.to_path_buf();
            }
        }
        if let Some(e) = &mut self.edit {
            if let Some(t) = to.get(e.path.as_path()) {
                e.path = t.to_path_buf();
            }
        }
        self.gpu = None;
        self.gpu_spare.clear();
    }

    /// The image currently displayed (edited version if any).
    pub fn current_image(&self, core: &Core) -> Option<Arc<RgbaImage>> {
        let path = self.current()?;
        if let Some(e) = &self.edit {
            if &e.path == path {
                return Some(e.current.clone());
            }
        }
        core.loader.get_ready(path).map(|l| l.decoded.image.clone())
    }

    pub fn loaded(&self, core: &Core) -> Option<Arc<LoadedImage>> {
        self.current().and_then(|p| core.loader.get_ready(p))
    }

    /// Start (or get) an edit session for the current image.
    pub fn ensure_edit(&mut self, core: &Core) -> Option<&mut EditSession> {
        let path = self.current()?.clone();
        if self.edit.as_ref().map(|e| e.path != path).unwrap_or(true) {
            let img = core.loader.get_ready(&path)?.decoded.image.clone();
            self.edit = Some(EditSession::new(path, img));
        }
        self.edit.as_mut()
    }

    pub fn apply_simple(&mut self, core: &Core, what: &str, f: impl FnOnce(&RgbaImage) -> RgbaImage) -> bool {
        let Some(sess) = self.ensure_edit(core) else { return false };
        let out = f(&sess.current);
        let resized = out.dimensions() != sess.current.dimensions();
        sess.push(out, what);
        // Same size (flip, auto enhance): keep the zoom and position.
        if resized {
            self.refit_on_size = Some((self.view_img, self.auto_fit.unwrap_or(FitMode::FitLarge)));
        }
        true
    }

    pub fn open_tool(&mut self, tool: Box<dyn EditTool>, core: &Core) {
        let Some(img) = self.current_image(core) else { return };
        if self.tool_has_work() {
            self.ask(Pending::OpenTool(tool));
            return;
        }
        self.crop = None;
        // Preview runs on a copy sized to the screen for interactivity. Resizing a
        // big photo takes a while, so it is prepared off the UI thread.
        let screen = core.ctx.content_rect().size() * core.ctx.pixels_per_point();
        let max = (screen.x.max(screen.y) as u32).clamp(800, 2400);
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ctx = core.ctx.clone();
        std::thread::spawn(move || {
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let image = if img.width().max(img.height()) > max { Arc::new(crate::imaging::resize_to_fit(&img, max, max)) } else { img.clone() };
                let scale = image.width() as f32 / img.width().max(1) as f32;
                let histogram = Histogram::compute(&image);
                ToolBase { image, scale, histogram }
            }));
            if let Ok(b) = res {
                let _ = tx.send(b);
            }
            ctx.request_repaint();
        });
        self.tool = Some(ActiveTool { tool, base: None, base_rx: Some(rx), version: 1, preview: None, preview_version: 0, rx: None, running: None, final_rx: None, show_original: false, error: None, touched: false, hints: Vec::new() });
    }

    pub fn start_crop(&mut self, core: &Core) {
        let Some(img) = self.current_image(core) else { return };
        if self.tool_has_work() {
            self.ask(Pending::StartCrop);
            return;
        }
        self.tool = None;
        let (w, h) = (img.width() as f32, img.height() as f32);
        let mut roi = RoiEditor::new((w, h), RoiOptions::crop()).with_rect([w * 0.1, h * 0.1, w * 0.9, h * 0.9]);
        let lossless = self.lossless_grid((w, h));
        if let Some(Ok(g)) = lossless.as_ref().filter(|_| core.settings.lossless_crop) {
            roi.set_snap(Some(g.snap()));
        }
        let initial = roi.rect().unwrap_or_default();
        self.crop = Some(CropState { roi, initial, lossless });
    }

    /// Lossless crop for the open file, shown at `size`: only an unedited
    /// JPEG whose blocks can be read (otherwise why not).
    fn lossless_grid(&self, (w, h): (f32, f32)) -> Option<Result<LosslessGrid, String>> {
        let path = self.current().filter(|p| crate::formats::is_jpeg_ext(&crate::formats::ext_of(p)))?;
        if self.is_dirty() {
            return None;
        }
        Some(lumen_core::jpeg_lossless::probe_file(path).map_err(|e| e.to_string()).map(|grid| {
            let (dw, dh) = grid.display_size();
            LosslessGrid { grid, scale: (w / dw.max(1) as f32, h / dh.max(1) as f32) }
        }))
    }

    /// Where a fitted picture goes. In a window the caption (top) and the bottom
    /// bar always show, so "fit" leaves room for them and the whole picture stays
    /// visible; full screen (bars hide) and small windows use the whole view.
    fn fit_area(&self, view: Rect, mode: FitMode) -> Rect {
        if self.is_fullscreen || view.height() < 360.0 || !matches!(mode, FitMode::FitLarge | FitMode::FitAlways) {
            return view;
        }
        Rect::from_min_max(view.min + Vec2::new(0.0, 40.0), view.max - Vec2::new(0.0, 62.0))
    }

    fn fit_zoom(&self, mode: FitMode, img: (u32, u32), view: Vec2, ppp: f32) -> f32 {
        let (w, h) = (img.0.max(1) as f32, img.1.max(1) as f32);
        let vw = view.x * ppp;
        let vh = view.y * ppp;
        let fit = (vw / w).min(vh / h);
        let z = match mode {
            FitMode::FitLarge => fit.min(1.0),
            FitMode::FitAlways => fit,
            FitMode::Fill => (vw / w).max(vh / h),
            FitMode::FitWidth => vw / w,
            FitMode::FitHeight => vh / h,
            FitMode::Actual => 1.0,
        };
        sane_zoom(z)
    }

    pub fn zoom_by(&mut self, factor: f32, anchor: Option<Pos2>) {
        let target = self.zoom_target.map(|t| t.0).unwrap_or(self.zoom);
        let new = (target * factor).clamp(0.01, 64.0);
        let a = anchor.unwrap_or(self.last_view_rect.center());
        self.auto_fit = None;
        self.zoom_target = Some((new, a));
    }

    /// Shows `r` (fractions 0..1 of the image: x0, y0, x1, y1) with some
    /// context around it (Analysis panel: a finding clicked in the list).
    pub fn zoom_to_region(&mut self, r: [f32; 4], ppp: f32) {
        let (w, h) = (self.view_img.0.max(1) as f32, self.view_img.1.max(1) as f32);
        let view = self.last_view_rect;
        let (rw, rh) = (((r[2] - r[0]) * w).max(16.0), ((r[3] - r[1]) * h).max(16.0));
        let z = (view.width() * ppp / rw).min(view.height() * ppp / rh) * 0.6;
        self.auto_fit = None;
        self.zoom_target = None;
        self.zoom = sane_zoom(z.min(8.0));
        self.center = Vec2::new((r[0] + r[2]) / 2.0 * w, (r[1] + r[3]) / 2.0 * h);
    }

    pub fn set_zoom(&mut self, z: f32, anchor: Option<Pos2>) {
        self.auto_fit = None;
        self.zoom_target = Some((z.clamp(0.01, 64.0), anchor.unwrap_or(self.last_view_rect.center())));
    }

    /// Requests loading of the current image and neighbours.
    pub fn request_loads(&mut self, core: &mut Core) {
        let Some(cur) = self.current().cloned() else { return };
        let screen = core.ctx.content_rect().size() * core.ctx.pixels_per_point();
        // A video plays through its own decoder; the images next to it still preload.
        if !crate::video::is_video_path(&cur) {
            let side = preview_side(core.meta.get(&cur).and_then(|m| m.dims), screen);
            core.loader.request(&cur, 0, Some(side));
        }
        let mut keep = self.preload_set(&core.loader, core.settings.preload_neighbors);
        // A preloaded neighbour that turned out huge is dropped again and not
        // preloaded any more (it is decoded when the user moves to it).
        let limit = preload_limit(core.loader.budget_bytes);
        let mut dropped = false;
        for p in keep.iter().skip(1) {
            if core.loader.bytes_of(p).is_some_and(|b| b > limit) {
                self.no_preload.insert(p.clone());
                core.loader.invalidate(p);
                dropped = true;
            }
        }
        if dropped {
            keep = self.preload_set(&core.loader, core.settings.preload_neighbors);
        }
        for (pr, p) in keep.iter().enumerate().skip(1) {
            core.loader.request(p, pr as u32, None);
        }
        core.loader.retain_queued(&keep);
        self.keep = keep;
    }

    /// The paths the viewer wants cached, most important first: the current
    /// image, then neighbours in the direction of travel (three ahead, then
    /// one behind) as long as the estimated total fits the loader's memory
    /// budget. Unknown neighbour sizes are estimated from the current image.
    fn preload_set(&self, loader: &crate::loader::Loader, preload: bool) -> Vec<PathBuf> {
        let Some(cur) = self.current().cloned() else { return Vec::new() };
        let mut keep = vec![cur.clone()];
        if !preload {
            return keep;
        }
        let estimate = loader.bytes_of(&cur);
        let mut total = estimate.unwrap_or(0);
        let d = self.step_dir;
        for d in [d, 2 * d, 3 * d, -d] {
            let i = self.index as isize + d;
            if i < 0 || i as usize >= self.list.len() {
                continue;
            }
            let p = &self.list[i as usize];
            if !crate::formats::is_image_path(p) || keep.contains(p) || self.no_preload.contains(p) {
                continue;
            }
            if loader.bytes_of(p).is_some_and(|b| b > preload_limit(loader.budget_bytes)) {
                continue; // a decoded neighbour too big to keep preloaded
            }
            let Some(b) = loader.bytes_of(p).or(estimate) else {
                // Current size unknown yet: preload only the next image.
                if keep.len() == 1 {
                    keep.push(p.clone());
                }
                continue;
            };
            if total.saturating_add(b) > loader.budget_bytes {
                break;
            }
            total += b;
            keep.push(p.clone());
        }
        keep
    }

    /// Paths the loader must not evict for the memory budget: the image on
    /// screen and the neighbours being preloaded for it.
    pub fn protected_paths(&self) -> Vec<PathBuf> {
        match self.current() {
            Some(cur) if self.keep.first() == Some(cur) => self.keep.clone(),
            cur => cur.cloned().into_iter().collect(),
        }
    }

    // ------------------------------------------------------------------ UI

    pub fn ui(&mut self, ui: &mut Ui, core: &mut Core, fullscreen: bool) -> Vec<ViewerEvent> {
        let mut ev = Vec::new();
        self.is_fullscreen = fullscreen;
        self.request_loads(core);
        let p = core.pal;
        let full = ui.max_rect();
        let bgc = core.settings.viewer_background;
        ui.painter().rect_filled(full, 0.0, Color32::from_rgb(bgc[0], bgc[1], bgc[2]));

        // Info panel on the right: at most 40% of the window, like the Analysis
        // panel; a window narrower than INFO_MIN_WINDOW hides it until it grows.
        let window_w = ui.ctx().content_rect().width();
        self.info_narrow = window_w < INFO_MIN_WINDOW;
        if !self.info_narrow {
            self.info_forced = false;
        }
        if self.info_visible() {
            let (min, max) = info_panel_range(window_w);
            egui::Panel::right("viewer-info")
                .resizable(true)
                .default_size(safe_clamp(320.0, min, max))
                .size_range(min..=max)
                .frame(egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::same(12)))
                .show(ui, |ui| self.info_panel(ui, core, &mut ev));
        }
        let tool_frame = egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::same(theme::space::PANEL));
        if self.tool.is_some() {
            egui::Panel::right("viewer-tool").resizable(false).exact_size(TOOL_PANEL_W).frame(tool_frame).show(ui, |ui| self.tool_panel(ui, core, &mut ev));
        }
        if self.crop.is_some() {
            egui::Panel::right("viewer-crop").resizable(false).exact_size(TOOL_PANEL_W).frame(tool_frame).show(ui, |ui| self.crop_panel(ui, core, &mut ev));
        }
        if self.show_filmstrip {
            // 64 pt cells with 10 pt above and below.
            egui::Panel::bottom("viewer-filmstrip")
                .resizable(false)
                .exact_size(FILM_CELL_H + 20.0)
                .frame(egui::Frame::NONE.fill(p.panel).inner_margin(egui::Margin::symmetric(8, 10)))
                .show(ui, |ui| self.filmstrip(ui, core));
        }
        self.text_was_focused = ui.ctx().text_edit_focused();

        let view = ui.available_rect_before_wrap();
        self.last_view_rect = view;
        let resp = ui.allocate_rect(view, Sense::click_and_drag());
        let ppp = ui.ctx().pixels_per_point();

        if ui.input(|i| i.pointer.delta() != Vec2::ZERO || !i.events.is_empty()) {
            self.last_activity = Instant::now();
        }

        // A video plays here; moving to another file stops it and frees its decoder.
        let video_path = self.current().filter(|p| crate::video::is_video_path(p)).cloned();
        let is_video = video_path.is_some();
        self.video.show(video_path.as_deref(), ui.ctx(), &core.settings.video);
        if is_video {
            let minimized = ui.input(|i| i.viewport().minimized == Some(true));
            self.video.tick(ui.ctx(), minimized, &core.settings.video);
        }

        let Some(path) = self.current().cloned() else {
            ui.painter().text(view.center(), Align2::CENTER_CENTER, "No images", FontId::proportional(16.0), p.muted);
            let hint = format!("Open a file ({}) or a folder ({}), or drop images here", Command::OpenFile.shortcut(), Command::OpenFolder.shortcut());
            ui.painter().text(view.center() + Vec2::new(0.0, 24.0), Align2::CENTER_TOP, hint, FontId::proportional(12.5), p.faint);
            return ev;
        };

        // ---- Pick what to show
        let mut size: Option<(u32, u32)> = None;
        let mut has_alpha = false;
        let edit_img = self.edit.as_ref().filter(|e| e.path == path && !is_video).map(|e| (e.version, e.current.clone()));
        let state_ready = if is_video { None } else { core.loader.get_ready(&path) };
        // Receive an edited image's pyramid built in the background.
        if let Some((bp, key, rx)) = &self.gpu_build {
            match rx.try_recv() {
                Ok(pyr) => {
                    if bp == &path {
                        let name = format!("{}-edit{:?}", path.display(), key);
                        self.gpu = Some((path.clone(), *key, GpuImage::new(ui.ctx(), &name, pyr)));
                    }
                    self.gpu_build = None;
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => self.gpu_build = None,
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        if let Some((ver, img)) = &edit_img {
            let key = GpuKey::Edit(*ver);
            let have = matches!(&self.gpu, Some((gp, gk, _)) if gp == &path && *gk == key);
            let building = matches!(&self.gpu_build, Some((bp, bk, _)) if bp == &path && *bk == key);
            if !have && !building {
                if img.width() as u64 * img.height() as u64 <= 4_000_000 {
                    // Small enough to do right away without a visible hitch.
                    let pyr = render::build_pyramid(img.clone());
                    self.gpu = Some((path.clone(), key, GpuImage::new(ui.ctx(), &format!("{}-edit{ver}", path.display()), pyr)));
                } else {
                    // Keep showing the previous image while the pyramid is built.
                    let (tx, rx) = crossbeam_channel::bounded(1);
                    let img = img.clone();
                    let ctx = ui.ctx().clone();
                    std::thread::spawn(move || {
                        let _ = tx.send(render::build_pyramid(img));
                        ctx.request_repaint();
                    });
                    self.gpu_build = Some((path.clone(), key, rx));
                }
            }
            has_alpha = state_ready.as_ref().map(|l| l.decoded.has_alpha).unwrap_or(false);
        } else if let Some(loaded) = &state_ready {
            let key = GpuKey::decoded(loaded);
            if !matches!(&self.gpu, Some((gp, gk, _)) if gp == &path && *gk == key) {
                // A copy kept from before or pre-warmed is already on the GPU.
                let img = match self.gpu_spare.iter().position(|s| s.path == path && s.key == key) {
                    Some(i) => self.gpu_spare.remove(i).img,
                    None => GpuImage::new(ui.ctx(), &path.display().to_string(), loaded.pyramid.clone()),
                };
                if let Some((op, ok, og)) = self.gpu.replace((path.clone(), key, img)) {
                    // Edited versions are not kept: stepping away discards the edit.
                    if op != path && matches!(ok, GpuKey::Decoded(_)) {
                        self.gpu_spare.insert(0, SpareGpu { path: op, key: ok, img: og, warm: false });
                    }
                }
                self.anim = None;
            }
            has_alpha = loaded.decoded.has_alpha;
        }
        self.trim_spare_gpu(core);
        // Size of what is actually on the GPU (the previous edit stays visible,
        // with its own size, while a new pyramid is built).
        if edit_img.is_some() || state_ready.is_some() {
            if let Some((gp, _, g)) = &self.gpu {
                if gp == &path {
                    size = Some((g.width, g.height));
                }
            }
        } else if is_video {
            // Known as soon as the file is open; the poster shows until the first frame.
            size = self.video.size();
        }
        // Locked zoom ratio: apply the previous image's zoom and position once
        // the new image's size is known.
        if let Some(sz) = size {
            if let Some((z, norm)) = self.pending_lock.take() {
                self.auto_fit = None;
                self.zoom_target = None;
                self.zoom = z;
                self.center = locked_center(norm, sz);
            }
            if let Some((old, mode)) = self.refit_on_size {
                if sz != old {
                    self.refit_on_size = None;
                    self.pending_lock = None;
                    self.zoom_target = None;
                    self.auto_fit = Some(mode);
                }
            }
            self.view_img = sz;
        }

        // Tool preview replaces the displayed image (same aspect unless the tool resizes).
        let mut tool_preview_size = None;
        if let Some(t) = &self.tool {
            if t.preview.is_some() && !t.show_original {
                tool_preview_size = t.preview.as_ref().map(|g| (g.width, g.height));
            }
        }

        // ---- Zoom / pan maths
        if let Some(sz) = size {
            let disp = match (tool_preview_size, &self.tool) {
                (Some(ps), Some(t)) if t.tool.changes_size() => ((ps.0 as f32 / t.scale()) as u32, (ps.1 as f32 / t.scale()) as u32),
                _ => sz,
            };
            self.update_zoom(ui, &resp, view, disp, ppp, core, &mut ev);
            let draw_w = disp.0 as f32 * self.zoom / ppp;
            let draw_h = disp.1 as f32 * self.zoom / ppp;
            let mut min = view.center() - Vec2::new(self.center.x * self.zoom / ppp, self.center.y * self.zoom / ppp);
            // Snap to the physical pixel grid for crisp 1:1 display.
            min.x = (min.x * ppp).round() / ppp;
            min.y = (min.y * ppp).round() / ppp;
            let dest = Rect::from_min_size(min, Vec2::new(draw_w, draw_h));
            crate::analysis_ui::canvas::publish(ui.ctx(), crate::analysis_ui::canvas::Slot::A, dest, disp, view);
            let painter = ui.painter().with_clip_rect(view);
            let nearest = core.settings.sharp_pixels().applies(false) && self.zoom >= 1.0;
            // A video or an edit tool's preview paints instead of the image (no crossfade).
            let tool_draws = self.tool.as_ref().is_some_and(|t| !t.show_original && t.preview.is_some());
            let alpha = if is_video || tool_draws {
                self.fade = None;
                self.drawn = None;
                1.0
            } else {
                self.begin_fade(ui, core, &painter, view, &path, Some(true))
            };
            // The incoming picture (and its checkerboard) fade in over the outgoing one.
            let mut faded = painter.clone();
            faded.multiply_opacity(alpha);
            if has_alpha && core.settings.checkerboard_alpha {
                render::paint_checkerboard(&faded, dest.intersect(view), 10.0, p.dark);
            }
            let mut drawn = false;
            if is_video {
                if let Some((title, why)) = self.video.unavailable() {
                    // The decoder failed while playing.
                    self.video_card(ui, &p, view, &path, title, &why);
                } else if !self.video.paint(ui.ctx(), &painter, dest, self.zoom, nearest) {
                    // The poster (the thumbnail) until the first frame is decoded.
                    let key = self.thumb_key(&path);
                    if let Thumb::Ready(t) = core.thumbs.get(&key) {
                        let mut mesh = egui::Mesh::with_texture(t.tex.id());
                        mesh.add_rect_with_uv(dest, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                        painter.add(egui::Shape::mesh(mesh));
                    }
                    if self.spinner_due(ui.ctx(), &path) {
                        let r = Rect::from_center_size(dest.intersect(view).center(), Vec2::splat(28.0));
                        egui::Spinner::new().size(28.0).paint_at(ui, r);
                    }
                }
                // A click on the picture plays or pauses it (not one between
                // the toolbar's buttons).
                let on_picture = resp.interact_pointer_pos().is_some_and(|q| dest.contains(q) && q.y < view.max.y - 60.0);
                if resp.clicked() && on_picture && !self.has_tool() {
                    self.video.toggle_play();
                }
                drawn = true;
            }
            if let Some(t) = &mut self.tool {
                let ts = t.scale();
                if !t.show_original {
                    if let Some(g) = &mut t.preview {
                        g.paint(ui.ctx(), &painter, dest, view, self.zoom * ts, nearest, Color32::WHITE);
                        drawn = true;
                    }
                }
            }
            if !drawn {
                let pass = ui.ctx().cumulative_pass_nr();
                self.loading_since = None;
                self.drawn = None;
                if let Some(frames) = state_ready.as_ref().and_then(|l| l.decoded.frames.clone()).filter(|_| edit_img.is_none()) {
                    let shown = self.paint_animation(ui, &faded, &path, &frames, dest);
                    self.drawn = shown.map(|(tex, rect)| Drawn { path: path.clone(), full: true, src: FadeSrc::Tex(tex), rect, zoom: self.zoom, nearest, pass });
                } else if let Some((gp, key, g)) = &mut self.gpu {
                    let pending = g.paint(ui.ctx(), &faded, dest, view, self.zoom, nearest, Color32::WHITE);
                    self.drawn = Some(Drawn { path: gp.clone(), full: true, src: FadeSrc::Gpu(*key), rect: dest, zoom: self.zoom, nearest, pass });
                    // Nothing left to upload for the image on screen: get the
                    // next one ready so it is sharp on its first frame (after a
                    // crossfade, which may still need the outgoing spare copy).
                    if !pending && self.fade.is_none() && self.zoom_target.is_none() && !self.has_tool() && self.gpu_build.is_none() {
                        self.prewarm_neighbour(ui, core, view, ppp);
                    }
                }
            }
            // Inspect view over the image (not while an edit tool previews).
            if self.inspect != super::inspect_view::InspectMode::Off && self.tool.is_none() {
                if let (Some(path), Some(l)) = (self.current().cloned(), self.loaded(core)) {
                    let img = l.decoded.image.clone();
                    let gain_view = self.inspect.is_gain();
                    if gain_view {
                        self.inspect_cache.paint_gain(ui, &path, &img, self.inspect, self.hdr_headroom, dest, view);
                    } else {
                        self.inspect_cache.paint(ui, &path, &img, self.inspect, dest, view);
                    }
                    // Also tells the Shift+O cycle whether this file has a gain map.
                    let gain = self.inspect_cache.gain_info(ui.ctx(), &path);
                    let label = format!("{}  {}", I::EYE, self.inspect.label());
                    let r = theme::osd::chip(&painter, view.min + Vec2::new(12.0, 46.0), Align2::LEFT_TOP, label, FontId::proportional(12.0));
                    if gain_view {
                        let at = Pos2::new(r.min.x, r.max.y + 8.0);
                        let id = ui.scope_id().with("viewer-gain-legend");
                        super::inspect_view::gain_legend(ui, id, at, view.width() - 24.0, &gain, self.inspect, &mut self.hdr_headroom);
                    }
                }
            }
            // Edit-tool canvas hook (interactive tools: draw board, retouch,
            // regions): overlays + pointer input in image coordinates.
            if let Some(t) = &mut self.tool {
                if t.tool.wants_canvas() && !t.tool.changes_size() {
                    let cx = crate::edit::CanvasCtx {
                        palette: &p,
                        image_size: sz,
                        dest,
                        view,
                        preview: t.base.as_ref().map(|b| &*b.image),
                        preview_scale: t.scale(),
                        preview_current: t.preview_version >= t.version,
                        interactive: !ui.input(|i| i.key_down(Key::Space)),
                    };
                    if t.tool.canvas(&cx, &painter, &resp) {
                        t.version += 1;
                        t.touched = true;
                        ui.ctx().request_repaint();
                    }
                }
            }
            if self.crop.is_some() {
                self.crop_overlay(ui, &painter, dest, sz, &resp);
            }
            if (self.magnifier_active || self.magnifier_locked) && self.crop.is_none() && !is_video {
                self.paint_magnifier(ui, core, dest, sz, view);
            }
            if self.show_pixel && self.crop.is_none() && !is_video {
                self.paint_pixel_values(ui, core, dest, view);
            }
        } else if let Some((title, why)) = is_video.then(|| self.video.unavailable()).flatten() {
            self.fade = None;
            self.drawn = None;
            self.video_card(ui, &p, view, &path, title, &why);
            self.nav_input(ui, &resp, core, &mut ev, false);
        } else {
            // Not decoded yet (or failed): show the cached thumbnail / quick preview.
            match core.loader.state(&path) {
                Some(LoadState::Failed(err)) => {
                    let err = err.clone();
                    self.fade = None;
                    self.drawn = None;
                    ui.painter().text(view.center() - Vec2::new(0.0, 28.0), Align2::CENTER_CENTER, I::IMAGE_BROKEN, FontId::proportional(42.0), p.faint);
                    ui.painter().text(view.center() + Vec2::new(0.0, 12.0), Align2::CENTER_CENTER, file_name(&path), FontId::proportional(14.0), p.text);
                    let galley = ui.painter().layout(err, FontId::proportional(12.5), p.muted, (view.width() - 80.0).min(620.0));
                    let pos = view.center() + Vec2::new(-galley.size().x / 2.0, 34.0);
                    ui.painter().galley(pos, galley, p.muted);
                }
                _ => {
                    let mut shown = false;
                    if let Some(LoadState::Preview(img)) = core.loader.state(&path) {
                        if !matches!(&self.preview_tex, Some((pp, _)) if pp == &path) {
                            // Mipmapped: the quick preview is often drawn well below its size.
                            let tex = ui.ctx().load_texture(format!("preview:{}", path.display()), img.clone(), render::tex_options(false));
                            self.preview_tex = Some((path.clone(), tex));
                        }
                    }
                    let key = self.thumb_key(&path);
                    let tex = self.preview_tex.as_ref().filter(|(pp, _)| pp == &path).map(|(_, t)| t.clone()).or_else(|| {
                        match core.thumbs.get(&key) {
                            Thumb::Ready(t) => Some(t.tex.clone()),
                            _ => None,
                        }
                    });
                    if let Some(tex) = tex {
                        let ts = tex.size_vec2();
                        let dims = core.meta.get(&path).and_then(|m| m.dims);
                        let target = match dims {
                            Some((w, h)) => {
                                let mode = self.auto_fit.unwrap_or(FitMode::FitLarge);
                                let z = self.fit_zoom(mode, (w, h), self.fit_area(view, mode).size(), ppp);
                                Vec2::new(w as f32, h as f32) * z / ppp
                            }
                            None => {
                                let s = (view.width() / ts.x).min(view.height() / ts.y);
                                ts * s
                            }
                        };
                        let r = Rect::from_center_size(self.fit_area(view, self.auto_fit.unwrap_or(FitMode::FitLarge)).center(), target);
                        let painter = ui.painter().clone();
                        let alpha = self.begin_fade(ui, core, &painter, view, &path, Some(false));
                        let mut faded = painter;
                        faded.multiply_opacity(alpha);
                        paint_tex(&faded, tex.id(), r);
                        let pass = ui.ctx().cumulative_pass_nr();
                        self.drawn = Some(Drawn { path: path.clone(), full: false, src: FadeSrc::Tex(tex), rect: r, zoom: self.zoom, nearest: false, pass });
                        shown = true;
                    } else {
                        // Nothing to show yet: the outgoing picture still fades out.
                        let painter = ui.painter().clone();
                        self.begin_fade(ui, core, &painter, view, &path, None);
                        self.drawn = None;
                    }
                    if self.spinner_due(ui.ctx(), &path) {
                        let spinner_at = if shown { Rect::from_center_size(view.right_bottom() - Vec2::new(30.0, 30.0), Vec2::splat(20.0)) } else { Rect::from_center_size(view.center(), Vec2::splat(28.0)) };
                        egui::Spinner::new().size(spinner_at.width()).paint_at(ui, spinner_at);
                    }
                }
            }
            // Still allow navigation while loading.
            self.nav_input(ui, &resp, core, &mut ev, false);
        }

        // ---- Overlays
        // The caption sits top-left: hide it while a top/left pop-out panel covers that corner.
        let caption_covered = matches!(self.edge.open, Some(Edge::Top) | Some(Edge::Left));
        let caption_on = (core.settings.fullscreen_caption || !fullscreen) && !caption_covered;
        let caption_t = overlay_fade(ui, "viewer-caption-fade", caption_on);
        if caption_t > 0.0 {
            let exif = if !is_video && core.settings.caption_exif.applies(fullscreen) { self.caption_exif_line(ui.ctx(), &path, &core.settings.caption_fields) } else { None };
            // Fades in and out, sliding up as it goes.
            let opacity = ui.opacity();
            ui.multiply_opacity(caption_t);
            self.overlay_caption(ui, core, view.translate(Vec2::new(0.0, -(1.0 - caption_t) * OVERLAY_SLIDE)), size, &path, exif);
            ui.set_opacity(opacity);
        }
        if self.show_histogram {
            self.histogram_overlay(ui, core, view, &path);
        }
        let edge_open = self.edge_panels_ui(ui, core, view, &mut ev);
        let idle = self.last_activity.elapsed() > Duration::from_millis(2200);
        let hover = ui.input(|i| i.pointer.hover_pos()).filter(|pos| view.contains(*pos));
        let near_bottom = hover.is_some_and(|pos| pos.y > view.max.y - 90.0);
        let popup = egui::Popup::is_any_open(ui.ctx());
        // Windowed, the bar always shows (FastStone users work from it); full
        // screen it hides after a moment, but never while one of its menus is open.
        let bar_shown = !idle || near_bottom || !fullscreen || popup;
        // It fades and slides down out of the way; the pointer hides once it is gone.
        let bar_t = overlay_fade(ui, "viewer-bar-fade", bar_shown);
        if bar_t > 0.0 {
            let opacity = ui.opacity();
            ui.multiply_opacity(bar_t);
            self.bottom_bar(ui, core, view.translate(Vec2::new(0.0, (1.0 - bar_t) * OVERLAY_SLIDE)), size.is_some(), &mut ev);
            ui.set_opacity(opacity);
        } else if fullscreen && self.crop.is_none() && self.tool.is_none() && !edge_open {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        // A video's transport bar sits above the toolbar and hides with the
        // mouse while it plays (paused, it stays).
        if is_video && size.is_some() {
            let near = hover.is_some_and(|pos| pos.y > view.max.y - 64.0 - crate::video::inline::BAR_H - 40.0);
            let want = !idle || near || popup || !self.video.playing() || self.video.scrubbing();
            let t = overlay_fade(ui, "viewer-transport-fade", want);
            if t > 0.0 {
                // Follows the toolbar down as it hides.
                let bottom = view.max.y - 12.0 - 52.0 * bar_t + (1.0 - t) * OVERLAY_SLIDE;
                let opacity = ui.opacity();
                ui.multiply_opacity(t);
                let cmd = self.video.transport(ui, &p, &mut core.settings.video, view, bottom);
                ui.set_opacity(opacity);
                if let Some(c) = cmd {
                    ev.push(ViewerEvent::Command(c));
                }
            }
        }
        // After the bar, so it keeps clear of it (videos have their own
        // transport bar there instead).
        if !is_video {
            self.zoom_navigator(ui, core, view);
        }
        if !idle {
            ui.ctx().request_repaint_after(Duration::from_millis(2300));
        }
        if self.confirm_discard {
            self.discard_dialog(ui.ctx(), core, &mut ev);
        }
        ev
    }

    /// Drop spare GPU copies the viewer no longer wants: neighbours the loader
    /// does not keep (their decoded pyramids are released), stale versions,
    /// and the least recent ones over the count and memory caps.
    fn trim_spare_gpu(&mut self, core: &Core) {
        let keep = &self.keep;
        // The picture fading out (or about to) stays for the crossfade.
        let fading: Vec<(&Path, GpuKey)> = self
            .drawn
            .iter()
            .chain(self.fade.as_ref().map(|f| &f.from))
            .filter_map(|d| match d.src {
                FadeSrc::Gpu(k) => Some((d.path.as_path(), k)),
                FadeSrc::Tex(_) => None,
            })
            .collect();
        self.gpu_spare.retain(|s| fading.contains(&(s.path.as_path(), s.key)) || keep.contains(&s.path) && core.loader.get_ready(&s.path).is_some_and(|l| GpuKey::decoded(&l) == s.key));
        self.gpu_spare.truncate(GPU_SPARES);
        let mut total = 0u64;
        self.gpu_spare.retain(|s| {
            total += s.img.resident_bytes();
            total <= GPU_SPARE_BYTES
        });
    }

    /// Before painting `path` (`full`: the full image or the preview; None:
    /// nothing to paint yet): start a crossfade if last pass showed another
    /// file or its preview, paint the outgoing picture, and return the
    /// opacity of the incoming one. Off with Animated zoom.
    fn begin_fade(&mut self, ui: &Ui, core: &Core, painter: &egui::Painter, view: Rect, path: &Path, full: Option<bool>) -> f32 {
        if !core.settings.animate_zoom {
            self.fade = None;
            return 1.0;
        }
        let pass = ui.ctx().cumulative_pass_nr();
        if let Some(d) = &self.drawn {
            // Painted last pass (not before a slideshow or another mode).
            let recent = d.pass + 1 >= pass;
            let changed = full.is_none_or(|f| fade_wanted(&d.path, d.full, path, f));
            if recent && changed {
                self.fade = Some(Fade { from: d.clone(), start: Instant::now() });
            }
        }
        let Some(f) = &self.fade else { return 1.0 };
        let secs = f.start.elapsed().as_secs_f32();
        if secs >= FADE_SECS {
            self.fade = None;
            return 1.0;
        }
        let a = fade_alpha(secs);
        let from = f.from.clone();
        // The full image fades in over its own preview; another file's
        // picture fades out under the new one.
        let mut out = painter.clone();
        out.multiply_opacity(if from.path == path && full == Some(true) { 1.0 } else { 1.0 - a });
        match &from.src {
            FadeSrc::Tex(t) => paint_tex(&out, t.id(), from.rect),
            FadeSrc::Gpu(key) => {
                if let Some(s) = self.gpu_spare.iter_mut().find(|s| s.path == from.path && s.key == *key) {
                    s.img.paint(ui.ctx(), &out, from.rect, view, from.zoom, from.nearest, Color32::WHITE);
                }
            }
        }
        ui.ctx().request_repaint();
        a
    }

    /// Whether `path` has been loading long enough to show a spinner (quick
    /// loads never flash one).
    fn spinner_due(&mut self, ctx: &egui::Context, path: &Path) -> bool {
        let since = match &self.loading_since {
            Some((p, t)) if p == path => *t,
            _ => {
                let t = Instant::now();
                self.loading_since = Some((path.to_path_buf(), t));
                t
            }
        };
        let waited = since.elapsed();
        if waited < SPINNER_DELAY {
            ctx.request_repaint_after(SPINNER_DELAY - waited);
        }
        waited >= SPINNER_DELAY
    }

    /// On an idle frame, upload the tiles of the next image in the direction
    /// of travel (then the previous one) for the view it will open with,
    /// through a painter that draws nothing (as the slideshow does). One
    /// neighbour per frame, a few tiles at a time.
    fn prewarm_neighbour(&mut self, ui: &Ui, core: &Core, view: Rect, ppp: f32) {
        if !view.is_positive() {
            return;
        }
        let n = self.list.len() as isize;
        let wrap = core.settings.loop_navigation;
        for d in [self.step_dir, -self.step_dir] {
            let mut i = self.index as isize + d;
            if wrap && n > 0 {
                i = i.rem_euclid(n);
            }
            if i < 0 || i >= n || i as usize == self.index {
                continue;
            }
            let path = self.list[i as usize].clone();
            if !self.keep.contains(&path) {
                continue;
            }
            // Animations draw their frames instead of the pyramid.
            let Some(loaded) = core.loader.get_ready(&path).filter(|l| l.decoded.frames.is_none()) else { continue };
            let key = GpuKey::decoded(&loaded);
            let at = match self.gpu_spare.iter().position(|s| s.path == path && s.key == key) {
                Some(at) => at,
                None => {
                    if self.gpu_spare.len() >= GPU_SPARES {
                        // Make room: the least recent copy goes.
                        self.gpu_spare.pop();
                    }
                    let img = GpuImage::new(ui.ctx(), &path.display().to_string(), loaded.pyramid.clone());
                    self.gpu_spare.insert(0, SpareGpu { path, key, img, warm: false });
                    0
                }
            };
            if self.gpu_spare[at].warm {
                continue;
            }
            let img = (self.gpu_spare[at].img.width, self.gpu_spare[at].img.height);
            let (w, h) = (img.0.max(1) as f32, img.1.max(1) as f32);
            // The view it will open with: the locked zoom and position, or the fit.
            let (zoom, center) = if self.lock_zoom && self.auto_fit.is_none() && self.view_img.0 > 0 && self.view_img.1 > 0 {
                let norm = Vec2::new(self.center.x / self.view_img.0 as f32, self.center.y / self.view_img.1 as f32);
                (sane_zoom(self.zoom), locked_center(norm, img))
            } else {
                let mode = core.settings.fit_mode;
                (self.fit_zoom(mode, img, self.fit_area(view, mode).size(), ppp), Vec2::new(w / 2.0, h / 2.0))
            };
            let min = view.center() - center * zoom / ppp;
            let dest = Rect::from_min_size(min, Vec2::new(w, h) * zoom / ppp);
            let nearest = core.settings.sharp_pixels().applies(false) && zoom >= 1.0;
            let hidden = ui.painter().with_clip_rect(Rect::NOTHING);
            let s = &mut self.gpu_spare[at];
            let pending = s.img.paint(ui.ctx(), &hidden, dest, view, zoom, nearest, Color32::TRANSPARENT);
            s.warm = !pending;
            return;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_zoom(&mut self, ui: &mut Ui, resp: &egui::Response, view: Rect, img: (u32, u32), ppp: f32, core: &mut Core, ev: &mut Vec<ViewerEvent>) {
        if !view.is_positive() || img.0 == 0 || img.1 == 0 {
            return; // window minimized / collapsed: keep the old view
        }
        let (w, h) = (img.0 as f32, img.1 as f32);
        self.zoom = sane_zoom(self.zoom);
        if let Some(mode) = self.auto_fit {
            self.zoom = self.fit_zoom(mode, img, self.fit_area(view, mode).size(), ppp);
            self.center = Vec2::new(w / 2.0, h / 2.0);
            if matches!(mode, FitMode::FitWidth) {
                self.center.y = (view.height() * ppp / self.zoom / 2.0).min(h / 2.0);
            }
            if matches!(mode, FitMode::FitHeight) {
                self.center.x = (view.width() * ppp / self.zoom / 2.0).min(w / 2.0);
            }
            self.zoom_target = None;
        }
        // Smooth zoom animation towards the target, anchored at a screen point.
        if let Some((target, anchor)) = self.zoom_target {
            let dt = ui.input(|i| i.stable_dt).min(0.05);
            let k = if core.settings.animate_zoom { 1.0 - (-dt * 22.0).exp() } else { 1.0 };
            let new = if (target / self.zoom - 1.0).abs() < 0.004 { target } else { self.zoom + (target - self.zoom) * k };
            let img_pt = self.center + (anchor - view.center()) * ppp / self.zoom;
            self.center = img_pt - (anchor - view.center()) * ppp / new;
            self.zoom = new;
            if new == target {
                self.zoom_target = None;
            } else {
                ui.ctx().request_repaint();
            }
        }
        let fits = w * self.zoom / ppp <= view.width() + 1.0 && h * self.zoom / ppp <= view.height() + 1.0;
        self.nav_input(ui, resp, core, ev, !fits);

        // Drag to pan (or press-and-hold magnifier when the whole image fits).
        let fits = w * self.zoom / ppp <= view.width() + 1.0 && h * self.zoom / ppp <= view.height() + 1.0;
        let primary_down = ui.input(|i| i.pointer.primary_down());
        if self.crop.is_none() && !self.tool_grabs_pointer(ui) {
            if resp.drag_started_by(egui::PointerButton::Primary) {
                self.drag_pan = !fits;
            }
            if resp.dragged_by(egui::PointerButton::Primary) && self.drag_pan {
                let d = resp.drag_delta();
                self.center -= d * ppp / self.zoom;
                self.auto_fit = None;
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if !fits && resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            self.magnifier_active = fits && primary_down && resp.is_pointer_button_down_on() && resp.dragged() && !self.drag_pan || (fits && primary_down && resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.press_start_time().map(|t| i.time - t > 0.18).unwrap_or(false)));
            if !primary_down {
                self.drag_pan = false;
            }
        }
        // Clamp so the image never drifts off-screen.
        let half_vw = view.width() * ppp / self.zoom / 2.0;
        let half_vh = view.height() * ppp / self.zoom / 2.0;
        self.center.x = if w <= half_vw * 2.0 { w / 2.0 } else { safe_clamp(self.center.x, half_vw, w - half_vw) };
        self.center.y = if h <= half_vh * 2.0 { h / 2.0 } else { safe_clamp(self.center.y, half_vh, h - half_vh) };
        // A fitted picture sits in the middle of the room left by the caption and the bar.
        if let Some(mode) = self.auto_fit {
            let area = self.fit_area(view, mode);
            if h <= half_vh * 2.0 {
                self.center.y += (view.center().y - area.center().y) * ppp / self.zoom;
            }
        }
    }

    /// Edit-tool canvas hook: an interactive tool owns primary clicks/drags
    /// (hold Space to pan instead).
    fn tool_grabs_pointer(&self, ui: &Ui) -> bool {
        self.tool.as_ref().is_some_and(|t| t.tool.wants_canvas()) && !ui.input(|i| i.key_down(Key::Space))
    }

    fn nav_input(&mut self, ui: &mut Ui, resp: &egui::Response, core: &mut Core, ev: &mut Vec<ViewerEvent>, can_pan: bool) {
        self.context_menu(resp, core, ev);
        if !resp.hovered() && !resp.contains_pointer() {
            return;
        }
        let (si, ctrl, now) = ui.input(|i| (scroll_input(i), i.modifiers.ctrl, i.time));
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let ppp = ui.ctx().pixels_per_point();
        // While a tool or crop is open the wheel always zooms (the panels say
        // so): stepping to another image would throw the tool's work away.
        let zoom_mode = core.settings.wheel_action == WheelAction::Zoom;
        let tool_open = self.has_tool();
        // Pinch: touch screens and gesture events. Ctrl+wheel (which is also how
        // Windows delivers touchpad pinches) is handled below, never both.
        if (si.pinch - 1.0).abs() > 1e-4 && si.pinch.is_finite() && si.pinch > 0.0 {
            self.zoom_by(si.pinch, pointer);
        }
        if si.touch_pan != Vec2::ZERO && can_pan {
            self.center -= si.touch_pan * ppp / self.zoom;
            self.auto_fit = None;
        }
        if si.wheel != 0.0 || si.precise != Vec2::ZERO {
            if si.any_precise && can_pan && !ctrl {
                // Two-finger touchpad scroll pans an image larger than the window.
                self.center -= si.precise * ppp / self.zoom;
                self.auto_fit = None;
            } else if tool_open || ctrl != zoom_mode {
                if si.wheel != 0.0 {
                    // Proportional zoom so precision touchpads feel smooth too.
                    let f = (1.0 + si.wheel.clamp(-200.0, 200.0) * 0.0045).max(0.2);
                    self.zoom_by(f, pointer);
                }
            } else {
                match self.wheel_nav.feed(si.wheel, si.any_precise, now) {
                    1 => ev.push(ViewerEvent::Command(Command::PrevImage)),
                    -1 => ev.push(ViewerEvent::Command(Command::NextImage)),
                    _ => {}
                }
            }
        }
        if resp.double_clicked() && !tool_open {
            ev.push(ViewerEvent::Close);
        }
        if resp.middle_clicked() {
            if self.auto_fit.is_some() {
                self.set_zoom(1.0, pointer);
            } else {
                self.auto_fit = Some(core.settings.fit_mode);
            }
        }
        // Back/forward mouse buttons navigate.
        if ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra1)) {
            ev.push(ViewerEvent::Command(Command::PrevImage));
        }
        if ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Extra2)) {
            ev.push(ViewerEvent::Command(Command::NextImage));
        }
    }

    /// The image's right-click menu. Shown whatever the pointer is over: once
    /// open, the menu covers the image, and egui closes a popup that is not
    /// shown every frame.
    fn context_menu(&mut self, resp: &egui::Response, core: &mut Core, ev: &mut Vec<ViewerEvent>) {
        let dirty = self.is_dirty();
        let (info, film, full) = (self.info_visible(), self.show_filmstrip, self.is_fullscreen);
        resp.context_menu(|ui| {
            ui.set_min_width(240.0);
            // 15 rows in five groups, about 480 pt tall: it fits a 1366 x 768
            // screen at 150%. The panels and modes share one View submenu. On a
            // shorter window it scrolls; otherwise it moves to fit, which a
            // scroll area would prevent (it would shrink to the room below the
            // pointer).
            let screen_h = ui.ctx().content_rect().height();
            let mut rows = |ui: &mut Ui| {
                // Opens the Analysis panel (never closes it, unlike Ctrl+Q).
                let analysis = Command::ToggleAnalysis;
                if widgets::menu_item(ui, analysis.icon(), "Analyze...", &analysis.shortcut()).clicked() {
                    core.analysis_request = Some(crate::analysis_ui::PanelRequest::Open);
                    ui.close();
                }
                ui.separator();
                menu_item(ui, Command::ZoomFit, ev);
                menu_item(ui, Command::ZoomActual, ev);
                widgets::submenu(ui, I::EYE, "View", |ui| {
                    ui.set_min_width(220.0);
                    menu_check(ui, Command::ToggleFullscreen, "Full screen", full, ev);
                    menu_check(ui, Command::ToggleInfo, "Info panel", info, ev);
                    menu_check(ui, Command::ToggleFilmstrip, "Filmstrip", film, ev);
                    ui.separator();
                    menu_item(ui, Command::Slideshow, ev);
                });
                ui.separator();
                widgets::submenu(ui, Command::RotateRight.icon(), "Rotate & flip", |ui| {
                    for c in Command::EDIT_GROUPS[0] {
                        menu_item(ui, *c, ev);
                    }
                });
                menu_item(ui, Command::Crop, ev);
                menu_item(ui, Command::Resize, ev);
                widgets::submenu(ui, I::SLIDERS_HORIZONTAL, "Edit", |ui| edit_menu(ui, ev));
                ui.separator();
                ui.add_enabled_ui(dirty, |ui| menu_item(ui, Command::Save, ev));
                menu_item(ui, Command::SaveAs, ev);
                menu_item(ui, Command::CopyImage, ev);
                menu_item(ui, Command::CopyImageText, ev);
                widgets::submenu(ui, I::EXPORT, "Share & export", |ui| {
                    for c in [Command::Share, Command::SetWallpaper, Command::Print, Command::ShowInExplorer, Command::OpenWithEditor] {
                        menu_item(ui, c, ev);
                    }
                });
                ui.separator();
                // The same submenu as the browser's (culling without the keys).
                super::tagrow::rate_tag_menu(ui, |ui, c| menu_item(ui, c, ev));
                menu_item(ui, Command::Delete, ev);
            };
            if screen_h < 500.0 {
                // A visible bar and a fade on the cut edge say there is more.
                widgets::visible_scrollbars(ui);
                let out = egui::ScrollArea::vertical().max_height((screen_h - 24.0).max(120.0)).show(ui, rows);
                scroll_fades(ui, &out, theme::palette(ui.ctx()).raised);
            } else {
                rows(ui);
            }
        });
    }

    /// Paint the current frame inside `dest`; returns its texture and rect.
    fn paint_animation(&mut self, ui: &mut Ui, painter: &egui::Painter, path: &Path, frames: &Arc<Vec<crate::decode::AnimFrame>>, dest: Rect) -> Option<(egui::TextureHandle, Rect)> {
        // Frames larger than the view are drawn well below their size: mipmap them.
        let view_px = self.last_view_rect.size() * ui.ctx().pixels_per_point();
        let opts = |img: &RgbaImage| anim_tex_options((img.width(), img.height()), view_px);
        let now = Instant::now();
        if self.anim.as_ref().map(|a| a.is_stale(path, frames.len())).unwrap_or(true) {
            let total: u64 = frames.iter().map(|f| f.image.width() as u64 * f.image.height() as u64).sum();
            let frame_tex = if total <= ANIM_CACHE_PIXELS { vec![None; frames.len()] } else { Vec::new() };
            self.anim = Some(Anim { path: path.to_path_buf(), frame: 0, next_at: now + frame_delay(frames, 0), playing: !frames.iter().all(|f| f.delay_ms == 0), frame_tex, tex: None, shown_frame: usize::MAX, frame_count: frames.len() });
        }
        let a = self.anim.as_mut().unwrap();
        if a.frame >= frames.len() {
            a.frame = 0;
        }
        if a.playing && now >= a.next_at {
            let (frame, next_at) = advance_animation(a.frame, a.next_at, now, |i| frame_delay(frames, i), frames.len());
            a.frame = frame;
            a.next_at = next_at;
        }
        let tex = if !a.frame_tex.is_empty() {
            let i = a.frame;
            Some(a.frame_tex[i].get_or_insert_with(|| ui.ctx().load_texture(format!("anim:{}#{i}", path.display()), crate::ui::safe::color_image(ui.ctx(), &frames[i].image), opts(&frames[i].image))).clone())
        } else {
            if a.shown_frame != a.frame || a.tex.is_none() {
                let ci = crate::ui::safe::color_image(ui.ctx(), &frames[a.frame].image);
                let o = opts(&frames[a.frame].image);
                match &mut a.tex {
                    Some(t) => t.set(ci, o),
                    None => a.tex = Some(ui.ctx().load_texture("anim", ci, o)),
                }
                a.shown_frame = a.frame;
            }
            a.tex.clone()
        };
        // Pages of a document can differ in size: fit each one inside `dest`.
        let (fw, fh) = (frames[a.frame].image.width().max(1) as f32, frames[a.frame].image.height().max(1) as f32);
        let k = (dest.width() / fw).min(dest.height() / fh);
        let r = Rect::from_center_size(dest.center(), Vec2::new(fw * k, fh * k));
        if let Some(t) = &tex {
            paint_tex(painter, t.id(), r);
        }
        if a.playing {
            ui.ctx().request_repaint_after(a.next_at.saturating_duration_since(now));
        }
        tex.map(|t| (t, r))
    }

    pub fn toggle_animation(&mut self) {
        if let Some(a) = &mut self.anim {
            a.playing = !a.playing;
            if a.playing {
                // Resume shortly instead of fast-forwarding through the pause.
                a.next_at = Instant::now() + Duration::from_millis(100);
            }
        }
    }

    pub fn step_frame(&mut self, core: &Core, delta: isize) {
        let Some(loaded) = self.loaded(core) else { return };
        let Some(frames) = &loaded.decoded.frames else { return };
        if let Some(a) = &mut self.anim {
            a.playing = false;
            a.frame = (a.frame as isize + delta).rem_euclid(frames.len() as isize) as usize;
        }
    }

    pub fn animation_info(&self, core: &Core) -> Option<(usize, usize, bool)> {
        let loaded = self.loaded(core)?;
        let frames = loaded.decoded.frames.as_ref()?;
        let a = self.anim.as_ref()?;
        Some((a.frame, frames.len(), a.playing))
    }

    /// RGB, hex, CIE L*a*b* and luma of the pixel under the pointer, next to it.
    fn paint_pixel_values(&self, ui: &Ui, core: &Core, dest: Rect, view: Rect) {
        let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { return };
        if !view.contains(pos) || !dest.contains(pos) {
            return;
        }
        let Some(img) = self.loaded(core).map(|l| l.decoded.image.clone()) else { return };
        let u = ((pos.x - dest.min.x) / dest.width()).clamp(0.0, 0.9999);
        let v = ((pos.y - dest.min.y) / dest.height()).clamp(0.0, 0.9999);
        let (x, y) = ((u * img.width() as f32) as u32, (v * img.height() as f32) as u32);
        let Some(c) = img.get_pixel_checked(x, y).map(|p| p.0) else { return };
        let lab = lumen_analysis::color::srgb8_to_lab([c[0], c[1], c[2]]);
        let luma = 0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32;
        let text = format!(
            "x {x}  y {y}
RGB {} {} {}   #{:02X}{:02X}{:02X}
L* {:.1}  a* {:.1}  b* {:.1}   Y {:.0}{}",
            c[0], c[1], c[2], c[0], c[1], c[2], lab[0], lab[1], lab[2], luma,
            if c[3] < 255 { format!("   alpha {}", c[3]) } else { String::new() }
        );
        let painter = ui.painter().with_clip_rect(view);
        let gal = painter.layout_no_wrap(text, FontId::monospace(11.5), theme::osd::TEXT);
        let size = gal.size() + Vec2::new(38.0, 10.0);
        let mut r = Rect::from_min_size(pos + Vec2::new(18.0, 18.0), size);
        if r.max.x > view.max.x - 4.0 {
            r = r.translate(Vec2::new(-(size.x + 36.0), 0.0));
        }
        if r.max.y > view.max.y - 4.0 {
            r = r.translate(Vec2::new(0.0, -(size.y + 36.0)));
        }
        painter.rect(r, CornerRadius::same(theme::osd::RADIUS_SMALL), theme::osd::BG_STRONG, Stroke::new(1.0, theme::osd::STROKE), egui::StrokeKind::Inside);
        let sw = Rect::from_min_size(r.min + Vec2::new(6.0, 5.0), Vec2::new(20.0, gal.size().y));
        painter.rect_filled(sw, CornerRadius::same(3), Color32::from_rgb(c[0], c[1], c[2]));
        painter.rect_stroke(sw, CornerRadius::same(3), Stroke::new(1.0, Color32::from_white_alpha(120)), egui::StrokeKind::Inside);
        painter.galley(r.min + Vec2::new(32.0, 5.0), gal, theme::osd::TEXT);
    }

    fn paint_magnifier(&mut self, ui: &mut Ui, core: &Core, dest: Rect, img: (u32, u32), view: Rect) {
        let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { return };
        if !view.contains(pos) || !dest.contains(pos) {
            return;
        }
        let zoom = self.zoom;
        let Some(gpu) = self.gpu.as_mut().map(|g| &mut g.2) else { return };
        let size = core.settings.magnifier_size;
        let mz = core.settings.magnifier_zoom.max(1.5);
        let ppp = ui.ctx().pixels_per_point();
        // Image coords under cursor.
        let u = (pos.x - dest.min.x) / dest.width();
        let v = (pos.y - dest.min.y) / dest.height();
        let lens = Rect::from_center_size(pos, Vec2::splat(size));
        let painter = ui.painter().with_clip_rect(lens);
        // Magnified zoom in physical px per image px.
        let z = (zoom * mz).max(1.0 / ppp);
        let big = Vec2::new(img.0 as f32 * z / ppp, img.1 as f32 * z / ppp);
        let big_min = pos - Vec2::new(u * big.x, v * big.y);
        let big_dest = Rect::from_min_size(big_min, big);
        painter.rect_filled(lens, CornerRadius::same(12), Color32::BLACK);
        gpu.paint(ui.ctx(), &painter, big_dest, lens, z, z >= 3.0, Color32::WHITE);
        ui.painter().rect_stroke(lens, CornerRadius::same(12), Stroke::new(2.0, Color32::from_white_alpha(200)), egui::StrokeKind::Outside);
        let px = ((u * img.0 as f32) as u32, (v * img.1 as f32) as u32);
        ui.painter().text(lens.left_bottom() + Vec2::new(8.0, -8.0), Align2::LEFT_BOTTOM, format!("{}, {}  ·  {:.0}%", px.0, px.1, z * 100.0), FontId::proportional(11.0), Color32::from_white_alpha(220));
    }

    /// The zoom navigator while the image is larger than the view: an
    /// overview in the bottom-right corner with the part on screen framed,
    /// to drag around (see `widgets::navigator`).
    fn zoom_navigator(&mut self, ui: &mut Ui, core: &Core, view: Rect) {
        if !core.settings.zoom_navigator || self.crop.is_some() || self.tool.is_some() {
            return;
        }
        let Some(path) = self.current().cloned() else { return };
        let Some((tex, w, h)) = self.gpu.as_ref().filter(|g| g.0 == path).and_then(|(_, _, g)| Some((g.overview()?, g.width as f32, g.height as f32))) else { return };
        let ppp = ui.ctx().pixels_per_point();
        // Where the image was drawn this frame.
        let size = Vec2::new(w, h) * self.zoom / ppp;
        if size.x <= view.width() + 1.0 && size.y <= view.height() + 1.0 {
            return;
        }
        let dest = Rect::from_min_size(view.center() - self.center * self.zoom / ppp, size);
        let on = view.intersect(dest);
        let shown = Rect::from_min_max(((on.min - dest.min) / size).to_pos2(), ((on.max - dest.min) / size).to_pos2());
        let avoid = crate::analysis_ui::canvas::occluders(ui.ctx());
        let Some(rect) = widgets::navigator_rect(view, w / h, &avoid) else { return };
        let id = ui.scope_id().with("viewer-navigator");
        let out = widgets::navigator(ui, id, rect, tex, shown);
        if out.visible {
            crate::analysis_ui::canvas::occlude(ui.ctx(), rect.expand(4.0));
        }
        if let Some(c) = out.pan_to {
            self.center = Vec2::new(c.x * w, c.y * h);
            self.auto_fit = None;
            ui.ctx().request_repaint();
        }
    }

    /// Histogram of the displayed image (computed off the UI thread, cached per
    /// image version) for the overlay and the info panel.
    fn histogram_for(&mut self, core: &Core, ctx: &egui::Context, path: &Path) -> Option<&Histogram> {
        let img = self.current_image(core)?;
        let ver = self.edit.as_ref().filter(|e| e.path == path).map(|e| e.version).unwrap_or(0);
        let key = (path.to_path_buf(), ver, Arc::as_ptr(&img) as usize);
        self.hist_cache.get(&key, ctx, move || Histogram::compute(&img))
    }

    fn histogram_overlay(&mut self, ui: &mut Ui, core: &mut Core, view: Rect, path: &Path) {
        let r = Rect::from_min_size(Pos2::new(view.max.x - 12.0 - 240.0, view.min.y + 12.0), Vec2::new(240.0, 96.0));
        if r.min.x < view.min.x + 8.0 || r.max.y > view.max.y - 8.0 {
            return;
        }
        let ctx = ui.ctx().clone();
        let painter = ui.painter().with_clip_rect(view);
        let mode = core.settings.viewer_histogram;
        let resp = ui.interact(r, ui.scope_id().with("histogram-overlay"), Sense::click());
        let pal = core.pal;
        if let Some(h) = self.histogram_for(core, &ctx, path) {
            painter.add(theme::popover_shadow(&pal).as_shape(r, CornerRadius::same(6)));
            paint_histogram(&painter, r, h, mode, &pal, resp.hovered());
            painter.rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, pal.border), egui::StrokeKind::Outside);
        }
        histogram_clicks(resp, core);
    }

    /// FastStone-style pop-out panels: dwell at a window edge to show a floating
    /// panel over the image (top: filmstrip, right: info, left: edit tools; the
    /// bottom edge reveals the toolbar). Returns true while a panel is visible.
    fn edge_panels_ui(&mut self, ui: &mut Ui, core: &mut Core, view: Rect, ev: &mut Vec<ViewerEvent>) -> bool {
        let ctx = ui.ctx().clone();
        // In a window (by default) the edges are the window's own: resizing it
        // or reaching for another program must not pop a panel.
        let enabled = self.edge_panels.applies(self.is_fullscreen) && self.crop.is_none() && self.tool.is_none() && !self.confirm_discard && view.is_positive();
        let pos = ctx.input(|i| i.pointer.hover_pos());
        let busy = ctx.input(|i| i.pointer.any_down()) || ctx.dragged_id().is_some() || egui::Popup::is_any_open(&ctx);
        let allowed = |e: Edge, s: &Self| match e {
            Edge::Top => true,
            Edge::Left => true,
            Edge::Right => !s.info_visible(),
            Edge::Bottom => false, // the toolbar already pops up at the bottom
        };
        if !enabled {
            self.edge.open = None;
            self.edge.dwell = None;
        } else if let Some(open) = self.edge.open {
            // Hide once the pointer leaves the panel (with a little slack).
            let inside = match (pos, self.edge.panel_rect) {
                (Some(p), Some(r)) => r.expand(14.0).contains(p) || edge_at(view, p, EDGE_MARGIN) == Some(open),
                (Some(p), None) => edge_at(view, p, EDGE_MARGIN) == Some(open),
                _ => false,
            };
            if !inside && !egui::Popup::is_any_open(&ctx) {
                self.edge.open = None;
                self.edge.dwell = None;
            }
        } else {
            match pos.and_then(|p| edge_at(view, p, EDGE_MARGIN)).filter(|e| allowed(*e, self)) {
                Some(e) if !busy => {
                    let since = match self.edge.dwell {
                        Some((d, t)) if d == e => t,
                        _ => {
                            let now = Instant::now();
                            self.edge.dwell = Some((e, now));
                            now
                        }
                    };
                    let waited = since.elapsed();
                    if waited >= EDGE_DWELL {
                        self.edge.open = Some(e);
                        self.edge.shown = Some(e);
                        self.edge.panel_rect = None;
                    } else {
                        ctx.request_repaint_after(EDGE_DWELL - waited);
                    }
                }
                _ => self.edge.dwell = None,
            }
        }
        let t = ctx.animate_bool_with_time(ui.scope_id().with("viewer-edge-fade"), self.edge.open.is_some(), 0.16);
        let Some(edge) = self.edge.shown else { return false };
        if t <= 0.0 {
            self.edge.shown = None;
            self.edge.panel_rect = None;
            return false;
        }
        let p = core.pal;
        let interact = self.edge.open.is_some();
        let slide = (1.0 - t) * 18.0;
        let bottom_reserve = 70.0; // keep clear of the bottom toolbar
        let margin = 10.0;
        let rect = match edge {
            Edge::Top => Rect::from_min_size(view.min + Vec2::new(8.0, 6.0 - slide), Vec2::new(view.width() - 16.0, FILM_CELL_H + 2.0 * margin)),
            Edge::Right => {
                let w = 320.0_f32.min(view.width() - 16.0);
                Rect::from_min_size(Pos2::new(view.max.x - w - 8.0 + slide, view.min.y + 8.0), Vec2::new(w, (view.height() - 16.0 - bottom_reserve).max(120.0)))
            }
            Edge::Left => {
                // Size to the menu's content (25 rows and 5 captions) instead of the
                // full height; it scrolls when the window is shorter.
                let h = (view.height() - 16.0 - bottom_reserve).clamp(120.0, 900.0);
                Rect::from_min_size(Pos2::new(view.min.x + 8.0 - slide, view.center().y - h / 2.0 - bottom_reserve / 2.0), Vec2::new(256.0, h))
            }
            Edge::Bottom => return false,
        };
        let area = egui::Area::new(ui.scope_id().with(("viewer-edge-panel", edge)))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .constrain(false)
            .interactable(interact)
            .show(&ctx, |ui| {
                ui.multiply_opacity(t);
                egui::Frame::NONE
                    .fill(p.panel)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(CornerRadius::same(theme::radius::WINDOW))
                    .shadow(theme::popover_shadow(&p))
                    .inner_margin(egui::Margin::same(margin as i8))
                    .show(ui, |ui| {
                        let inner = rect.size() - Vec2::splat(margin * 2.0);
                        ui.set_min_size(inner);
                        ui.set_max_size(inner);
                        match edge {
                            Edge::Top => {
                                ui.allocate_ui(inner, |ui| self.filmstrip(ui, core));
                            }
                            Edge::Right => self.info_panel(ui, core, ev),
                            Edge::Left => self.edge_tool_menu(ui, ev),
                            Edge::Bottom => {}
                        }
                    });
            });
        self.edge.panel_rect = Some(area.response.rect);
        true
    }

    /// Compact vertical list of edit commands for the left pop-out panel.
    fn edge_tool_menu(&mut self, ui: &mut Ui, ev: &mut Vec<ViewerEvent>) {
        let dirty = self.is_dirty();
        // A thin floating bar: the rows keep their full width (the shortcut
        // column sits 10 pt in from the edge, clear of it).
        ui.spacing_mut().scroll = egui::style::ScrollStyle { bar_width: 4.0, floating_width: 2.0, floating_allocated_width: 0.0, ..egui::style::ScrollStyle::floating() };
        let out = egui::ScrollArea::vertical().id_salt("edge-tools").auto_shrink([false, false]).show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (gi, g) in Command::EDIT_GROUPS.iter().enumerate() {
                    if gi > 0 {
                        ui.add_space(4.0);
                    }
                    menu_caption(ui, EDIT_GROUP_NAMES[gi]);
                    for c in g.iter() {
                        edge_menu_item(ui, *c, ev);
                    }
                }
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(2.0);
                for c in [Command::Undo, Command::Redo] {
                    edge_menu_item(ui, c, ev);
                }
                edge_menu_item(ui, if dirty { Command::Save } else { Command::SaveAs }, ev);
            });
        });
        scroll_fades(ui, &out, theme::palette(ui.ctx()).panel);
    }

    /// The card shown in place of a video that cannot play: why, and a
    /// button that opens it in the program Windows uses for it.
    #[allow(clippy::too_many_arguments)]
    fn video_card(&self, ui: &mut Ui, p: &Palette, view: Rect, path: &Path, title: &str, why: &str) {
        let c = view.center();
        let painter = ui.painter().clone();
        painter.text(c - Vec2::new(0.0, 70.0), Align2::CENTER_CENTER, I::FILM_STRIP, FontId::proportional(42.0), p.faint);
        painter.text(c - Vec2::new(0.0, 28.0), Align2::CENTER_CENTER, title, theme::semibold(15.0), p.text);
        painter.text(c - Vec2::new(0.0, 6.0), Align2::CENTER_CENTER, file_name(path), FontId::proportional(12.5), p.muted);
        let galley = painter.layout(why.to_string(), FontId::proportional(12.5), p.muted, (view.width() - 80.0).clamp(120.0, 520.0));
        let top = c + Vec2::new(-galley.size().x / 2.0, 12.0);
        let below = top.y + galley.size().y + 14.0;
        painter.galley(top, galley, p.muted);
        let r = Rect::from_center_size(Pos2::new(c.x, below + 15.0), Vec2::new(230.0, 30.0));
        let open = ui.put(r, egui::Button::new(format!("{}  Open with the default app", I::ARROW_SQUARE_OUT)));
        if open.on_hover_text("Play it in the program Windows uses for this kind of file").clicked() {
            crate::fileops::open_with_default(path);
        }
    }

    /// The caption's camera line for `path`, once its EXIF has been read (in
    /// the background, shared with the Info panel). Nothing while it loads: the
    /// previous image's values must not show under this one's name.
    fn caption_exif_line(&mut self, ctx: &egui::Context, path: &Path, fields: &CaptionFields) -> Option<String> {
        let key = path.to_path_buf();
        let p2 = key.clone();
        let _ = self.exif_cache.get(&key, ctx, move || crate::meta::read_exif(&p2));
        let line = exif_caption(self.exif_cache.current(&key)?.as_ref()?, fields);
        (!line.is_empty()).then_some(line)
    }

    fn overlay_caption(&self, ui: &mut Ui, core: &Core, view: Rect, size: Option<(u32, u32)>, path: &Path, exif: Option<String>) {
        let p = core.pal;
        let mut parts = vec![format!("{} / {}", self.index + 1, self.list.len()), file_name(path)];
        // No zoom while nothing is shown (still loading, or not decodable).
        if let Some((w, h)) = size {
            parts.push(format!("{w} × {h}"));
            parts.push(format!("{:.0}%{}", self.zoom * 100.0, if self.lock_zoom { " (locked)" } else { "" }));
        }
        if self.is_dirty() {
            parts.push("● edited".into());
        }
        if let Some((f, n, playing)) = self.animation_info(core) {
            parts.push(format!("frame {}/{}{}", f + 1, n, if playing { "" } else { " (paused)" }));
        }
        let text = parts.join(CAPTION_SEP);
        // Wrap inside the image area: a long name at a large UI scale must not
        // run under the tool / info panel beside it.
        let wrap = (view.width() - 44.0).max(40.0);
        let base = egui::TextFormat { font_id: FontId::proportional(12.5), color: theme::osd::TEXT, ..Default::default() };
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = wrap;
        job.append(&text, 0.0, base.clone());
        // Rating, flag and color label, so culling full screen is not blind.
        let tag = core.tags.get(path);
        let mut tag_part = |s: String, color: Color32| {
            job.append(CAPTION_SEP, 0.0, base.clone());
            job.append(&s, 0.0, egui::TextFormat { color, ..base.clone() });
        };
        if tag.rating > 0 {
            tag_part("\u{2605}".repeat(tag.rating.min(5) as usize), theme::STAR_ON_DARK);
        }
        if tag.flagged {
            tag_part(format!("{} flagged", I::FLAG), Color32::from_rgb(255, 170, 90));
        }
        if tag.label > 0 {
            if let Some(&[r, g, b]) = crate::tags::LABEL_COLORS.get(tag.label as usize) {
                tag_part(format!("\u{25CF} {}", crate::tags::LABEL_NAMES[tag.label as usize]), Color32::from_rgb(r, g, b));
            }
        }
        // Exposure, aperture, ISO, focal length and date on a second line.
        if let Some(e) = exif {
            job.append("\n", 0.0, base.clone());
            job.append(&e, 0.0, egui::TextFormat { font_id: FontId::proportional(12.0), color: theme::osd::MUTED, ..base.clone() });
        }
        let galley = ui.painter().layout_job(job);
        let size = Vec2::new(galley.size().x + 24.0, theme::osd::CHIP_H.max(galley.size().y + 8.0));
        let r = Rect::from_min_size(view.min + Vec2::new(12.0, 12.0), size);
        let painter = ui.painter().with_clip_rect(view);
        // A pill while it is one line; two lines get panel corners.
        let cr = if galley.rows.len() > 1 { CornerRadius::same(theme::osd::RADIUS_SMALL) } else { theme::osd::pill(r.height()) };
        painter.rect_filled(r, cr, theme::osd::BG);
        painter.galley(Pos2::new(r.min.x + 12.0, r.center().y - galley.size().y / 2.0), galley, p.text);
    }

    /// `shown`: an image is on screen (no zoom figure otherwise).
    fn bottom_bar(&mut self, ui: &mut Ui, core: &mut Core, view: Rect, shown: bool, ev: &mut Vec<ViewerEvent>) {
        use BarItem as B;
        let p = core.pal;
        // Fit the bar to the view: drop separators first, then move the least
        // important buttons into the More menu (never Prev / Next / zoom / Edit).
        let avail = (view.width() - 20.0 - 16.0).max(0.0);
        let (items, hidden) = bar_layout(avail);
        let content: f32 = items.iter().map(|i| i.width()).sum();
        let w = (content + 12.0).min(view.width() - 8.0).max(0.0);
        let rect = Rect::from_center_size(Pos2::new(view.center().x, view.max.y - 34.0), Vec2::new(w, 44.0));
        crate::analysis_ui::canvas::occlude(ui.ctx(), rect);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.set_clip_rect(rect.expand(24.0).intersect(view));
        let radius = CornerRadius::same(theme::radius::WINDOW);
        // The popover shadow lifts the bar off bright images.
        child.painter().add(theme::popover_shadow(&p).as_shape(rect, radius));
        child.painter().rect_filled(rect, radius, p.overlay);
        child.painter().rect_stroke(rect, radius, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        child.add_space(6.0);
        child.spacing_mut().item_spacing.x = 1.0;
        let dirty = self.is_dirty();
        for item in items {
            match item {
                B::Sep => widgets::separator_v(&mut child),
                B::ZoomPct => {
                    let pct = if shown { format!("{:.0}%", self.zoom * 100.0) } else { "-".into() };
                    let zl = child.add_enabled_ui(shown, |ui| ui.add_sized([BAR_ZOOM_W, BAR_BUTTON], egui::Button::new(RichText::new(pct).size(12.0)).frame(false))).inner;
                    if zl.clicked() {
                        ev.push(ViewerEvent::Command(Command::ZoomActual));
                    }
                    zl.on_hover_text(tips::with_shortcut("Zoom level. Click to show the image at actual size (100%)", &Command::ZoomActual.shortcut()));
                }
                B::Edit => {
                    let open_id = child.scope_id().with("bar-edit-open");
                    let was_open = child.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
                    let r = bar_menu_button(&mut child, &p, I::SLIDERS_HORIZONTAL, "Edit", "Edit tools: adjust, resize, text, draw, retouch", was_open);
                    let open = egui::Popup::menu(&r).gap(10.0).show(|ui| edit_menu(ui, ev)).is_some();
                    child.data_mut(|d| d.insert_temp(open_id, open));
                }
                B::More => {
                    let open_id = child.scope_id().with("bar-more-open");
                    let was_open = child.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
                    let r = widgets::icon_button_sized(&mut child, I::DOTS_THREE, "More: save, copy, print, slideshow, file details and other commands", was_open, BAR_BUTTON, size::ICON_TOOLBAR);
                    let analysis_open = core.analysis_open;
                    let open = egui::Popup::menu(&r).gap(10.0).show(|ui| self.more_menu(ui, &hidden, dirty, analysis_open, ev)).is_some();
                    child.data_mut(|d| d.insert_temp(open_id, open));
                }
                _ => {
                    let Some(cmd) = self.bar_command(item) else { continue };
                    let (icon, tip, sel) = self.bar_button(item, cmd);
                    let sel = sel || (item == B::Analysis && core.analysis_open);
                    if widgets::icon_button_sized(&mut child, icon, &tip, sel, BAR_BUTTON, size::ICON_TOOLBAR).clicked() {
                        ev.push(ViewerEvent::Command(cmd));
                    }
                }
            }
        }
    }

    /// The toolbar's More menu: buttons that did not fit, then the commands that
    /// live only here and in the context menu, palette and keys.
    fn more_menu(&self, ui: &mut Ui, hidden: &[BarItem], dirty: bool, analysis_open: bool, ev: &mut Vec<ViewerEvent>) {
        ui.set_min_width(250.0);
        let mut any = false;
        // Analysis has its row below whether or not the bar shows it.
        for &h in hidden.iter().filter(|h| **h != BarItem::Analysis) {
            let Some(c) = self.bar_command(h) else { continue };
            match h {
                BarItem::Info => menu_check(ui, c, "Info panel", self.info_visible(), ev),
                BarItem::Film => menu_check(ui, c, "Filmstrip", self.show_filmstrip, ev),
                BarItem::Fullscreen => menu_check(ui, c, "Full screen", self.is_fullscreen, ev),
                _ => menu_item(ui, c, ev),
            }
            any = true;
        }
        if any {
            ui.separator();
        }
        menu_check(ui, Command::ToggleLockZoom, "Lock zoom ratio", self.lock_zoom, ev);
        menu_check(ui, Command::ToggleHistogram, "Histogram", self.show_histogram, ev);
        menu_check(ui, Command::TogglePixelValues, "Pixel values", self.show_pixel, ev);
        menu_item(ui, Command::CycleInspect, ev);
        menu_item(ui, Command::ToggleSharpPixels, ev);
        menu_check(ui, Command::ToggleAnalysis, "Analysis panel", analysis_open, ev);
        menu_item(ui, Command::Slideshow, ev);
        ui.separator();
        ui.add_enabled_ui(dirty, |ui| menu_item(ui, Command::Save, ev));
        menu_item(ui, Command::SaveAs, ev);
        menu_item(ui, Command::CopyImage, ev);
        menu_item(ui, Command::CopyImageText, ev);
        menu_item(ui, Command::Print, ev);
        menu_item(ui, Command::Share, ev);
        ui.separator();
        menu_item(ui, Command::Delete, ev);
    }

    /// The command behind a toolbar button.
    fn bar_command(&self, item: BarItem) -> Option<Command> {
        use BarItem as B;
        Some(match item {
            B::Browser => Command::CloseViewer,
            B::Prev => Command::PrevImage,
            B::Next => Command::NextImage,
            B::ZoomOut => Command::ZoomOut,
            B::ZoomIn => Command::ZoomIn,
            B::Fit => Command::ZoomFit,
            B::RotL => Command::RotateLeft,
            B::RotR => Command::RotateRight,
            B::Crop => Command::Crop,
            B::Info => Command::ToggleInfo,
            B::Film => Command::ToggleFilmstrip,
            B::Fullscreen => Command::ToggleFullscreen,
            B::Analysis => Command::ToggleAnalysis,
            B::Meta => Command::ShowMetadata,
            B::Sep | B::ZoomPct | B::Edit | B::More => return None,
        })
    }

    /// Icon, tooltip and selected state of a toolbar button.
    fn bar_button(&self, item: BarItem, cmd: Command) -> (&'static str, String, bool) {
        use BarItem as B;
        let tip = |t: &str| tips::with_shortcut(t, &cmd.shortcut());
        match item {
            B::Browser => (I::SQUARES_FOUR, tip("Back to browser"), false),
            B::Prev => (I::CARET_LEFT, tip("Previous"), false),
            B::Next => (I::CARET_RIGHT, tip("Next"), false),
            B::ZoomOut => (I::MAGNIFYING_GLASS_MINUS, tip("Zoom out"), false),
            B::ZoomIn => (I::MAGNIFYING_GLASS_PLUS, tip("Zoom in"), false),
            B::Fit => (I::ARROWS_IN, tip("Fit to window"), self.auto_fit.is_some()),
            B::RotL => (I::ARROW_COUNTER_CLOCKWISE, tip("Rotate left"), false),
            B::RotR => (I::ARROW_CLOCKWISE, tip("Rotate right"), false),
            B::Crop => (I::CROP, tip("Crop"), self.crop.is_some()),
            B::Info => (I::INFO, tip("Info panel: show or hide the side panel with file details, camera settings and the histogram"), self.info_visible()),
            B::Film => (I::FILM_STRIP, tip("Filmstrip: thumbnails of the folder"), self.show_filmstrip),
            B::Analysis => (cmd.icon(), tip("Analysis: quality metrics and AI review"), false),
            B::Meta => (cmd.icon(), tip("Metadata window: capture features (HDR, night, zoom, lens), every EXIF tag, encoding, color profile and more. Opens on the tab you used last"), false),
            B::Fullscreen => (if self.is_fullscreen { I::CORNERS_IN } else { I::CORNERS_OUT }, tip(if self.is_fullscreen { "Leave full screen" } else { "Full screen" }), false),
            B::Sep | B::ZoomPct | B::Edit | B::More => (I::DOTS_THREE, String::new(), false),
        }
    }

    /// Thumbnails of the list, each fitted into a 64 pt tall cell at its own
    /// aspect (40 to 96 pt wide). The wheel scrolls it sideways. Only the cells
    /// in view are laid out, requested and painted (folders can hold tens of
    /// thousands of files); the others keep the width last known for them.
    fn filmstrip(&mut self, ui: &mut Ui, core: &mut Core) {
        use egui::emath::GuiRounding as _;
        let p = core.pal;
        let h = ui.available_height().min(FILM_CELL_H).max(24.0);
        // A thin bar that shows on hover, over the thumbnails' bottom edge.
        ui.spacing_mut().scroll = egui::style::ScrollStyle { bar_width: 4.0, floating_width: 2.0, floating_allocated_width: 0.0, ..egui::style::ScrollStyle::floating() };
        let mut moved: Option<(usize, usize, bool)> = None;
        let mut clicked: Option<usize> = None;
        let layout_id = ui.scope_id().with("viewer-film-layout");
        let mut layout: FilmLayout = ui.data_mut(|d| d.remove_temp(layout_id)).unwrap_or_default();
        layout.sync(&self.list, h, |path| core.meta.get(path).and_then(|m| m.dims).map(|(w, hh)| w as f32 / hh.max(1) as f32));
        egui::ScrollArea::horizontal().id_salt("filmstrip").auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
            ui.set_min_size(Vec2::new(layout.total(), h));
            // Top-left of the content (moved by the scroll offset), on screen.
            let origin = ui.max_rect().min;
            // Thumbnails for the cells in view and half a view to either side.
            let margin = viewport.width() * 0.5;
            let want = layout.range(viewport.min.x - margin, viewport.max.x + margin);
            // Keys nearest the current image first; the size and date of a file
            // not seen yet are looked up on a worker thread (a network folder
            // answers slowly), which repaints when they are known.
            let mut order: Vec<usize> = want.clone().collect();
            order.sort_by_key(|&i| i.abs_diff(self.index));
            self.stat_cache.poll();
            self.stat_cache.trim(&self.list);
            let mut keys: Vec<Option<ThumbKey>> = vec![None; want.len()];
            for &i in &order {
                keys[i - want.start] = self.cached_thumb_key(&self.list[i]);
                if keys[i - want.start].is_none() {
                    self.stat_cache.request(&self.list[i], ui.ctx());
                }
            }
            // Requested nearest first: the first request in a frame is served first,
            // so the current image and its neighbours come before the margins.
            let mut thumbs = vec![FilmThumb::Pending; want.len()];
            for &i in order.iter() {
                if let Some(key) = &keys[i - want.start] {
                    thumbs[i - want.start] = match core.thumbs.get(key) {
                        Thumb::Ready(t) => FilmThumb::Ready(t.tex.id(), t.tex.size_vec2()),
                        Thumb::Failed => FilmThumb::Failed,
                        Thumb::Pending => FilmThumb::Pending,
                    };
                }
            }
            // Natural aspect: the thumbnail once it is there, else the known pixel
            // size, else 4:3. A change moves the cells after it.
            let mut changed: Option<usize> = None;
            for i in want.clone() {
                let path = &self.list[i];
                let aspect = match thumbs[i - want.start] {
                    FilmThumb::Ready(_, ts) => {
                        let a = ts.x / ts.y.max(1.0);
                        if layout.known.get(path) != Some(&a) {
                            layout.known.insert(path.clone(), a);
                        }
                        a
                    }
                    _ => core.meta.get(path).and_then(|m| m.dims).map(|(w, hh)| w as f32 / hh.max(1) as f32).unwrap_or(4.0 / 3.0),
                };
                if layout.set_aspect(i, aspect) && changed.is_none() {
                    changed = Some(i);
                }
            }
            if let Some(i) = changed {
                layout.relayout_from(i);
                ui.set_min_size(Vec2::new(layout.total(), h));
            }
            let cell_rect = |layout: &FilmLayout, i: usize| Rect::from_min_size(origin + Vec2::new(layout.x[i], 0.0), Vec2::new(layout.w[i], h)).round_ui();
            for i in layout.range(viewport.min.x, viewport.max.x) {
                let rect = cell_rect(&layout, i);
                let resp = ui.interact(rect, ui.scope_id().with(("film-cell", i)), Sense::click_and_drag());
                // Drag a thumbnail along the strip to arrange the folder.
                if resp.drag_started() {
                    resp.dnd_set_drag_payload(FilmDrag(i));
                }
                let after = ui.input(|inp| inp.pointer.interact_pos()).is_some_and(|q| q.x > rect.center().x);
                let hover_drop = resp.dnd_hover_payload::<FilmDrag>().is_some();
                if let Some(src) = resp.dnd_release_payload::<FilmDrag>() {
                    moved = Some((src.0, i, after));
                }
                if ui.is_rect_visible(rect) {
                    let sel = i == self.index;
                    let r4 = CornerRadius::same(theme::radius::SMALL);
                    ui.painter().rect_filled(rect, r4, if sel { p.selected_bg } else if resp.hovered() { p.hover } else { p.faint_bg });
                    match thumbs.get(i.wrapping_sub(want.start)).copied().unwrap_or(FilmThumb::Pending) {
                        FilmThumb::Ready(tex, ts) => {
                            let inner = rect.shrink(if sel { 3.0 } else { 0.0 });
                            let s = (inner.width() / ts.x).min(inner.height() / ts.y);
                            let r = Rect::from_center_size(rect.center(), ts * s);
                            ui.painter().add(egui::epaint::RectShape::filled(r, CornerRadius::same(if sel { 2 } else { theme::radius::SMALL }), Color32::WHITE).with_texture(tex, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))));
                        }
                        // Undecodable file: a placeholder instead of an empty slot.
                        FilmThumb::Failed => {
                            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, I::IMAGE_BROKEN, FontId::proportional((h * 0.4).clamp(12.0, 26.0)), p.faint);
                        }
                        FilmThumb::Pending => {}
                    }
                    if sel {
                        ui.painter().rect_stroke(rect, r4, Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
                    }
                    if hover_drop {
                        let x = if after { rect.max.x + 3.0 } else { rect.min.x - 3.0 };
                        ui.painter().vline(x, rect.y_range(), Stroke::new(3.0, p.accent));
                    }
                }
                // The file name, built only when the tooltip shows (or a screen
                // reader asks for it).
                let path = &self.list[i];
                let resp = if ui.ctx().has_accesskit_node(resp.id) {
                    resp.on_hover_text(file_name(path))
                } else {
                    resp.on_hover_ui(|ui| {
                        ui.set_max_width(ui.spacing().tooltip_width);
                        ui.add(egui::Label::new(file_name(path)));
                    })
                };
                if resp.clicked() {
                    clicked = Some(i);
                }
            }
            // Keep the current image in view.
            if self.index < layout.x.len() {
                let rect = cell_rect(&layout, self.index);
                if rect.is_positive() && !ui.clip_rect().contains_rect(rect) {
                    ui.scroll_to_rect(rect, Some(egui::Align::Center));
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(layout_id, layout));
        if let Some(i) = clicked {
            self.go_to(i, core.settings.fit_mode);
        }
        if let Some((src, target, after)) = moved {
            if src != target && src < self.list.len() && target < self.list.len() {
                let (moving, onto) = (self.list[src].clone(), self.list[target].clone());
                let current = self.current().cloned();
                self.list.remove(src);
                let t = self.list.iter().position(|p| *p == onto).unwrap_or(self.list.len());
                self.list.insert(if after { t + 1 } else { t }.min(self.list.len()), moving.clone());
                if let Some(c) = current {
                    self.index = self.list.iter().position(|p| *p == c).unwrap_or(self.index);
                }
                self.film_arranged = Some((moving, onto, after));
            }
        }
    }

    fn info_panel(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<ViewerEvent>) {
        let p = core.pal;
        let Some(path) = self.current().cloned() else { return };
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(file_name(&path)).font(text::title())).wrap());
            // The folder on one line, shortened in the middle; full path on hover.
            let dir = path.parent().map(|d| d.display().to_string()).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let font = FontId::proportional(text::SMALL);
                let shown = middle_ellipsis(ui, &dir, &font, (ui.available_width() - 26.0).max(40.0));
                ui.add(egui::Label::new(RichText::new(shown).font(font).color(p.muted)).truncate()).on_hover_text(&dir);
                if widgets::icon_button_sized(ui, I::COPY, "Copy path", false, 22.0, size::ICON).clicked() {
                    ui.ctx().copy_text(path.display().to_string());
                    core.toasts.success("Path copied");
                }
            });
            ui.add_space(8.0);
            // A click works like the key (notice, undo, next image after rating).
            if let Some(c) = super::tagrow::tag_row(ui, core.tags.get(&path), 15.0, &p) {
                ev.push(ViewerEvent::Command(c));
            }
            ui.add_space(8.0);
            let ctx = ui.ctx().clone();
            let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 80.0), Sense::click());
            let mode = core.settings.viewer_histogram;
            if let Some(hist) = self.histogram_for(core, &ctx, &path) {
                paint_histogram(ui.painter(), r, hist, mode, &p, resp.hovered());
            }
            histogram_clicks(resp, core);
            ui.add_space(4.0);
            if let Some(l) = self.loaded(core) {
                let d = &l.decoded;
                let mut rows = vec![
                    ("Dimensions", format!("{} × {}  ({:.1} MP)", d.width(), d.height(), d.width() as f64 * d.height() as f64 / 1e6)),
                    ("File size", catalog::human_size(l.file_size)),
                    ("Format", d.format.clone()),
                    ("Color", d.color_info.clone()),
                ];
                if d.frame_count > 1 {
                    rows.push(("Frames", d.frame_count.to_string()));
                }
                if d.orientation != 1 {
                    rows.push(("Orientation", format!("EXIF {} (auto-rotated)", d.orientation)));
                }
                rows.push(("Decoder", format!("{} · {} ms", d.decoder, l.load_ms)));
                rows.push(("Modified", catalog::format_time(l.modified)));
                info_group(ui, &p, "File", "info-file", &rows);
            }
            let p2 = path.clone();
            if let Some(Some(ex)) = self.exif_cache.get(&path, ui.ctx(), move || crate::meta::read_exif(&p2)) {
                let fields: [(&str, &Option<String>); 10] = [
                    ("Camera", &ex.camera),
                    ("Lens", &ex.lens),
                    ("Exposure", &ex.exposure),
                    ("Aperture", &ex.aperture),
                    ("ISO", &ex.iso),
                    ("Focal length", &ex.focal),
                    ("Flash", &ex.flash),
                    ("Taken", &ex.taken),
                    ("Software", &ex.software),
                    ("Artist", &ex.artist),
                ];
                let rows: Vec<(&str, String)> = fields.iter().filter_map(|(k, v)| v.as_ref().map(|v| (*k, v.clone()))).collect();
                if !rows.is_empty() {
                    info_group(ui, &p, "Camera", "info-camera", &rows);
                }
                if let Some((lat, lon)) = ex.gps {
                    let open = info_group(ui, &p, "Location", "info-location", &[("GPS", format!("{lat:.5}, {lon:.5}"))]);
                    if open {
                        ui.horizontal(|ui| {
                            ui.add_space(size::LABEL_W + 12.0);
                            let b = ui.button(format!("{}  Open map", I::MAP_PIN)).on_hover_text("Opens OpenStreetMap in your web browser (the only time Lumen touches the network, and only when you click)");
                            if b.clicked() {
                                let url = format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=15/{lat}/{lon}");
                                let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
                            }
                        });
                    }
                }
                ui.add_space(4.0);
                egui::CollapsingHeader::new(RichText::new(format!("All metadata ({})", ex.all.len())).font(text::caption()).color(p.muted)).icon(widgets::collapse_caret).show(ui, |ui| {
                    egui::Grid::new("exif-all").num_columns(2).spacing([12.0, 2.0]).striped(true).show(ui, |ui| {
                        for (g, k, v) in &ex.all {
                            ui.label(RichText::new(k.as_str()).size(text::SMALL).color(p.muted)).on_hover_text(g);
                            ui.add(egui::Label::new(RichText::new(v).size(text::SMALL)).wrap());
                            ui.end_row();
                        }
                    });
                });
            }
        });
    }

    fn tool_panel(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<ViewerEvent>) {
        let p = core.pal;
        // Esc / Enter belong to the panel only if no text field had them as
        // the frame began (Esc in a text box just leaves the box, keeping the
        // text), and not while the discard prompt shows.
        let keys = keyboard_free(ui) && !self.text_was_focused && !self.confirm_discard;
        let Some(t) = &mut self.tool else { return };
        // The preview base is prepared in the background (resize + histogram).
        if let Some(rx) = &t.base_rx {
            match rx.try_recv() {
                Ok(b) => {
                    t.base = Some(b);
                    t.base_rx = None;
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    t.base_rx = None;
                    t.error = Some("Could not prepare the preview for this image.".into());
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        // Receive preview results. A panicking tool drops the sender: treat that
        // as a failed render so the panel never waits forever.
        if let Some(rx) = &t.rx {
            match rx.try_recv() {
                Ok((ver, img)) => {
                    t.running = None;
                    t.rx = None;
                    if ver >= t.preview_version {
                        t.preview_version = ver;
                        let pyr = render::build_pyramid(Arc::new(img));
                        t.preview = Some(GpuImage::new(ui.ctx(), &format!("toolprev{ver}"), pyr));
                    }
                    t.error = None;
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    // Do not retry the same parameters in a loop; wait for a change.
                    t.preview_version = t.preview_version.max(t.running.unwrap_or(0));
                    t.running = None;
                    t.rx = None;
                    t.error = Some("The preview failed with these settings. Try other values.".into());
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        let busy = t.running.is_some() || t.final_rx.is_some() || t.base_rx.is_some();
        if tool_header(ui, &p, &t.tool.title(), busy, &t.hints, t.touched || t.tool.differs_from_defaults()) {
            t.tool.reset();
            t.version += 1;
            t.touched = false;
        }
        // The body scrolls; the footer stays pinned to the bottom of the panel.
        let error_h = if t.error.is_some() { 30.0 } else { 0.0 };
        let body_h = (ui.available_height() - footer_height(true) - error_h - ui.spacing().item_spacing.y * 2.0).max(60.0);
        let w = ui.available_width();
        let mut changed = false;
        if let Some(base) = &t.base {
            let size = self
                .edit
                .as_ref()
                .map(|e| e.current.dimensions())
                .or_else(|| core.loader.get_ready(&self.list[self.index]).map(|l| l.decoded.image.dimensions()))
                .unwrap_or((base.image.width(), base.image.height()));
            let cx = ToolUiCtx { palette: &p, image_size: size, histogram: &base.histogram, preview: Some(&base.image) };
            widgets::visible_scrollbars(ui);
            // The content keeps to the scroll area's own width (the panel's
            // less the scroll bar), so the footer below stays inside the panel.
            let out = egui::ScrollArea::vertical().id_salt("tool-body").auto_shrink([false, false]).max_height(body_h).show(ui, |ui| {
                t.tool.ui(ui, &cx)
            });
            scroll_fades(ui, &out, p.panel);
            changed = out.inner;
            t.hints = crate::edit::tools::take_hints(ui.ctx());
        } else {
            let (r, _) = ui.allocate_exact_size(Vec2::new(w, body_h), Sense::hover());
            if t.base_rx.is_some() {
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                child.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Preparing preview...").color(p.muted));
                });
            }
        }
        if let Some(err) = &t.error {
            ui.add(egui::Label::new(RichText::new(format!("{}  {err}", I::WARNING)).size(text::SMALL).color(p.danger)).truncate());
        }
        if changed {
            t.version += 1;
            t.touched = true;
        }
        // Launch a preview render when parameters changed and no render is in flight.
        if let Some(base) = &t.base {
            if t.version > t.preview_version && t.running.is_none() {
                let tool = t.tool.clone_box();
                let img = base.image.clone();
                let scale = base.scale;
                let ver = t.version;
                let (tx, rx) = crossbeam_channel::bounded(1);
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tool.apply(&img, scale)));
                    if let Ok(out) = out {
                        let _ = tx.send((ver, out));
                    }
                    ctx.request_repaint();
                });
                t.rx = Some(rx);
                t.running = Some(ver);
            }
        }
        let can_apply = t.final_rx.is_none() && t.base.is_some() && t.tool.can_apply();
        let (held, mut close, mut apply) = tool_footer(ui, &p, true, "Apply", can_apply);
        t.show_original = held || (ui.input(|i| i.key_down(Key::Backslash)) && !ui.ctx().egui_wants_keyboard_input());
        // Esc with unapplied work asks first (Cancel is the explicit way out).
        if keys && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            if t.touched {
                self.ask(Pending::CancelTool);
                return;
            }
            close = true;
        }
        if keys && ui.input(|i| i.key_pressed(Key::Enter)) {
            apply = true;
        }
        if apply && can_apply {
            let full = self.edit.as_ref().filter(|e| e.path == self.list[self.index]).map(|e| e.current.clone()).or_else(|| core.loader.get_ready(&self.list[self.index]).map(|l| l.decoded.image.clone()));
            if let Some(full) = full {
                let tool = t.tool.clone_box();
                let (tx, rx) = crossbeam_channel::bounded(1);
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    if let Ok(out) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tool.apply(&full, 1.0))) {
                        let _ = tx.send(out);
                    }
                    ctx.request_repaint();
                });
                t.final_rx = Some(rx);
            }
        }
        if let Some(rx) = &t.final_rx {
            match rx.try_recv() {
                Ok(img) => {
                    let title = t.tool.title();
                    crate::edit::memory::remember_tool(&*t.tool);
                    self.tool = None;
                    let mut resized = false;
                    if let Some(sess) = self.ensure_edit(core) {
                        resized = img.dimensions() != sess.current.dimensions();
                        sess.push(img, &title);
                    }
                    // Keep the zoom and position unless the size changed; then
                    // fit the new size once it shows.
                    if resized {
                        self.refit_on_size = Some((self.view_img, core.settings.fit_mode));
                    }
                    core.toasts.success(format!("{title} applied - Ctrl+Z to undo, Ctrl+S to save"));
                    return;
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => {
                    t.final_rx = None;
                    t.error = Some("Applying the tool failed. The image was not changed.".into());
                    core.toasts.error(format!("{} failed", t.tool.title()));
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {}
            }
        }
        if close {
            self.tool = None;
        }
        let _ = ev;
    }

    fn crop_panel(&mut self, ui: &mut Ui, core: &mut Core, ev: &mut Vec<ViewerEvent>) {
        let p = core.pal;
        let Some(img) = self.current_image(core) else { return };
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        // Esc / Enter belong to the panel only if no number field had them as
        // the frame began, and not while the discard prompt shows.
        let keys = keyboard_free(ui) && !self.text_was_focused && !self.confirm_discard;
        let Some(c) = &mut self.crop else { return };
        let hints = ["Drag inside the area to move it, drag its edges or corners to resize it, drag outside it to draw a new one. Enter crops, Esc cancels.".to_string()];
        if tool_header(ui, &p, "Crop", false, &hints, c.touched()) {
            c.roi.set_aspect(None);
            c.roi.set_rect(Some(c.initial));
        }
        let body_h = (ui.available_height() - footer_height(false) - ui.spacing().item_spacing.y * 2.0).max(60.0);
        egui::ScrollArea::vertical().id_salt("crop-body").auto_shrink([false, false]).max_height(body_h).show(ui, |ui| {
            // Unedited JPEGs: crop the file itself without re-saving it.
            match &c.lossless {
                Some(Ok(g)) => {
                    let mut on = core.settings.lossless_crop;
                    let tip = format!("Crops without re-saving the picture, so no quality is lost. {}.", g.edges_text());
                    if widgets::checkbox(ui, &mut on, "Lossless").on_hover_text(tip).changed() {
                        core.settings.lossless_crop = on;
                        c.roi.set_snap(on.then(|| g.snap()));
                    }
                    if on {
                        ui.label(RichText::new(format!("{}. Crop saves the file right away.", g.edges_text())).size(text::SMALL).color(p.muted));
                    }
                    ui.add_space(6.0);
                }
                Some(Err(why)) => {
                    ui.add_enabled_ui(false, |ui| widgets::checkbox(ui, &mut false, "Lossless")).inner.on_disabled_hover_text(format!("Lossless crop is not possible here: {why}"));
                    ui.add_space(6.0);
                }
                None => {}
            }
            widgets::section_title(ui, &p, "Aspect ratio");
            // Free and Original as segments; fixed ratios in a combo beside them.
            let ratios: [(&str, f32); 8] = [("1:1", 1.0), ("4:3", 4.0 / 3.0), ("3:2", 1.5), ("16:9", 16.0 / 9.0), ("5:4", 1.25), ("3:4", 0.75), ("2:3", 2.0 / 3.0), ("9:16", 9.0 / 16.0)];
            let original = iw / ih;
            let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
            let cur = c.roi.aspect();
            let mut seg = match cur {
                None => 0,
                Some(a) if near(a, original) => 1,
                Some(_) => usize::MAX,
            };
            let fixed = cur.filter(|_| seg == usize::MAX).and_then(|a| ratios.iter().position(|(_, r)| near(*r, a)));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let seg_w = ((ui.available_width() - 8.0) * 0.55).min(170.0);
                let changed = ui.allocate_ui_with_layout(Vec2::new(seg_w, size::CONTROL), egui::Layout::left_to_right(egui::Align::Center), |ui| widgets::segmented(ui, &mut seg, &["Free", "Original"])).inner;
                if changed {
                    // Fits the current crop to the new aspect around its center.
                    c.roi.set_aspect(if seg == 0 { None } else { Some(original) });
                }
                let label = fixed.map(|i| ratios[i].0).unwrap_or("Ratio");
                widgets::combo("crop-ratio").width(ui.available_width()).selected_text(label).show_ui(ui, |ui| {
                    for (i, (name, r)) in ratios.iter().enumerate() {
                        if ui.selectable_label(fixed == Some(i), *name).clicked() {
                            c.roi.set_aspect(Some(*r));
                        }
                    }
                });
            });
            ui.add_space(6.0);
            widgets::section_title(ui, &p, "Area");
            let r = c.rect();
            let mut w = (r[2] - r[0]).round();
            let mut h = (r[3] - r[1]).round();
            let mut x = r[0].round();
            let mut y = r[1].round();
            let field_w = ((ui.available_width() - 2.0 * 20.0 - 16.0) / 2.0).clamp(64.0, 112.0);
            let field = |ui: &mut Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>| -> bool {
                ui.add_sized([14.0, size::COMPACT], egui::Label::new(RichText::new(label).color(p.muted)));
                widgets::value_box_w(ui, field_w, egui::DragValue::new(v).range(range).suffix(" px")).changed()
            };
            let (mut cx, mut cy, mut cw, mut ch) = (false, false, false, false);
            ui.horizontal(|ui| {
                cx = field(ui, "X", &mut x, 0.0..=iw - 1.0);
                ui.add_space(8.0);
                cy = field(ui, "Y", &mut y, 0.0..=ih - 1.0);
            });
            ui.horizontal(|ui| {
                cw = field(ui, "W", &mut w, 1.0..=iw);
                ui.add_space(8.0);
                ch = field(ui, "H", &mut h, 1.0..=ih);
            });
            if cx || cy || cw || ch {
                if let Some(a) = c.roi.aspect() {
                    if cw {
                        h = w / a;
                    } else if ch {
                        w = h * a;
                    }
                }
                c.roi.set_rect(Some([x, y, x + w, y + h]));
            }
            ui.add_space(6.0);
            let r = c.rect();
            ui.label(RichText::new(format!("Result   {} × {} px", (r[2] - r[0]).round(), (r[3] - r[1]).round())).size(text::SMALL).color(p.muted));
        });
        // Esc after changing the area asks first, like the tools.
        let (_, mut cancel, mut apply) = tool_footer(ui, &p, false, "Crop", true);
        apply |= keys && ui.input(|i| i.key_pressed(Key::Enter));
        if keys && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            if c.touched() {
                self.ask(Pending::CancelTool);
                return;
            }
            cancel = true;
        }
        if apply {
            let (x, y, w, h) = super::roi::pixel_rect(c.rect());
            let lossless = match &c.lossless {
                Some(Ok(g)) if core.settings.lossless_crop => Some(g.scale),
                _ => None,
            };
            self.crop = None;
            match (lossless, self.current().cloned()) {
                // The app writes the file and shows it again.
                (Some((kx, ky)), Some(path)) => {
                    let px = |v: u32, k: f32| (v as f32 / k.max(1e-6)).round() as u32;
                    ev.push(ViewerEvent::LosslessCrop { path, rect: (px(x, kx), px(y, ky), px(w, kx).max(1), px(h, ky).max(1)) });
                }
                _ => {
                    self.apply_simple(core, "Crop", |img| crate::edit::ops::crop(img, x, y, w, h));
                    self.auto_fit = Some(core.settings.fit_mode);
                    self.refit_on_size = Some((self.view_img, core.settings.fit_mode));
                }
            }
        } else if cancel {
            self.crop = None;
        }
    }

    fn crop_overlay(&mut self, ui: &mut Ui, painter: &egui::Painter, dest: Rect, img: (u32, u32), resp: &egui::Response) {
        let Some(c) = &mut self.crop else { return };
        let xf = ImageTransform::new(dest, img);
        if let Some((kx, ky)) = c.roi.set_image_size((xf.size.x, xf.size.y)) {
            c.initial = [c.initial[0] * kx, c.initial[1] * ky, c.initial[2] * kx, c.initial[3] * ky];
        }
        c.roi.show(ui, painter, &xf, resp);
    }

    /// The prompt behind `confirm_discard`: unapplied tool work first (Discard /
    /// Keep editing), then unsaved edits (Save / Discard / Cancel). Discard
    /// carries on with the pending action, which may ask again for the next level.
    fn discard_dialog(&mut self, ctx: &egui::Context, core: &mut Core, ev: &mut Vec<ViewerEvent>) {
        let p = core.pal;
        let tool_title = self.tool_work_title();
        // Esc in a tool only ever asks about the tool's marks: unsaved edits
        // are asked about when leaving the image, not here.
        let cancel_tool = matches!(self.pending, Some(Pending::CancelTool));
        if tool_title.is_none() && (!self.is_dirty() || cancel_tool) {
            // Nothing to lose any more (the tool was applied meanwhile).
            self.confirm_discard = false;
            self.continue_pending(core, ev);
            return;
        }
        // 0 keep / cancel, 1 discard, 2 save
        let mut choice: Option<u8> = None;
        widgets::modal(ctx, egui::Id::unique("discard-edits"), 400.0, |ui| {
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                choice = Some(0);
            }
            match &tool_title {
                Some(title) => {
                    // Destructive: red, and Enter does not discard.
                    widgets::modal_title(ui, "Discard changes?");
                    widgets::modal_body(ui, &format!("{title}: the changes are not applied yet."));
                    if let Some(r) = widgets::dialog_buttons(ui, &p, "Keep editing", "Discard", widgets::ButtonKind::Danger, true) {
                        choice = Some(if r { 1 } else { 0 });
                    }
                }
                None => {
                    widgets::modal_title(ui, "Save changes?");
                    widgets::modal_body(ui, "This image has unsaved edits.");
                    ui.add_space(theme::space::BUTTONS_GAP);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // [Discard] [Cancel] [Save]: the primary last, Discard away from it.
                        if widgets::primary_button(ui, &p, "Save").clicked() {
                            choice = Some(2);
                        }
                        if widgets::secondary_button(ui, "Cancel").clicked() {
                            choice = Some(0);
                        }
                        if widgets::secondary_button(ui, "Discard").clicked() {
                            choice = Some(1);
                        }
                    });
                }
            }
        });
        match choice {
            Some(0) => {
                self.confirm_discard = false;
                self.pending = None;
            }
            Some(1) => {
                self.confirm_discard = false;
                if tool_title.is_some() {
                    self.close_tool();
                } else {
                    self.edit = None;
                    self.gpu = None;
                }
                self.continue_pending(core, ev);
            }
            Some(_) => {
                self.confirm_discard = false;
                self.pending = None;
                ev.push(ViewerEvent::Command(Command::Save));
            }
            None => {}
        }
    }

    /// Run the action that waited for the discard prompt.
    fn continue_pending(&mut self, core: &mut Core, ev: &mut Vec<ViewerEvent>) {
        match self.pending.take() {
            Some(Pending::Step(d)) => {
                self.step(d, core.settings.loop_navigation, core.settings.fit_mode);
            }
            Some(Pending::Close) => ev.push(ViewerEvent::Close),
            Some(Pending::OpenTool(t)) => self.open_tool(t, core),
            Some(Pending::StartCrop) => self.start_crop(core),
            // Esc in a tool: it closes once its marks are gone.
            Some(Pending::CancelTool) => self.close_tool(),
            None => {}
        }
    }
}

/// True when no text field has keyboard focus and no popup, menu or modal
/// dialog is open, so Esc / Enter belong to the viewer's tool panels.
/// How far the full-screen bar, caption and video controls slide as they fade.
const OVERLAY_SLIDE: f32 = 8.0;

/// Visibility (0..1) of an overlay that fades in over 150 ms and out over 250 ms.
fn overlay_fade(ui: &Ui, id: &str, shown: bool) -> f32 {
    ui.ctx().animate_bool_with_time(ui.id().with(id), shown, if shown { 0.15 } else { 0.25 })
}

/// Draw a whole texture into `rect`.
fn paint_tex(painter: &egui::Painter, tex: egui::TextureId, rect: Rect) {
    let mut mesh = egui::Mesh::with_texture(tex);
    mesh.add_rect_with_uv(rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    painter.add(egui::Shape::mesh(mesh));
}

/// Texture options for an animation frame of `size` pixels: mipmapped when
/// it is larger than the view (`view_px`), so it does not alias when shrunk.
fn anim_tex_options(size: (u32, u32), view_px: Vec2) -> egui::TextureOptions {
    if size.0 as f32 > view_px.x || size.1 as f32 > view_px.y {
        render::tex_options(false)
    } else {
        egui::TextureOptions::LINEAR
    }
}

fn keyboard_free(ui: &Ui) -> bool {
    !ui.ctx().egui_wants_keyboard_input() && !egui::Popup::is_any_open(ui.ctx()) && ui.ctx().memory(|m| m.top_modal_layer().is_none())
}

fn frame_delay(frames: &[crate::decode::AnimFrame], i: usize) -> Duration {
    // The decoder already maps tiny delays to 100 ms (browser convention); the
    // floor here only guards against a repaint storm from other sources.
    Duration::from_millis(frames.get(i).map(|f| f.delay_ms).unwrap_or(100).max(20) as u64)
}

/// Advance an animation that is due (`now >= next_at`). Deadlines accumulate
/// from the previous deadline rather than from `now`, so frame timing does not
/// drift by a frame's render latency each step; when far behind (window was
/// hidden, a slow frame), it resynchronizes instead of fast-forwarding.
pub fn advance_animation(frame: usize, next_at: Instant, now: Instant, delay: impl Fn(usize) -> Duration, n: usize) -> (usize, Instant) {
    let n = n.max(1);
    let f = (frame + 1) % n;
    let mut next = next_at + delay(f);
    if next <= now {
        next = now + delay(f);
    }
    (f, next)
}

/// Long side (pixels) of the quick preview asked for the image on screen: what
/// it fills when fitted to `screen`, so a scaled JPEG decode can be used for
/// more images (it needs a 2x reduction). The screen's long side while the
/// image's size is not known.
fn preview_side(dims: Option<(u32, u32)>, screen: Vec2) -> u32 {
    let long = screen.x.max(screen.y).max(1.0);
    match dims {
        Some((w, h)) if w > 0 && h > 0 => {
            let z = (screen.x / w as f32).min(screen.y / h as f32).min(1.0);
            (w.max(h) as f32 * z).round().clamp(256.0, long) as u32
        }
        _ => long as u32,
    }
}

/// Neighbours bigger than this (decoded bytes) are not kept preloaded: half
/// the cache budget, and never more than a 60 MP image.
fn preload_limit(budget: u64) -> u64 {
    (budget / 2).min(60_000_000 * 4)
}

/// Items of the viewer's bottom toolbar: navigation, zoom, the most used edits
/// with a labelled Edit menu, panels, and a More menu for everything else.
#[derive(Clone, Copy, PartialEq, Debug)]
enum BarItem {
    Sep,
    Browser,
    Prev,
    Next,
    ZoomOut,
    ZoomPct,
    ZoomIn,
    Fit,
    RotL,
    RotR,
    Crop,
    Edit,
    Info,
    Meta,
    Analysis,
    Film,
    Fullscreen,
    More,
}

/// Size of a toolbar button (16 pt glyph in a 32 pt target).
const BAR_BUTTON: f32 = 32.0;
const BAR_ZOOM_W: f32 = 52.0;
const BAR_EDIT_W: f32 = 82.0;

impl BarItem {
    /// Width in points including the 1 pt item spacing.
    fn width(self) -> f32 {
        match self {
            BarItem::Sep => 10.0,
            BarItem::ZoomPct => BAR_ZOOM_W + 1.0,
            BarItem::Edit => BAR_EDIT_W + 1.0,
            _ => BAR_BUTTON + 1.0,
        }
    }
}

/// Toolbar items that fit in `avail` points, plus the ones moved to the More
/// menu (in toolbar order). More is always there: it holds the less used
/// commands (lock zoom, histogram, save, delete, slideshow...).
fn bar_layout(avail: f32) -> (Vec<BarItem>, Vec<BarItem>) {
    use BarItem as B;
    let full = [B::Browser, B::Sep, B::Prev, B::Next, B::Sep, B::ZoomOut, B::ZoomPct, B::ZoomIn, B::Fit, B::Sep, B::RotL, B::RotR, B::Crop, B::Edit, B::Sep, B::Info, B::Meta, B::Analysis, B::Film, B::Fullscreen, B::More];
    let width = |v: &[BarItem]| v.iter().map(|i| i.width()).sum::<f32>();
    if width(&full) <= avail {
        return (full.to_vec(), Vec::new());
    }
    let mut items: Vec<BarItem> = full.iter().copied().filter(|i| *i != B::Sep).collect();
    // Least important first; Prev / Next / the zoom figure / Fit / Edit / More always stay.
    let drop_order = [B::Fullscreen, B::Film, B::Meta, B::Info, B::Analysis, B::RotR, B::RotL, B::Crop, B::Browser, B::ZoomOut, B::ZoomIn];
    let mut hidden = Vec::new();
    for d in drop_order {
        if width(&items) <= avail {
            break;
        }
        items.retain(|i| *i != d);
        hidden.push(d);
    }
    hidden.sort_by_key(|h| full.iter().position(|f| f == h));
    (items, hidden)
}

/// The viewer's histogram: brightness (Luminance), the three channels (RGB),
/// or the channels with the brightness curve on top (Both). Its mode is named
/// in the top-left corner.
fn paint_histogram(painter: &egui::Painter, rect: Rect, h: &Histogram, mode: ViewerHistogram, p: &Palette, hovered: bool) {
    use crate::edit::tools::{paint_area, smooth_bins};
    match mode {
        ViewerHistogram::Rgb | ViewerHistogram::Both => h.paint(painter, rect, p.dark),
        ViewerHistogram::Luminance => {
            painter.rect_filled(rect, 6.0, p.input_bg);
        }
    }
    if mode != ViewerHistogram::Rgb && !h.l.is_empty() {
        // Scaled like the channels: to the tallest bin short of pure black / white.
        let max = h.l.iter().skip(1).take(254).copied().max().unwrap_or(1).max(1);
        let area = rect.shrink2(Vec2::new(4.0, 4.0));
        let bins = smooth_bins(&h.l, max);
        let ink = if p.dark { Color32::from_gray(235) } else { Color32::from_gray(40) };
        let fill = if mode == ViewerHistogram::Luminance { ink.gamma_multiply(0.45) } else { ink.gamma_multiply(0.08) };
        paint_area(painter, area, &bins, fill, ink);
    }
    if h.l.is_empty() {
        return;
    }
    let color = if hovered { p.text } else { p.muted };
    painter.text(rect.left_top() + Vec2::new(7.0, 5.0), Align2::LEFT_TOP, mode.label(), text::caption(), color);
}

/// Hover tip and click handling of a viewer histogram: a click shows the next mode.
fn histogram_clicks(resp: egui::Response, core: &mut Core) {
    let mode = core.settings.viewer_histogram;
    let resp = resp.on_hover_text(format!(
        "How dark and bright tones are spread: left is black, right is white. Showing {}. Click to show {}",
        mode.label(),
        mode.next().label()
    ));
    if resp.hovered() {
        resp.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        core.settings.viewer_histogram = mode.next();
    }
}

/// A 28 pt menu row for a command (icon, label, shortcut); runs it on click.
fn menu_item(ui: &mut Ui, c: Command, ev: &mut Vec<ViewerEvent>) {
    if tips::menu_tip(widgets::menu_item(ui, c.icon(), &c.label(), &c.shortcut()), c).clicked() {
        ev.push(ViewerEvent::Command(c));
        ui.close();
    }
}

/// A row of the left edge panel, in the menu row style; runs the command.
fn edge_menu_item(ui: &mut Ui, c: Command, ev: &mut Vec<ViewerEvent>) {
    if tips::menu_tip(widgets::menu_item(ui, c.icon(), &c.label(), &c.shortcut()), c).clicked() {
        ev.push(ViewerEvent::Command(c));
    }
}

/// A menu row for an on / off command: its icon while off, a check mark
/// while on (instead of "Toggle ...").
fn menu_check(ui: &mut Ui, c: Command, label: &str, on: bool, ev: &mut Vec<ViewerEvent>) {
    if tips::menu_tip(widgets::menu_check(ui, on, c.icon(), label, &c.shortcut()), c).clicked() {
        ev.push(ViewerEvent::Command(c));
        ui.close();
    }
}

/// Caption above a group of menu rows, aligned with the row labels.
fn menu_caption(ui: &mut Ui, label: &str) {
    let p = theme::palette(ui.ctx());
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.label(RichText::new(label).font(text::caption()).color(p.muted));
    });
    ui.add_space(2.0);
}

/// Every edit tool in two columns with group captions (the Edit menus of the
/// toolbar and the context menu): short enough to fit any window.
fn edit_menu(ui: &mut Ui, ev: &mut Vec<ViewerEvent>) {
    const COL_W: f32 = 236.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for groups in [[0usize, 1, 3].as_slice(), [2, 4].as_slice()] {
            ui.allocate_ui_with_layout(Vec2::new(COL_W, 0.0), egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                ui.set_width(COL_W);
                ui.spacing_mut().item_spacing.y = 0.0;
                for &g in groups {
                    menu_caption(ui, EDIT_GROUP_NAMES[g]);
                    for c in Command::EDIT_GROUPS[g] {
                        menu_item(ui, *c, ev);
                    }
                }
            });
        }
    });
}

/// A labelled toolbar button with a caret ("Edit"), drawn like `icon_button`.
fn bar_menu_button(ui: &mut Ui, p: &Palette, icon: &str, label: &str, tip: &str, open: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(BAR_EDIT_W, BAR_BUTTON), Sense::click());
    if ui.is_rect_visible(rect) {
        let vis = ui.visuals();
        let hovered = resp.hovered();
        let bg = if open {
            vis.selection.bg_fill
        } else if resp.is_pointer_button_down_on() {
            vis.widgets.active.weak_bg_fill
        } else if hovered {
            vis.widgets.hovered.weak_bg_fill
        } else {
            Color32::TRANSPARENT
        };
        let fg = if open { vis.selection.stroke.color } else if hovered { vis.strong_text_color() } else { vis.text_color() };
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(theme::radius::CONTROL), bg);
        let label_g = painter.layout_no_wrap(label.to_string(), text::body(), fg);
        // Icon, 6 pt gap, label, 6 pt gap, caret: centred as one group.
        let w = size::ICON_TOOLBAR + 6.0 + label_g.size().x + 6.0 + size::ICON_CARET;
        let x0 = rect.center().x - w / 2.0;
        painter.text(egui::pos2(x0 + size::ICON_TOOLBAR / 2.0, rect.center().y), Align2::CENTER_CENTER, icon, FontId::proportional(size::ICON_TOOLBAR), fg);
        let lx = x0 + size::ICON_TOOLBAR + 6.0;
        painter.galley(egui::pos2(lx, rect.center().y - label_g.size().y / 2.0), label_g.clone(), fg);
        painter.text(egui::pos2(lx + label_g.size().x + 6.0 + size::ICON_CARET / 2.0, rect.center().y), Align2::CENTER_CENTER, I::CARET_DOWN, FontId::proportional(size::ICON_CARET), p.muted);
        if resp.has_focus() {
            painter.rect_stroke(rect, CornerRadius::same(theme::radius::CONTROL), Stroke::new(1.0, vis.text_color()), egui::StrokeKind::Inside);
        }
    }
    resp.on_hover_text(tip)
}

/// Fade the top / bottom 12 pt of a scrolled area into `bg` where more content
/// is hidden, so the cut-off reads as "scroll for more".
fn scroll_fades<R>(ui: &Ui, out: &egui::scroll_area::ScrollAreaOutput<R>, bg: Color32) {
    let r = out.inner_rect;
    let off = out.state.clamped_offset().y;
    let max = (out.content_size.y - r.height()).max(0.0);
    let fade = |top: bool| {
        let h = 12.0;
        let band = if top { Rect::from_min_size(r.min, Vec2::new(r.width(), h)) } else { Rect::from_min_max(egui::pos2(r.min.x, r.max.y - h), r.max) };
        let (a, b) = if top { (bg, Color32::TRANSPARENT) } else { (Color32::TRANSPARENT, bg) };
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(band.left_top(), a);
        mesh.colored_vertex(band.right_top(), a);
        mesh.colored_vertex(band.right_bottom(), b);
        mesh.colored_vertex(band.left_bottom(), b);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        ui.painter().add(egui::Shape::mesh(mesh));
    };
    if off > 0.5 {
        fade(true);
    }
    if off < max - 0.5 {
        fade(false);
    }
}

/// A collapsible group of key / value rows in the info panel ("File", "Camera"):
/// 96 pt muted keys, wrapping values, 20 pt rows. Returns whether it is open.
fn info_group(ui: &mut Ui, p: &Palette, title: &str, id: &str, rows: &[(&str, String)]) -> bool {
    let r = egui::CollapsingHeader::new(RichText::new(title).font(text::caption()).color(p.muted)).id_salt(id).default_open(true).icon(widgets::collapse_caret).show_unindented(ui, |ui| {
        let value_w = (ui.available_width() - size::LABEL_W - 12.0).max(60.0);
        egui::Grid::new(id).num_columns(2).striped(false).spacing([12.0, 4.0]).min_row_height(20.0).min_col_width(size::LABEL_W).max_col_width(value_w).show(ui, |ui| {
            for (k, v) in rows {
                ui.add(egui::Label::new(RichText::new(*k).size(text::SMALL).color(p.muted)).truncate());
                ui.add(egui::Label::new(RichText::new(v).size(12.5).color(p.text)).wrap());
                ui.end_row();
            }
        });
        ui.add_space(4.0);
    });
    r.openness > 0.5
}

/// `text` shortened in the middle with "..." to fit `max_w` (keeps the start of
/// a path and the folder it ends in).
fn middle_ellipsis(ui: &Ui, text: &str, font: &FontId, max_w: f32) -> String {
    let w = |s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), Color32::WHITE).size().x;
    if w(text) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    // Keep about a third of the room for the start and the rest for the end.
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let keep = (lo + hi).div_ceil(2);
        let head = keep / 3;
        let s: String = chars[..head].iter().chain(['.', '.', '.'].iter()).chain(chars[chars.len() - (keep - head)..].iter()).collect();
        if w(&s) <= max_w {
            lo = keep;
        } else {
            hi = keep - 1;
        }
    }
    let head = lo / 3;
    chars[..head].iter().chain(['.', '.', '.'].iter()).chain(chars[chars.len() - (lo - head)..].iter()).collect()
}

/// The header of a tool panel: title, a spinner while busy, an (i) button whose
/// tooltip holds the tool's how-to text, and Reset as a text link on the right.
/// Returns true when Reset was clicked.
fn tool_header(ui: &mut Ui, p: &Palette, title: &str, busy: bool, hints: &[String], can_reset: bool) -> bool {
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.set_min_height(size::CONTROL);
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.add(egui::Label::new(RichText::new(title).font(text::title()).color(p.text)).truncate());
        if !hints.is_empty() {
            let show = |ui: &mut Ui| {
                ui.set_max_width(280.0);
                for (i, h) in hints.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(4.0);
                    }
                    ui.add(egui::Label::new(RichText::new(h).size(text::SMALL)).wrap());
                }
            };
            // Hover shows the tips; a click pins them until the next click.
            let r = widgets::icon_button_sized(ui, I::INFO, "", false, 24.0, size::ICON_TOOLBAR);
            let pinned = egui::Popup::from_toggle_button_response(&r).show(|ui| egui::Frame::new().inner_margin(egui::Margin::same(6)).show(ui, show)).is_some();
            if !pinned {
                r.on_hover_ui(show);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let link = egui::Button::new(RichText::new("Reset").color(if can_reset { p.accent_text } else { p.faint })).frame(false);
            if ui.add_enabled(can_reset, link).on_hover_text("Back to the defaults").clicked() {
                reset = true;
            }
            if busy {
                ui.spinner();
            }
        });
    });
    ui.add_space(4.0);
    reset
}

/// Height of the pinned panel footer: divider, gap, optional Hold to compare,
/// gap, buttons.
fn footer_height(hold: bool) -> f32 {
    1.0 + 12.0 + if hold { size::CONTROL + 8.0 } else { 0.0 } + size::CONTROL
}

/// The pinned footer of a tool panel. Returns (hold pressed, cancel, apply).
fn tool_footer(ui: &mut Ui, p: &Palette, hold: bool, apply_label: &str, can_apply: bool) -> (bool, bool, bool) {
    let w = ui.available_width();
    let (line, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().hline(line.x_range(), line.center().y, Stroke::new(1.0, p.border));
    ui.add_space(12.0 - ui.spacing().item_spacing.y);
    let mut held = false;
    if hold {
        let b = egui::Button::new(format!("{}  Hold to compare", I::EYE)).min_size(Vec2::new(w, size::CONTROL)).sense(Sense::click_and_drag());
        held = ui.add(b).on_hover_text("Shows the original while pressed (or hold \\)").is_pointer_button_down_on();
        ui.add_space(8.0 - ui.spacing().item_spacing.y);
    }
    let (mut cancel, mut apply) = (false, false);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if widgets::primary_button_enabled(ui, p, can_apply, apply_label).clicked() {
            apply = true;
        }
        if widgets::secondary_button(ui, "Cancel").clicked() {
            cancel = true;
        }
    });
    (held, cancel, apply)
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// Between the parts of the viewer caption.
const CAPTION_SEP: &str = "   \u{00B7}   ";

/// The caption's camera line: "1/120 s · f/1.8 · ISO 100 · 5.4 mm (26 mm) ·
/// 12 Mar 2026 14:05", the parts `f` asks for that the file has (empty when none).
pub fn exif_caption(e: &crate::meta::ExifSummary, f: &CaptionFields) -> String {
    let iso = e.iso.as_ref().map(|v| if v.to_ascii_uppercase().starts_with("ISO") { v.clone() } else { format!("ISO {v}") });
    // "5.4 mm (26 mm eq.)" as "5.4 mm (26 mm)": the brackets say it already.
    let focal = e.focal.as_ref().map(|v| v.replace(" eq.)", ")").replace("(35mm)", "(35 mm)"));
    let taken = e
        .taken_ts
        .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
        .map(|d| d.format("%-d %b %Y %H:%M").to_string())
        .or_else(|| e.taken.clone());
    let parts = [
        (f.camera, e.camera.clone()),
        (f.lens, e.lens.clone()),
        (f.exposure, e.exposure.as_deref().map(tidy_exposure)),
        (f.aperture, e.aperture.clone()),
        (f.iso, iso),
        (f.focal, focal),
        (f.taken, taken),
    ];
    parts.into_iter().filter(|(on, _)| *on).filter_map(|(_, v)| v.filter(|v| !v.trim().is_empty())).collect::<Vec<_>>().join(CAPTION_SEP)
}

/// "1/41.1522633744856 s" as "1/41 s"; other forms unchanged.
fn tidy_exposure(e: &str) -> String {
    let t = e.trim().trim_end_matches('s').trim();
    if let Some(d) = t.strip_prefix("1/").and_then(|d| d.parse::<f64>().ok()) {
        return format!("1/{} s", d.round().max(1.0));
    }
    e.to_string()
}

#[allow(dead_code)]
fn _palette_unused(_: &Palette) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfade_on_a_new_file_or_the_full_image() {
        let (a, b) = (Path::new("Z:/a.jpg"), Path::new("Z:/b.jpg"));
        // Another file, whatever was shown.
        assert!(fade_wanted(a, true, b, true));
        assert!(fade_wanted(a, false, b, false));
        assert!(fade_wanted(a, true, b, false));
        // The full image replacing the preview, but not the other way round
        // or full to full (an edit, a zoom).
        assert!(fade_wanted(a, false, a, true));
        assert!(!fade_wanted(a, true, a, false));
        assert!(!fade_wanted(a, true, a, true));
        assert!(!fade_wanted(a, false, a, false));
        // Eases out from 0 to 1 over the fade.
        assert_eq!(fade_alpha(0.0), 0.0);
        assert!(fade_alpha(FADE_SECS / 2.0) > 0.5);
        assert_eq!(fade_alpha(FADE_SECS), 1.0);
        assert_eq!(fade_alpha(1.0), 1.0);
    }

    #[test]
    fn large_animation_frames_are_mipmapped() {
        let view = Vec2::new(1920.0, 1080.0);
        assert_eq!(anim_tex_options((640, 480), view), egui::TextureOptions::LINEAR);
        assert_eq!(anim_tex_options((4000, 1000), view), render::tex_options(false));
        assert_eq!(anim_tex_options((1000, 2000), view), render::tex_options(false));
    }

    #[test]
    fn large_animation_state_is_not_rebuilt_every_frame() {
        // Above ANIM_CACHE_PIXELS frame_tex stays empty: staleness must come
        // from the stored frame count, not frame_tex.len().
        let p = PathBuf::from("Z:/a.gif");
        let a = Anim { path: p.clone(), frame: 3, next_at: Instant::now(), playing: true, frame_tex: Vec::new(), tex: None, shown_frame: 3, frame_count: 12 };
        assert!(!a.is_stale(&p, 12));
        assert!(a.is_stale(&p, 11));
        assert!(a.is_stale(Path::new("Z:/b.gif"), 12));
    }

    #[test]
    fn bottom_bar_always_fits() {
        let (all, hidden) = bar_layout(1000.0);
        assert!(hidden.is_empty() && all.contains(&BarItem::Sep));
        for avail in [600.0, 400.0, 300.0] {
            let (items, hidden) = bar_layout(avail);
            let w: f32 = items.iter().map(|i| i.width()).sum();
            assert!(w <= avail, "{avail}: {w}");
            for keep in [BarItem::Prev, BarItem::Next, BarItem::Fit, BarItem::Edit, BarItem::More] {
                assert!(items.contains(&keep), "{avail}: {keep:?}");
            }
            // Nothing is lost: what does not fit is in the More menu.
            for b in [BarItem::Browser, BarItem::RotL, BarItem::Crop, BarItem::Info, BarItem::Meta, BarItem::Analysis, BarItem::Film, BarItem::Fullscreen] {
                assert!(items.contains(&b) != hidden.contains(&b), "{avail}: {b:?}");
            }
        }
        // About 18 items at full width.
        assert!(all.iter().filter(|i| **i != BarItem::Sep).count() <= 18);
    }

    #[test]
    fn clamps_never_panic() {
        assert_eq!(safe_clamp(5.0, 0.0, -3.0), 0.0);
        assert_eq!(safe_clamp(5.0, 0.0, 2.0), 2.0);
        assert_eq!(safe_clamp(-1.0, 0.0, 2.0), 0.0);
        assert!(safe_clamp(1.0, f32::NAN, f32::NAN).is_finite());
    }

    #[test]
    fn preload_set_respects_memory_budget() {
        let mut v = Viewer::new();
        v.list = ["a", "b", "c", "d"].iter().map(|n| PathBuf::from(format!("Z:/lumen-test/{n}.png"))).collect();
        v.index = 1;
        let mut l = crate::loader::Loader::new(egui::Context::default(), 1);
        // Current size unknown yet: only the next image is preloaded.
        assert_eq!(v.preload_set(&l, true), vec![v.list[1].clone(), v.list[2].clone()]);
        let rgba = RgbaImage::new(10, 10); // 400 bytes
        l.insert(&v.list[1], crate::loader::LoadedImage { decoded: crate::decode::Decoded::from_rgba(rgba.clone(), "t"), pyramid: vec![Arc::new(rgba)], load_ms: 0, file_size: 0, modified: None });
        l.budget_bytes = 10_000;
        assert_eq!(v.preload_set(&l, true).len(), 4);
        // Room for the current image plus one neighbour of the same size.
        l.budget_bytes = 1000;
        assert_eq!(v.preload_set(&l, true), vec![v.list[1].clone(), v.list[2].clone()]);
        l.budget_bytes = 500;
        assert_eq!(v.preload_set(&l, true), vec![v.list[1].clone()]);
        assert_eq!(v.preload_set(&l, false), vec![v.list[1].clone()]);
        // protected_paths falls back to the current image before any request.
        assert_eq!(v.protected_paths(), vec![v.list[1].clone()]);
    }

    #[test]
    fn preload_follows_the_direction_of_travel() {
        let mut v = Viewer::new();
        v.list = ["a", "b", "c", "d", "e", "f", "g"].iter().map(|n| PathBuf::from(format!("Z:/lumen-test/{n}.png"))).collect();
        v.index = 3;
        let mut l = crate::loader::Loader::new(egui::Context::default(), 1);
        let rgba = RgbaImage::new(10, 10); // 400 bytes
        l.insert(&v.list[3], crate::loader::LoadedImage { decoded: crate::decode::Decoded::from_rgba(rgba.clone(), "t"), pyramid: vec![Arc::new(rgba)], load_ms: 0, file_size: 0, modified: None });
        l.budget_bytes = 10_000;
        let at = |v: &Viewer, i: &[usize]| i.iter().map(|&i| v.list[i].clone()).collect::<Vec<_>>();
        // Forward (the default): three ahead, then one behind.
        assert_eq!(v.preload_set(&l, true), at(&v, &[3, 4, 5, 6, 2]));
        // Stepping back turns it around.
        v.index = 4;
        assert!(v.step(-1, false, FitMode::FitLarge));
        assert_eq!(v.index, 3);
        assert_eq!(v.preload_set(&l, true), at(&v, &[3, 2, 1, 0, 4]));
        // A jump (Home, End) keeps the direction.
        v.index = 0;
        assert!(v.step(3, false, FitMode::FitLarge));
        assert_eq!(v.preload_set(&l, true), at(&v, &[3, 2, 1, 0, 4]));
        // Room for the current image plus two: the nearest ones ahead.
        l.budget_bytes = 1200;
        assert_eq!(v.preload_set(&l, true), at(&v, &[3, 2, 1]));
    }

    #[test]
    fn quick_preview_size_is_what_the_fit_fills() {
        let screen = Vec2::new(2560.0, 1440.0);
        // 12 MP phone photo: 1920 px wide when fitted, so a 1/2 JPEG decode serves.
        assert_eq!(preview_side(Some((4000, 3000)), screen), 1920);
        // Portrait.
        assert_eq!(preview_side(Some((3000, 4000)), screen), 1440);
        // Smaller than the screen: its own size (the decoder refuses then).
        assert_eq!(preview_side(Some((800, 600)), screen), 800);
        assert_eq!(preview_side(None, screen), 2560);
        assert_eq!(preview_side(Some((0, 0)), screen), 2560);
    }

    #[test]
    fn many_paths_replaced_at_once() {
        let p = |n: &str| PathBuf::from(format!("Z:/lumen-test/{n}.png"));
        let mut v = Viewer::new();
        v.list = vec![p("a"), p("b"), p("c")];
        v.edit = Some(EditSession::new(p("b"), Arc::new(RgbaImage::new(1, 1))));
        // a and b swap names; c is left alone.
        v.replace_paths(&[(p("a"), p("b")), (p("b"), p("a"))]);
        assert_eq!(v.list, vec![p("b"), p("a"), p("c")]);
        assert_eq!(v.edit.as_ref().map(|e| e.path.clone()), Some(p("a")));
    }

    fn view() -> Rect {
        Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(1000.0, 600.0))
    }

    #[test]
    fn edge_detection() {
        let v = view();
        assert_eq!(edge_at(v, Pos2::new(500.0, 2.0), 6.0), Some(Edge::Top));
        assert_eq!(edge_at(v, Pos2::new(997.0, 300.0), 6.0), Some(Edge::Right));
        assert_eq!(edge_at(v, Pos2::new(1000.0, 300.0), 6.0), Some(Edge::Right));
        assert_eq!(edge_at(v, Pos2::new(0.0, 300.0), 6.0), Some(Edge::Left));
        assert_eq!(edge_at(v, Pos2::new(500.0, 598.0), 6.0), Some(Edge::Bottom));
        assert_eq!(edge_at(v, Pos2::new(500.0, 300.0), 6.0), None);
        assert_eq!(edge_at(v, Pos2::new(500.0, 7.0), 6.0), None);
        // Corner: the nearer edge wins.
        assert_eq!(edge_at(v, Pos2::new(1.0, 4.0), 6.0), Some(Edge::Left));
        assert_eq!(edge_at(v, Pos2::new(5.0, 1.0), 6.0), Some(Edge::Top));
        // Outside the view.
        assert_eq!(edge_at(v, Pos2::new(500.0, -20.0), 6.0), None);
        assert_eq!(edge_at(Rect::NOTHING, Pos2::ZERO, 6.0), None);
    }

    #[test]
    fn wheel_nav_mouse_steps_per_notch() {
        let mut w = WheelNav::default();
        assert_eq!(w.feed(-40.0, false, 0.0), -1);
        assert_eq!(w.feed(-40.0, false, 0.05), -1);
        assert_eq!(w.feed(-40.0, false, 0.10), -1);
        // Direction change steps immediately.
        assert_eq!(w.feed(40.0, false, 0.15), 1);
        // Two notches in one frame still give one step (no burst).
        let mut w = WheelNav::default();
        assert_eq!(w.feed(-80.0, false, 0.0), -1);
        assert_eq!(w.feed(0.0, false, 0.01), 0);
    }

    #[test]
    fn wheel_nav_touchpad_steps_once_per_swipe() {
        let mut w = WheelNav::default();
        let mut steps = 0;
        let mut t = 0.0;
        // A long smooth swipe: 60 frames of 8 points.
        for _ in 0..60 {
            steps += w.feed(-8.0, true, t);
            t += 0.016;
        }
        assert_eq!(steps, -1);
        // After a pause a new swipe steps again.
        t += 0.5;
        let mut steps = 0;
        for _ in 0..20 {
            steps += w.feed(-8.0, true, t);
            t += 0.016;
        }
        assert_eq!(steps, -1);
        // Small jitter never navigates.
        let mut w = WheelNav::default();
        assert_eq!(w.feed(3.0, true, 0.0) + w.feed(-3.0, true, 0.02) + w.feed(2.0, true, 0.04), 0);
    }

    #[test]
    fn precise_scroll_classification() {
        use egui::MouseWheelUnit as U;
        assert!(!is_precise_scroll(U::Line, Vec2::new(0.0, 1.0)));
        assert!(!is_precise_scroll(U::Line, Vec2::new(0.0, -3.0)));
        assert!(is_precise_scroll(U::Line, Vec2::new(0.0, 0.25)));
        assert!(is_precise_scroll(U::Line, Vec2::new(0.0, 1.4)));
        assert!(is_precise_scroll(U::Line, Vec2::new(0.5, 0.0)));
        assert!(is_precise_scroll(U::Point, Vec2::new(0.0, 40.0)));
        assert!(!is_precise_scroll(U::Page, Vec2::new(0.0, 1.0)));
    }

    #[test]
    fn locked_center_keeps_relative_position() {
        assert_eq!(locked_center(Vec2::new(0.25, 0.5), (4000, 3000)), Vec2::new(1000.0, 1500.0));
        assert_eq!(locked_center(Vec2::new(1.5, -1.0), (100, 50)), Vec2::new(100.0, 0.0));
    }

    #[test]
    fn lock_zoom_keeps_view_across_steps() {
        let mut v = Viewer::new();
        v.list = vec![PathBuf::from("a.jpg"), PathBuf::from("b.jpg"), PathBuf::from("c.jpg")];
        v.view_img = (2000, 1000);
        v.auto_fit = None;
        v.zoom = 2.0;
        v.center = Vec2::new(500.0, 250.0);
        assert!(v.toggle_lock_zoom());
        v.step(1, false, FitMode::FitLarge);
        assert_eq!(v.index, 1);
        assert!(v.auto_fit.is_none());
        let (z, n) = v.pending_lock.unwrap();
        assert_eq!(z, 2.0);
        assert_eq!(n, Vec2::new(0.25, 0.25));
        // Stepping again before the image loaded keeps the original lock.
        v.go_to(2, FitMode::FitLarge);
        assert_eq!(v.pending_lock.unwrap(), (2.0, Vec2::new(0.25, 0.25)));
        // Unlocked: back to fit.
        v.toggle_lock_zoom();
        v.step(-1, false, FitMode::FitLarge);
        assert_eq!(v.auto_fit, Some(FitMode::FitLarge));
        assert!(v.pending_lock.is_none());
        // Locked but fitted: stays fitted.
        v.toggle_lock_zoom();
        v.step(-1, false, FitMode::FitAlways);
        assert_eq!(v.auto_fit, Some(FitMode::FitAlways));
    }

    #[test]
    fn sane_zoom_rejects_bad_values() {
        assert_eq!(sane_zoom(f32::NAN), 1.0);
        assert_eq!(sane_zoom(0.0), 1.0);
        assert_eq!(sane_zoom(-2.0), 1.0);
        assert_eq!(sane_zoom(f32::INFINITY), 1.0);
        assert_eq!(sane_zoom(0.5), 0.5);
        assert_eq!(sane_zoom(1000.0), 64.0);
        let v = Viewer::new();
        assert_eq!(v.fit_zoom(FitMode::FitAlways, (100, 100), Vec2::ZERO, 1.0), 1.0);
    }

    #[test]
    fn animation_deadlines_do_not_drift() {
        let t0 = Instant::now();
        let d = |_| Duration::from_millis(100);
        // Rendered 7 ms late: the next deadline still lands on the 100 ms grid.
        let (f, next) = advance_animation(0, t0 + Duration::from_millis(100), t0 + Duration::from_millis(107), d, 3);
        assert_eq!(f, 1);
        assert_eq!(next, t0 + Duration::from_millis(200));
        // Wraps around.
        assert_eq!(advance_animation(2, t0, t0, d, 3).0, 0);
        // Far behind (window was hidden): resync rather than fast-forward.
        let now = t0 + Duration::from_secs(5);
        let (_, next) = advance_animation(0, t0, now, d, 3);
        assert_eq!(next, now + Duration::from_millis(100));
    }
}

/// Drag payload of a filmstrip thumbnail: its index in the viewer list.
struct FilmDrag(usize);

/// At most this many files are waiting for the filmstrip's stat worker at once
/// (the nearest are asked for first; scrolling on asks for the next ones).
const FILM_STATS_IN_FLIGHT: usize = 24;
/// File stats are kept for the files of the list and this many others.
const FILM_STATS_SLACK: usize = 1024;

/// A file's size and modification time.
type FileStat = (u64, Option<std::time::SystemTime>);

/// File sizes and dates for thumbnail keys. The filmstrip has them looked up
/// on a worker thread; stats of files that left the list are dropped.
#[derive(Default)]
struct FileStats {
    map: std::collections::HashMap<PathBuf, FileStat>,
    /// The worker: where to send paths, where its answers arrive (started on first use).
    worker: Option<(crossbeam_channel::Sender<PathBuf>, Receiver<(PathBuf, FileStat)>)>,
    /// Paths sent to the worker and not answered yet.
    asked: std::collections::HashSet<PathBuf>,
}

impl FileStats {
    fn stat(path: &Path) -> FileStat {
        std::fs::metadata(path).map(|m| (m.len(), m.modified().ok())).unwrap_or((0, None))
    }

    fn get(&self, path: &Path) -> Option<FileStat> {
        self.map.get(path).copied()
    }

    /// The stat of `path`, read now when it is not known.
    fn get_or_stat(&mut self, path: &Path) -> FileStat {
        *self.map.entry(path.to_path_buf()).or_insert_with(|| Self::stat(path))
    }

    fn remove(&mut self, path: &Path) {
        self.map.remove(path);
        // An answer on its way may be older than the change.
        self.asked.remove(path);
    }

    /// Have the worker look up `path` (unless enough are waiting already).
    fn request(&mut self, path: &Path, ctx: &egui::Context) {
        if self.asked.len() >= FILM_STATS_IN_FLIGHT || self.asked.contains(path) {
            return;
        }
        let (tx, _) = self.worker.get_or_insert_with(|| {
            let (tx, jobs) = crossbeam_channel::unbounded::<PathBuf>();
            let (done, rx) = crossbeam_channel::unbounded();
            let ctx = ctx.clone();
            let _ = std::thread::Builder::new().name("lumen-film-stat".into()).spawn(move || {
                // Ends when the viewer (holding the sender) is gone.
                for p in jobs {
                    let st = FileStats::stat(&p);
                    if done.send((p, st)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
            (tx, rx)
        });
        if tx.send(path.to_path_buf()).is_ok() {
            self.asked.insert(path.to_path_buf());
        }
    }

    /// Take in the worker's answers.
    fn poll(&mut self) {
        let Some((_, rx)) = &self.worker else { return };
        while let Ok((p, st)) = rx.try_recv() {
            if self.asked.remove(&p) {
                self.map.insert(p, st);
            }
        }
    }

    /// Drop the stats of files not in `list` once there are many of them.
    fn trim(&mut self, list: &[PathBuf]) {
        if self.map.len() > list.len() + FILM_STATS_SLACK {
            let keep: std::collections::HashSet<&PathBuf> = list.iter().collect();
            self.map.retain(|p, _| keep.contains(p));
        }
    }
}
/// Space between filmstrip cells.
const FILM_GAP: f32 = 6.0;

#[derive(Clone, Copy)]
enum FilmThumb {
    Ready(egui::TextureId, Vec2),
    Failed,
    Pending,
}

/// Where the filmstrip's cells are, kept between frames so a frame only looks
/// at the cells in view. Cells out of view keep the aspect last known for them
/// (their thumbnail's, else the pixel size, else 4:3).
#[derive(Clone, Default)]
struct FilmLayout {
    /// The list this was built for.
    list: Vec<PathBuf>,
    h: f32,
    /// Per cell: aspect (width / height), left edge and width, in points.
    aspect: Vec<f32>,
    x: Vec<f32>,
    w: Vec<f32>,
    /// Aspects of thumbnails seen, by file (a rearranged list keeps them).
    known: std::collections::HashMap<PathBuf, f32>,
}

impl FilmLayout {
    fn cell_width(h: f32, aspect: f32) -> f32 {
        (h * aspect).clamp(40.0, 96.0)
    }

    /// Follow `list` (rebuilt when it changed) and the cell height `h`; `guess`
    /// gives the aspect of a file without a known thumbnail.
    fn sync(&mut self, list: &[PathBuf], h: f32, guess: impl Fn(&PathBuf) -> Option<f32>) {
        if self.list.as_slice() != list {
            if self.known.len() > 4 * list.len() + 1000 {
                let current: std::collections::HashSet<&PathBuf> = list.iter().collect();
                self.known.retain(|p, _| current.contains(p));
            }
            self.list = list.to_vec();
            self.aspect = list.iter().map(|p| self.known.get(p).copied().or_else(|| guess(p)).unwrap_or(4.0 / 3.0)).collect();
            self.h = f32::NAN;
        }
        if self.h != h {
            self.h = h;
            self.w = self.aspect.iter().map(|&a| Self::cell_width(h, a)).collect();
            self.x = vec![0.0; self.w.len()];
            self.relayout_from(0);
        }
    }

    /// Recompute the left edges from cell `i` on.
    fn relayout_from(&mut self, i: usize) {
        let mut x = if i == 0 { 0.0 } else { self.x[i - 1] + self.w[i - 1] + FILM_GAP };
        for j in i..self.w.len() {
            self.x[j] = x;
            x += self.w[j] + FILM_GAP;
        }
    }

    fn total(&self) -> f32 {
        match (self.x.last(), self.w.last()) {
            (Some(x), Some(w)) => x + w,
            _ => 0.0,
        }
    }

    /// Cells overlapping `lo..=hi` (content coordinates).
    fn range(&self, lo: f32, hi: f32) -> std::ops::Range<usize> {
        let first = |n: usize, pred: &dyn Fn(usize) -> bool| {
            let (mut a, mut b) = (0, n);
            while a < b {
                let m = (a + b) / 2;
                if pred(m) {
                    a = m + 1;
                } else {
                    b = m;
                }
            }
            a
        };
        let n = self.x.len();
        let start = first(n, &|i| self.x[i] + self.w[i] < lo);
        let end = first(n, &|i| self.x[i] <= hi);
        start..end.max(start)
    }

    /// Set cell `i`'s aspect; true when its width changed (call `relayout_from`).
    fn set_aspect(&mut self, i: usize, aspect: f32) -> bool {
        if self.aspect[i] == aspect {
            return false;
        }
        self.aspect[i] = aspect;
        let w = Self::cell_width(self.h, aspect);
        let changed = self.w[i] != w;
        self.w[i] = w;
        changed
    }
}

#[cfg(test)]
mod film_tests {
    use super::*;

    fn list(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| PathBuf::from(format!(r"C:\Photos\IMG_{i:05}.jpg"))).collect()
    }

    #[test]
    fn only_cells_in_view_are_touched() {
        let l = list(10_000);
        let mut f = FilmLayout::default();
        // Every tenth file is a known portrait (40 pt), the rest 4:3 (85.3 pt).
        f.sync(&l, 64.0, |p| p.to_string_lossy().ends_with("0.jpg").then_some(0.5));
        let w43 = 64.0 * 4.0 / 3.0;
        assert_eq!(f.w[0], 40.0);
        assert!((f.w[1] - w43).abs() < 1e-4);
        assert!((f.x[2] - (40.0 + w43 + 2.0 * FILM_GAP)).abs() < 1e-3);
        let total: f64 = f.w.iter().map(|&w| w as f64).sum::<f64>() + FILM_GAP as f64 * 9_999.0;
        assert!((f.total() as f64 - total).abs() < total * 1e-4, "{} vs {total}", f.total());
        let r = f.range(50_000.0, 51_200.0);
        assert!(r.len() < 20, "{r:?}");
        assert!(f.x[r.start] + f.w[r.start] >= 50_000.0 && f.x[r.start] <= 50_000.0 + f.w[r.start] + FILM_GAP);
        assert!(f.x[r.end - 1] <= 51_200.0 && (r.end == l.len() || f.x[r.end] > 51_200.0));
        assert_eq!(f.range(-100.0, -1.0).len(), 0);
        assert_eq!(f.range(f.total() + 10.0, f.total() + 100.0).len(), 0);
        assert_eq!(FilmLayout::default().range(0.0, 100.0), 0..0);
    }

    #[test]
    fn a_new_aspect_moves_only_later_cells() {
        let l = list(50);
        let mut f = FilmLayout::default();
        f.sync(&l, 64.0, |_| None);
        let before = f.x.clone();
        assert!(f.set_aspect(10, 1.5));
        assert!(!f.set_aspect(10, 1.5), "unchanged");
        f.relayout_from(10);
        assert_eq!(f.x[..11], before[..11]);
        assert!((f.x[11] - (before[11] + 96.0 - 64.0 * 4.0 / 3.0)).abs() < 1e-3);
        // Clamped widths do not move anything.
        assert!(f.set_aspect(20, 3.0));
        assert!(!f.set_aspect(20, 4.0));
        // Known thumbnail aspects survive a rearranged list; a new height rescales.
        f.known.insert(l[10].clone(), 1.5);
        let mut moved = l.clone();
        moved.swap(0, 10);
        f.sync(&moved, 64.0, |_| None);
        assert_eq!(f.w[0], 96.0);
        f.sync(&moved, 32.0, |_| None);
        assert_eq!(f.w[0], 48.0);
        assert_eq!(f.w[1], 42.666668);
    }

    #[test]
    fn caption_camera_line() {
        let mut e = crate::meta::ExifSummary::default();
        let all = CaptionFields::default();
        assert_eq!(exif_caption(&e, &all), "");
        e.exposure = Some("1/120 s".into());
        e.aperture = Some("f/1.8".into());
        e.iso = Some("ISO 100".into());
        e.focal = Some("5.4 mm (26 mm eq.)".into());
        e.taken = Some("2026-03-12 14:05:09".into());
        e.taken_ts = chrono::NaiveDate::from_ymd_opt(2026, 3, 12).and_then(|d| d.and_hms_opt(14, 5, 9)).map(|n| n.and_utc().timestamp());
        e.camera = Some("Pixel 9".into());
        let sep = CAPTION_SEP;
        assert_eq!(exif_caption(&e, &all), format!("1/120 s{sep}f/1.8{sep}ISO 100{sep}5.4 mm (26 mm){sep}12 Mar 2026 14:05"));
        // Only the chosen fields, camera first.
        let f = CaptionFields { camera: true, aperture: false, focal: false, taken: false, ..all };
        assert_eq!(exif_caption(&e, &f), format!("Pixel 9{sep}1/120 s{sep}ISO 100"));
        // Odd exposure values are rounded; a bare ISO number gets its name.
        e.exposure = Some("1/41.1522633744856 s".into());
        e.iso = Some("400".into());
        e.taken_ts = None;
        let f = CaptionFields { exposure: true, iso: true, taken: true, aperture: false, focal: false, camera: false, lens: false };
        assert_eq!(exif_caption(&e, &f), format!("1/41 s{sep}ISO 400{sep}2026-03-12 14:05:09"));
        e.focal = Some("26 mm (35mm eq.)".into());
        let f = CaptionFields { focal: true, exposure: false, iso: false, taken: false, aperture: false, camera: false, lens: false };
        assert_eq!(exif_caption(&e, &f), "26 mm (35 mm)");
    }

    #[test]
    fn info_panel_fits_small_windows() {
        // At most 40% of the window; never below 220 unless the window is tiny.
        assert_eq!(info_panel_range(1920.0), (220.0, 520.0));
        assert_eq!(info_panel_range(1000.0), (220.0, 400.0));
        let (lo, hi) = info_panel_range(640.0);
        assert!(hi <= 256.0 && lo <= hi);
        let (lo, hi) = info_panel_range(f32::NAN);
        assert!(lo <= hi && hi.is_finite());
    }

    #[test]
    fn info_panel_hides_in_a_narrow_window_and_comes_back() {
        let mut v = Viewer::new();
        v.toggle_info();
        assert!(v.info_visible());
        // The window gets narrow: hidden, the choice kept.
        v.info_narrow = true;
        assert!(!v.info_visible() && v.show_info);
        // Wide again: back.
        v.info_narrow = false;
        assert!(v.info_visible());
        // Asked for in a narrow window: shown there.
        v.info_narrow = true;
        v.toggle_info();
        assert!(v.info_visible());
        v.toggle_info();
        assert!(!v.info_visible() && !v.show_info);
        v.info_narrow = false;
        assert!(!v.info_visible());
    }
}
