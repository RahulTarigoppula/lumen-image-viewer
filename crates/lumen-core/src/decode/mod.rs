//! Image decoding. Pure-Rust decoders handle the common formats; Windows Imaging
//! Component (WIC) handles everything else Windows has a codec for (HEIC, AVIF,
//! camera RAW, JPEG-XR, JPEG-XL, ...) and acts as a fallback when a native decode fails.

pub mod color;
pub mod ico;
pub mod metafile;
pub mod pcx;
pub mod pdf;
pub mod psd;
pub mod rawprev;
pub mod shellthumb;
pub mod svg;
pub mod wic;

use crate::formats;
use anyhow::{anyhow, Context as _, Result};
use image::{AnimationDecoder, DynamicImage, ImageDecoder, RgbaImage};
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone)]
pub struct AnimFrame {
    pub image: Arc<RgbaImage>,
    pub delay_ms: u32,
}

/// A fully decoded image, already oriented and converted to 8-bit sRGB RGBA
/// (straight alpha).
#[derive(Clone)]
pub struct Decoded {
    pub image: Arc<RgbaImage>,
    /// Present only for animations with more than one frame (frame 0 == `image`).
    pub frames: Option<Arc<Vec<AnimFrame>>>,
    pub has_alpha: bool,
    pub format: String,
    pub decoder: &'static str,
    pub color_info: String,
    pub icc_profile: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
    /// EXIF orientation that was applied to the pixels (1 = none).
    pub orientation: u8,
    /// Size of the source before orientation was applied.
    pub source_size: (u32, u32),
    /// Number of frames/pages in the file.
    pub frame_count: usize,
    /// Bits per channel of the source (8, 16 or 32). The pixels here are
    /// always 8-bit; callers can use this to warn before a lossy 8-bit re-save.
    pub bit_depth: u8,
}

impl Decoded {
    pub fn width(&self) -> u32 {
        self.image.width()
    }
    pub fn height(&self) -> u32 {
        self.image.height()
    }
    pub fn from_rgba(image: RgbaImage, format: &str) -> Decoded {
        let size = image.dimensions();
        let has_alpha = image_has_alpha(&image);
        Decoded {
            image: Arc::new(image),
            frames: None,
            has_alpha,
            format: format.to_string(),
            decoder: "Lumen",
            color_info: "sRGB".into(),
            icc_profile: None,
            exif: None,
            orientation: 1,
            source_size: size,
            frame_count: 1,
            bit_depth: 8,
        }
    }

    /// True when `frames` are document pages (TIFF / PDF / ICO sizes) rather than
    /// an animation: every frame has `delay_ms == 0`. The viewer should not
    /// auto-play these; step with , and . instead.
    pub fn is_paged(&self) -> bool {
        self.frames.as_ref().map(|f| f.iter().all(|f| f.delay_ms == 0)).unwrap_or(false)
    }
}

/// Upper bound for one decoded RGBA buffer (1.5 GB). Headers claiming more
/// are rejected before anything is allocated.
pub const MAX_DECODE_BYTES: u64 = 1536 * 1024 * 1024;

/// One readable line for a decode error: the anyhow chain without repeats
/// (image crate errors embed their source text, so `{:#}` printed it twice),
/// and "Format error decoding Png: ..." phrased for people.
pub fn friendly_error(e: &anyhow::Error) -> String {
    let mut parts: Vec<String> = Vec::new();
    for c in e.chain() {
        let m = c.to_string().trim().trim_end_matches('.').to_string();
        if m.is_empty() || parts.iter().any(|p| p.contains(&m)) {
            continue;
        }
        parts.push(m);
    }
    let mut s = parts.join(": ");
    if let Some(rest) = s.strip_prefix("Format error decoding ") {
        if let Some((fmt, detail)) = rest.split_once(':') {
            let detail = detail.trim().trim_end_matches('.');
            let detail = detail.strip_prefix("Invalid ").map(|d| d.to_lowercase()).unwrap_or_else(|| detail.to_lowercase());
            let detail = if detail.ends_with("signature") { "bad signature".to_string() } else { detail };
            s = format!("This file is not a valid {} image ({detail})", fmt.trim().to_uppercase());
        }
    }
    if !s.ends_with('.') {
        s.push('.');
    }
    s
}

pub fn too_large_msg(w: u32, h: u32) -> String {
    format!(
        "Image is too large to open ({w} x {h} pixels needs {:.1} GB; the limit is 1.5 GB)",
        w as f64 * h as f64 * 4.0 / (1u64 << 30) as f64
    )
}

/// Fail if a `w` x `h` RGBA8 buffer would exceed [`MAX_DECODE_BYTES`].
pub fn check_alloc(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 {
        return Err(anyhow!("Image has no pixels (0 x 0)"));
    }
    if w as u64 * h as u64 * 4 > MAX_DECODE_BYTES {
        return Err(anyhow!("{}", too_large_msg(w, h)));
    }
    Ok(())
}

/// Run a decoder that may panic on hostile input (third-party code).
pub fn guard<T>(what: &str, f: impl FnOnce() -> Result<T>) -> Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(_) => Err(anyhow!("The {what} decoder crashed on this file (it may be corrupt)")),
    }
}

thread_local! {
    static CANCEL: std::cell::RefCell<Option<Arc<AtomicBool>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` (decodes on this thread) so that they give up with an error once
/// `flag` is set. The flag is checked between the stages of a decode (after
/// reading the file, after decoding the pixels, after color conversion); a
/// stage that has started always runs to its end.
pub fn with_cancel<R>(flag: &Arc<AtomicBool>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<AtomicBool>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let prev = self.0.take();
            CANCEL.with(|c| *c.borrow_mut() = prev);
        }
    }
    let prev = CANCEL.with(|c| c.borrow_mut().replace(flag.clone()));
    let _restore = Restore(prev);
    f()
}

/// Err when the decode running on this thread is no longer wanted (see [`with_cancel`]).
pub(crate) fn check_cancel() -> Result<()> {
    if CANCEL.with(|c| c.borrow().as_ref().is_some_and(|f| f.load(Ordering::Relaxed))) {
        Err(anyhow!("Decode cancelled"))
    } else {
        Ok(())
    }
}

/// Decodes of images with at least this many pixels share a few slots (see
/// [`big_decode_permit`]): one such image needs gigabytes while it decodes.
pub const BIG_DECODE_PIXELS: u64 = 50_000_000;
/// At most this many big decodes run at once ...
const BIG_DECODE_SLOTS: usize = 2;
/// ... and together at most this many pixels (a bigger one runs alone).
const BIG_DECODE_BUDGET: u64 = 150_000_000;

struct BigDecodes {
    /// (decodes running, their total pixels).
    used: parking_lot::Mutex<(usize, u64)>,
    cv: parking_lot::Condvar,
}

static BIG_DECODES: BigDecodes = BigDecodes { used: parking_lot::const_mutex((0, 0)), cv: parking_lot::Condvar::new() };

/// Whether a big decode of `px` pixels may start while `running` others use `used` pixels.
fn big_decode_may_start(running: usize, used: u64, px: u64) -> bool {
    running == 0 || (running < BIG_DECODE_SLOTS && used + px <= BIG_DECODE_BUDGET)
}

/// Held while a big image decodes; dropping it lets the next one start.
pub struct BigDecodePermit(u64);

impl Drop for BigDecodePermit {
    fn drop(&mut self) {
        let mut used = BIG_DECODES.used.lock();
        used.0 -= 1;
        used.1 -= self.0;
        drop(used);
        BIG_DECODES.cv.notify_all();
    }
}

/// For a `w` x `h` decode of [`BIG_DECODE_PIXELS`] or more: wait until few
/// enough other big decodes run (the thumbnail threads would otherwise decode
/// several panoramas at once and run out of memory) and return the permit to
/// hold while decoding. None for smaller images. On a rayon pool thread it
/// never waits (decoders run rayon jobs themselves, and a pool thread blocked
/// here could hold up the very decode it waits for); it only counts.
pub fn big_decode_permit(w: u32, h: u32) -> Option<BigDecodePermit> {
    let px = w as u64 * h as u64;
    if px < BIG_DECODE_PIXELS {
        return None;
    }
    let may_wait = rayon::current_thread_index().is_none();
    let mut used = BIG_DECODES.used.lock();
    while may_wait && !big_decode_may_start(used.0, used.1, px) {
        BIG_DECODES.cv.wait(&mut used);
    }
    used.0 += 1;
    used.1 += px;
    Some(BigDecodePermit(px))
}

/// [`big_decode_permit`] for the file at `path` (its size read from the header).
pub fn big_decode_permit_for_file(path: &Path) -> Option<BigDecodePermit> {
    let (w, h) = stored_size(path)?;
    big_decode_permit(w, h)
}

/// Pixel size of a raster image as stored (before EXIF orientation), from its
/// header. None for vector and document formats (rendered at a bounded size).
fn stored_size(path: &Path) -> Option<(u32, u32)> {
    let ext = formats::ext_of(path);
    match ext.as_str() {
        "psd" | "psb" => psd::probe(&read_head(path, 26)?),
        "pcx" => pcx::probe(&read_head(path, 128)?),
        "svg" | "svgz" | "wmf" | "emf" | "pdf" | "ico" | "cur" => None,
        e if formats::NATIVE_EXTS.contains(&e) => image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok(),
        e if formats::WIC_EXTS.contains(&e) => wic::stored_size(path).ok(),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub struct DecodeOptions {
    pub color_manage: bool,
    pub animations: bool,
}

impl Default for DecodeOptions {
    fn default() -> Self {
        Self { color_manage: true, animations: true }
    }
}

pub fn image_has_alpha(img: &RgbaImage) -> bool {
    // Sample-based check is fast enough even for huge images (stride through rows).
    let raw = img.as_raw();
    let step = if raw.len() > 64 * 1024 * 1024 { 4 * 7 } else { 4 };
    raw.iter().skip(3).step_by(step).any(|&a| a != 255)
}

/// Read the EXIF orientation (1..=8) from a raw EXIF blob.
pub fn exif_orientation(exif: &[u8]) -> u8 {
    let reader = exif::Reader::new();
    let Ok(parsed) = reader.read_raw(exif.to_vec()) else { return 1 };
    parsed
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .map(|v| v.clamp(1, 8) as u8)
        .unwrap_or(1)
}

/// Rotate / flip decoded pixels upright for an EXIF orientation (1..=8).
pub fn apply_orientation(img: RgbaImage, orientation: u8) -> RgbaImage {
    crate::imaging::orient(img, orientation)
}

fn format_name(f: image::ImageFormat) -> &'static str {
    use image::ImageFormat as F;
    match f {
        F::Png => "PNG",
        F::Jpeg => "JPEG",
        F::Gif => "GIF",
        F::WebP => "WebP",
        F::Pnm => "PNM",
        F::Tiff => "TIFF",
        F::Tga => "TGA",
        F::Dds => "DDS",
        F::Bmp => "BMP",
        F::Ico => "ICO",
        F::Hdr => "Radiance HDR",
        F::OpenExr => "OpenEXR",
        F::Farbfeld => "Farbfeld",
        F::Avif => "AVIF",
        F::Qoi => "QOI",
        _ => "Image",
    }
}

fn color_type_name(ct: image::ColorType) -> String {
    use image::ColorType as C;
    match ct {
        C::L8 => "Grayscale 8-bit".into(),
        C::La8 => "Grayscale+Alpha 8-bit".into(),
        C::Rgb8 => "RGB 8-bit".into(),
        C::Rgba8 => "RGBA 8-bit".into(),
        C::L16 => "Grayscale 16-bit".into(),
        C::La16 => "Grayscale+Alpha 16-bit".into(),
        C::Rgb16 => "RGB 16-bit".into(),
        C::Rgba16 => "RGBA 16-bit".into(),
        C::Rgb32F => "RGB 32-bit float".into(),
        C::Rgba32F => "RGBA 32-bit float".into(),
        other => format!("{other:?}"),
    }
}

/// Decode the full image at `path`. Never panics: third-party decoder panics
/// become errors.
pub fn decode_file(path: &Path, opts: DecodeOptions) -> Result<Decoded> {
    guard("image", || {
        let mut d = decode_file_inner(path, opts)?;
        if let Some(frames) = tiff_pages(path, &d, opts.color_manage) {
            d.frames = Some(frames);
        }
        Ok(d)
    })
}

/// [`decode_file`] for showing an image at once: a multi-page TIFF comes back
/// with its first page only (`frame_count` and `format` say how many pages it
/// has, see [`has_more_pages`]); [`decode_more_pages`] decodes the others once
/// the first is on screen.
pub fn decode_first_page(path: &Path, opts: DecodeOptions) -> Result<Decoded> {
    decode_first_page_with(path, opts, RAW_EMBEDDED.load(Ordering::Relaxed))
}

/// [`decode_first_page`] with the "RAW: show embedded JPEG" choice given:
/// Compare and the Workbench always develop the raw data (`raw_embedded`
/// false), whatever the viewer setting.
pub fn decode_first_page_with(path: &Path, opts: DecodeOptions, raw_embedded: bool) -> Result<Decoded> {
    guard("image", || {
        if raw_embedded && formats::is_raw_ext(&formats::ext_of(path)) {
            if let Some(d) = raw_embedded_jpeg(path, opts) {
                return Ok(d);
            }
            check_cancel()?;
        }
        decode_file_inner(path, opts)
    })
}

/// End of [`Decoded::format`] for a RAW file shown by its embedded JPEG.
pub const EMBEDDED_JPEG_SUFFIX: &str = "(embedded JPEG)";

/// A RAW file decoded from its embedded JPEG, not developed from the raw data.
pub fn is_embedded_jpeg(d: &Decoded) -> bool {
    d.format.ends_with(EMBEDDED_JPEG_SUFFIX)
}

/// Viewer setting "RAW: show embedded JPEG" (see [`set_raw_embedded`]).
static RAW_EMBEDDED: AtomicBool = AtomicBool::new(false);

/// Show camera RAW files in the viewer by their embedded JPEG (what the
/// camera showed, at once) instead of developing the raw data. Only
/// [`decode_first_page`] (the viewer) follows it; Compare, conversions and
/// edits always develop the raw data.
pub fn set_raw_embedded(on: bool) {
    RAW_EMBEDDED.store(on, Ordering::Relaxed);
}

/// Embedded JPEGs smaller than this are thumbnails, not a picture to view.
const RAW_EMBEDDED_MIN_SIDE: u32 = 1000;

/// The biggest JPEG a camera RAW file holds, decoded as its picture: the one
/// its TIFF structure points at, else the preview of Windows' RAW codec.
/// None when it has none of at least [`RAW_EMBEDDED_MIN_SIDE`] with the
/// image's aspect ratio.
fn raw_embedded_jpeg(path: &Path, opts: DecodeOptions) -> Option<Decoded> {
    let stored = wic::stored_size(path).ok();
    let fits = |w: u32, h: u32| w.max(h) >= RAW_EMBEDDED_MIN_SIDE && stored.is_none_or(|s| wic::same_aspect(s, (w, h)));
    let jpegs = rawprev::find_jpegs_in_file(path);
    let mut d = match rawprev::largest(&jpegs).filter(|j| fits(j.width, j.height)) {
        Some(j) => {
            let bytes = rawprev::read_jpeg(path, &j).ok()?;
            check_cancel().ok()?;
            decode_bytes(&bytes, "jpg", DecodeOptions { animations: false, ..opts }).ok()?
        }
        None => {
            let img = wic::decoder_preview(path, RAW_EMBEDDED_MIN_SIDE).ok()??;
            Decoded { decoder: "Windows (WIC)", ..Decoded::from_rgba(img, "") }
        }
    };
    // The JPEG is stored as the sensor saw it; the RAW file's EXIF says how to turn it.
    if d.orientation == 1 {
        let o = exif_orientation_from_file(path);
        if o != 1 {
            d.image = Arc::new(apply_orientation(Arc::unwrap_or_clone(d.image), o));
            d.orientation = o;
        }
    }
    d.format = format!("{} {EMBEDDED_JPEG_SUFFIX}", formats::ext_of(path).to_uppercase());
    d.frame_count = 1;
    Some(d)
}

/// True for a multi-page TIFF from [`decode_first_page`] whose other pages
/// are not decoded yet.
pub fn has_more_pages(d: &Decoded) -> bool {
    d.frames.is_none() && d.frame_count > 1 && d.format == format!("TIFF ({} pages)", d.frame_count)
}

/// All pages (as frames, page 1 first) of `d`, the first page of the
/// multi-page TIFF at `path` from [`decode_first_page`]. None when it has no
/// other pages, none could be decoded or the decode was cancelled (see
/// [`with_cancel`]: the flag is checked before every page).
pub fn decode_more_pages(path: &Path, d: &Decoded, color_manage: bool) -> Option<Arc<Vec<AnimFrame>>> {
    guard("TIFF", || Ok(tiff_pages(path, d, color_manage))).ok().flatten()
}

/// Read a whole file with clear messages for the common failure cases.
pub fn read_file(path: &Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).map_err(|e| {
        let why = match e.raw_os_error() {
            Some(32) | Some(33) => "the file is locked by another program".to_string(),
            Some(2) | Some(3) => "the file no longer exists".to_string(),
            Some(5) => "access is denied".to_string(),
            _ => e.to_string(),
        };
        anyhow!("Cannot read {}: {why}", path.display())
    })?;
    if bytes.is_empty() {
        return Err(anyhow!("The file is empty (0 bytes)"));
    }
    Ok(bytes)
}

fn decode_file_inner(path: &Path, opts: DecodeOptions) -> Result<Decoded> {
    let ext = formats::ext_of(path);
    if formats::WIC_EXTS.contains(&ext.as_str()) {
        if std::fs::metadata(path).map(|m| m.len() == 0).unwrap_or(false) {
            return Err(anyhow!("The file is empty (0 bytes)"));
        }
        return wic::decode_full(path, opts.color_manage).with_context(|| missing_codec_hint(&ext));
    }
    let bytes = read_file(path)?;
    check_cancel()?;
    if let Some(res) = decode_special(&bytes, &ext, Some(path), opts) {
        return res;
    }
    // zune-jpeg silently mis-decodes baseline JPEGs whose components are stored
    // in separate scans (written by some encoders); Windows' decoder is correct.
    if jpeg_is_noninterleaved_baseline(&bytes) {
        if let Ok(d) = wic::decode_full(path, opts.color_manage) {
            return Ok(d);
        }
        check_cancel()?;
    }
    let mut d = match decode_bytes(&bytes, &ext, opts) {
        Ok(d) => d,
        Err(native_err) => {
            check_cancel()?;
            match wic::decode_full(path, opts.color_manage) {
                Ok(d) => d,
                Err(_) => return Err(native_err),
            }
        }
    };
    check_cancel()?;
    // Multi-page TIFF: the page count now, the other pages in `tiff_pages`.
    if opts.animations && d.frames.is_none() && (matches!(ext.as_str(), "tif" | "tiff") || d.format.starts_with("TIFF")) {
        if let Some(n) = wic::frame_count(path).ok().filter(|&n| n > 1) {
            d.frame_count = n;
            d.format = format!("TIFF ({n} pages)");
        }
    }
    Ok(d)
}

/// Multi-page TIFF: pages 1..N as frames (delay 0 = pages, no auto-play),
/// page 1 being `d`, as far as they fit the memory budget. None when `d` has
/// no pages left to decode.
fn tiff_pages(path: &Path, d: &Decoded, color_manage: bool) -> Option<Arc<Vec<AnimFrame>>> {
    if !has_more_pages(d) {
        return None;
    }
    let budget = MAX_DECODE_BYTES.saturating_sub(d.image.as_raw().len() as u64);
    let rest = wic::decode_frames(path, 1, d.frame_count, color_manage, budget).ok()?;
    if rest.is_empty() {
        return None;
    }
    let mut frames = Vec::with_capacity(rest.len() + 1);
    frames.push(AnimFrame { image: d.image.clone(), delay_ms: 0 });
    frames.extend(rest.into_iter().map(|img| AnimFrame { image: Arc::new(img), delay_ms: 0 }));
    Some(Arc::new(frames))
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let text = String::from_utf8_lossy(head);
    let t = text.trim_start_matches('\u{feff}').trim_start();
    (t.starts_with("<?xml") || t.starts_with("<svg") || t.starts_with("<!--") || t.starts_with("<!DOCTYPE svg")) && text.contains("<svg")
}

/// Formats handled outside the image crate (by content sniffing first, then
/// by extension). Returns None when `bytes` is none of them.
fn decode_special(bytes: &[u8], ext: &str, path: Option<&Path>, opts: DecodeOptions) -> Option<Result<Decoded>> {
    if bytes.is_empty() {
        return Some(Err(anyhow!("The file is empty (0 bytes)")));
    }
    if psd::is_psd(bytes) {
        return Some(guard("PSD", || psd::decode(bytes, opts.color_manage)));
    }
    if bytes.starts_with(b"%PDF-") || (ext == "pdf" && pdf::is_pdf(bytes)) {
        return Some(guard("PDF", || pdf::decode(bytes, opts.animations)));
    }
    if metafile::is_emf(bytes) || (matches!(ext, "wmf" | "emf") && metafile::is_wmf(bytes)) || bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        return Some(guard("metafile", || metafile::decode(bytes)));
    }
    if matches!(ext, "svg" | "svgz") || looks_like_svg(bytes) {
        return Some(guard("SVG", || svg::decode(bytes, path)));
    }
    if ext == "pcx" {
        return Some(guard("PCX", || pcx::decode(bytes)));
    }
    if matches!(ext, "ico" | "cur") && ico::is_ico(bytes) {
        return Some(guard("icon", || ico::decode(bytes)));
    }
    match ext {
        "psd" | "psb" => Some(Err(anyhow!("Not a valid Photoshop file"))),
        "pdf" => Some(Err(anyhow!("Not a valid PDF file"))),
        "wmf" | "emf" => Some(Err(anyhow!("Not a valid Windows metafile"))),
        _ => None,
    }
}

pub fn missing_codec_hint(ext: &str) -> String {
    match ext {
        "heic" | "heif" | "hif" => "No HEIF codec found. Install \"HEIF Image Extensions\" and \"HEVC Video Extensions\" from the Microsoft Store.".into(),
        "avif" => "No AVIF codec found. Install \"AV1 Video Extension\" from the Microsoft Store.".into(),
        "jxl" => "No JPEG XL codec found. Install the \"JPEG XL Image Extension\" from the Microsoft Store.".into(),
        e if formats::is_raw_ext(e) => "No RAW codec found. Install \"Raw Image Extension\" from the Microsoft Store.".into(),
        _ => "Windows has no decoder for this format.".into(),
    }
}

/// Decode an in-memory image. `ext` is a hint used when the content is not
/// recognisable on its own.
pub fn decode_bytes(bytes: &[u8], ext: &str, opts: DecodeOptions) -> Result<Decoded> {
    if let Some(res) = decode_special(bytes, ext, None, opts) {
        return res;
    }
    guard("image", || decode_bytes_native(bytes, ext, opts))
}

fn decode_bytes_native(bytes: &[u8], ext: &str, opts: DecodeOptions) -> Result<Decoded> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader
        .format()
        .or_else(|| image::ImageFormat::from_extension(ext))
        .ok_or_else(|| anyhow!("Unrecognised image format"))?;

    // Frames of an animation too big to play: only the first is decoded, below.
    let mut first_of = 0;
    if opts.animations {
        match try_decode_animation(bytes, format)? {
            Animation::Done(anim) => return Ok(anim),
            Animation::TooBig(n) => first_of = n,
            Animation::Still => {}
        }
    }

    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.no_limits();
    if format == image::ImageFormat::Gif {
        reader.limits(gif_limits());
    }
    let mut decoder = reader.into_decoder()?;
    let icc = decoder.icc_profile().ok().flatten();
    let exif = decoder.exif_metadata().ok().flatten();
    let orientation = exif.as_deref().map(exif_orientation).unwrap_or(1);
    let color_type = decoder.color_type();
    let (sw, sh) = decoder.dimensions();
    check_alloc(sw, sh)?;
    // The decoder's own buffer (16-bit / float) plus our RGBA8 copy.
    if decoder.total_bytes().saturating_add(sw as u64 * sh as u64 * 4) > 2 * MAX_DECODE_BYTES {
        return Err(anyhow!("{}", too_large_msg(sw, sh)));
    }
    let bit_depth = (color_type.bits_per_pixel() / color_type.channel_count().max(1) as u16).clamp(1, 32) as u8;
    let dynimg = DynamicImage::from_decoder(decoder)?;
    check_cancel()?;
    let has_alpha_channel = color_type.has_alpha();
    let mut rgba = to_rgba8(dynimg);
    let mut color_info = color_type_name(color_type);

    if opts.color_manage {
        if let Some(profile) = icc.as_deref() {
            match color::to_srgb_in_place(&mut rgba, profile) {
                color::Outcome::Converted(name) => color_info = format!("{color_info} · {name} → sRGB"),
                color::Outcome::AlreadySrgb => color_info = format!("{color_info} · sRGB"),
                color::Outcome::Unsupported => color_info = format!("{color_info} · ICC (unmanaged)"),
            }
            check_cancel()?;
        }
    }
    let rgba = apply_orientation(rgba, orientation);
    let has_alpha = has_alpha_channel && image_has_alpha(&rgba);
    let (format, frame_count) = if first_of > 1 {
        (format!("{} (animated, {first_of} frames, too large to play: first frame shown)", format_name(format)), first_of)
    } else {
        (format_name(format).to_string(), 1)
    };
    Ok(Decoded {
        image: Arc::new(rgba),
        frames: None,
        has_alpha,
        format,
        decoder: "Native",
        color_info,
        icc_profile: icc,
        exif,
        orientation,
        source_size: (sw, sh),
        frame_count,
        bit_depth: bit_depth.max(8),
    })
}

/// HDR / 16-bit / float images are tonemapped down to 8-bit sRGB for display.
fn to_rgba8(img: DynamicImage) -> RgbaImage {
    match img {
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
            // Simple Reinhard-ish tonemap for HDR content, then sRGB encode.
            let f = img.to_rgba32f();
            let (w, h) = f.dimensions();
            let mut out = RgbaImage::new(w, h);
            for (o, p) in out.pixels_mut().zip(f.pixels()) {
                let map = |v: f32| {
                    let v = v.max(0.0);
                    let t = v / (1.0 + v * 0.25);
                    let s = if t <= 0.0031308 { 12.92 * t } else { 1.055 * t.powf(1.0 / 2.4) - 0.055 };
                    (s.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                };
                o.0 = [map(p.0[0]), map(p.0[1]), map(p.0[2]), (p.0[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8];
            }
            out
        }
        // The common 8-bit cases (JPEG, PNG) without the generic per-pixel conversion.
        DynamicImage::ImageRgb8(rgb) => expand_to_rgba::<3>(rgb.width(), rgb.height(), rgb.as_raw(), |p| [p[0], p[1], p[2], 255]),
        DynamicImage::ImageLuma8(l) => expand_to_rgba::<1>(l.width(), l.height(), l.as_raw(), |p| [p[0], p[0], p[0], 255]),
        other => other.into_rgba8(),
    }
}

/// Convert packed `N`-channel 8-bit pixels to RGBA with `f`, in parallel blocks.
fn expand_to_rgba<const N: usize>(w: u32, h: u32, src: &[u8], f: impl Fn(&[u8; N]) -> [u8; 4] + Sync) -> RgbaImage {
    use rayon::prelude::*;
    const BLOCK: usize = 16 * 1024;
    let n = w as usize * h as usize;
    let mut out = vec![0u8; n * 4];
    out.par_chunks_mut(BLOCK * 4).zip(src[..n * N].par_chunks(BLOCK * N)).for_each(|(o, i)| {
        for (q, p) in o.as_chunks_mut::<4>().0.iter_mut().zip(i.as_chunks::<N>().0) {
            *q = f(p);
        }
    });
    RgbaImage::from_raw(w, h, out).expect("buffer size matches")
}

/// What [`try_decode_animation`] made of a file.
enum Animation {
    /// Its frames (or its only one).
    Done(Decoded),
    /// Not an animation: decode it as a still image.
    Still,
    /// An animation of this many frames whose canvas is too big to hold
    /// several of them (see [`animation_frame_cap`]): decode the first frame
    /// as a still image.
    TooBig(usize),
}

/// How many frames of a `w` x `h` animation are kept: every frame is a whole
/// canvas of RGBA, and the decoder works in about two more, all within
/// [`MAX_DECODE_BYTES`]. None when fewer than two fit.
fn animation_frame_cap(w: u32, h: u32) -> Option<usize> {
    // A frame's bookkeeping counts too (many frames of a tiny canvas).
    let frame = w as u64 * h as u64 * 4 + 256;
    let cap = (MAX_DECODE_BYTES / frame).saturating_sub(2);
    (cap >= 2).then_some(cap as usize)
}

/// Limits for the GIF decoder: a frame may claim up to 65535 x 65535 pixels
/// whatever the canvas size, so its buffer is checked before it is allocated
/// (a failed allocation aborts instead of returning an error).
fn gif_limits() -> image::Limits {
    let mut limits = image::Limits::no_limits();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits
}

/// Frames of an animated GIF, APNG or WebP, counted from the file's structure
/// (nothing is decoded); 0 when it cannot be told.
fn animation_frame_count(b: &[u8], format: image::ImageFormat) -> usize {
    // The four bytes at `i`, when the file has them.
    let quad = |i: usize| i.checked_add(4).and_then(|end| b.get(i..end)).map(|s| [s[0], s[1], s[2], s[3]]);
    match format {
        image::ImageFormat::Gif => gif_frame_count(b),
        // APNG: the frame count of its acTL chunk (before the image data).
        image::ImageFormat::Png => {
            let mut i = 8usize;
            while let (Some(len), Some(kind)) = (quad(i), quad(i.saturating_add(4))) {
                match &kind {
                    b"acTL" => return quad(i + 8).map_or(0, |n| u32::from_be_bytes(n) as usize),
                    b"IDAT" => return 0,
                    _ => i = i.saturating_add(12).saturating_add(u32::from_be_bytes(len) as usize),
                }
            }
            0
        }
        // WebP: one ANMF chunk per frame.
        image::ImageFormat::WebP => {
            let (mut i, mut n) = (12usize, 0);
            while let (Some(kind), Some(size)) = (quad(i), quad(i.saturating_add(4))) {
                if &kind == b"ANMF" {
                    n += 1;
                }
                let size = u32::from_le_bytes(size) as usize;
                i = i.saturating_add(8).saturating_add(size + (size & 1));
            }
            n
        }
        _ => 0,
    }
}

/// Images in a GIF, counted from its blocks.
fn gif_frame_count(b: &[u8]) -> usize {
    if b.len() < 13 || !b.starts_with(b"GIF") {
        return 0;
    }
    // Size of the color table that follows a block with these flags.
    let table = |flags: u8| if flags & 0x80 != 0 { 3usize << ((flags & 7) + 1) } else { 0 };
    // Past the data sub-blocks starting at `i` and their terminator.
    let skip_blocks = |mut i: usize| -> Option<usize> {
        loop {
            let n = *b.get(i)? as usize;
            i += 1 + n;
            if n == 0 {
                return Some(i);
            }
        }
    };
    let mut i = 13 + table(b[10]);
    let mut frames = 0;
    loop {
        let next = match b.get(i) {
            // Extension: introducer, label, sub-blocks.
            Some(0x21) => skip_blocks(i + 2),
            // Image: descriptor, local color table, LZW code size, sub-blocks.
            Some(0x2C) => {
                let Some(&flags) = b.get(i + 9) else { return frames };
                frames += 1;
                skip_blocks(i + 10 + table(flags) + 1)
            }
            // Trailer (or something not understood).
            _ => None,
        };
        match next {
            Some(j) => i = j,
            None => return frames,
        }
    }
}

fn try_decode_animation(bytes: &[u8], format: image::ImageFormat) -> Result<Animation> {
    try_decode_animation_with(bytes, format, animation_frame_cap)
}

/// [`try_decode_animation`] with `cap` saying how many frames of a canvas size fit.
fn try_decode_animation_with(bytes: &[u8], format: image::ImageFormat, cap: fn(u32, u32) -> Option<usize>) -> Result<Animation> {
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
    let total = animation_frame_count(bytes, format);
    // Several frames do not fit: only the first, as a still image (a single
    // frame is decoded as a still image anyway).
    let too_big = || if total > 1 { Animation::TooBig(total) } else { Animation::Still };
    let (frames, max): (Vec<image::Frame>, usize) = match format {
        image::ImageFormat::Gif => {
            let mut dec = GifDecoder::new(Cursor::new(bytes))?;
            let (w, h) = dec.dimensions();
            check_alloc(w, h)?;
            let Some(max) = cap(w, h) else { return Ok(too_big()) };
            dec.set_limits(gif_limits())?;
            (collect_frames_limited(dec.into_frames(), max)?, max)
        }
        image::ImageFormat::Png => {
            let dec = PngDecoder::new(Cursor::new(bytes))?;
            if !dec.is_apng()? {
                return Ok(Animation::Still);
            }
            let (w, h) = dec.dimensions();
            check_alloc(w, h)?;
            let Some(max) = cap(w, h) else { return Ok(too_big()) };
            (collect_frames_limited(dec.apng()?.into_frames(), max)?, max)
        }
        image::ImageFormat::WebP => {
            let dec = WebPDecoder::new(Cursor::new(bytes))?;
            if !dec.has_animation() {
                return Ok(Animation::Still);
            }
            let (w, h) = dec.dimensions();
            check_alloc(w, h)?;
            let Some(max) = cap(w, h) else { return Ok(too_big()) };
            (collect_frames_limited(dec.into_frames(), max)?, max)
        }
        _ => return Ok(Animation::Still),
    };
    if frames.is_empty() {
        return Err(anyhow!("Animation contains no frames"));
    }
    let count = frames.len();
    // Stopped at the cap with frames left: say how many are shown.
    let truncated = count == max && total > count;
    let anim: Vec<AnimFrame> = frames
        .into_iter()
        .map(|f| {
            let (n, d) = f.delay().numer_denom_ms();
            let mut ms = if d == 0 { 100 } else { n / d.max(1) };
            // Browsers clamp tiny delays to 100ms; follow the same convention.
            if ms <= 10 {
                ms = 100;
            }
            AnimFrame { image: Arc::new(f.into_buffer()), delay_ms: ms }
        })
        .collect();
    let first = anim[0].image.clone();
    let size = first.dimensions();
    let has_alpha = anim.iter().take(4).any(|f| image_has_alpha(&f.image));
    let name = format_name(format);
    Ok(Animation::Done(Decoded {
        image: first,
        frames: if count > 1 { Some(Arc::new(anim)) } else { None },
        has_alpha,
        format: if truncated {
            format!("{name} (animated, first {count} of {total} frames)")
        } else if count > 1 {
            format!("{name} (animated)")
        } else {
            name.into()
        },
        decoder: "Native",
        color_info: "RGBA 8-bit".into(),
        icc_profile: None,
        exif: None,
        orientation: 1,
        source_size: size,
        frame_count: if truncated { total } else { count },
        bit_depth: 8,
    }))
}

/// Decode at most `max` frames, giving up between two frames once the decode
/// is no longer wanted (see [`with_cancel`]).
fn collect_frames_limited(mut frames: image::Frames<'_>, max: usize) -> Result<Vec<image::Frame>> {
    let mut out = Vec::new();
    while out.len() < max {
        check_cancel()?;
        match frames.next() {
            Some(f) => out.push(f?),
            None => break,
        }
    }
    Ok(out)
}

/// Decode a reduced-size version of the image whose longest side is at most
/// `max_side` (used for thumbnails and instant first-paint previews).
pub fn decode_thumbnail(path: &Path, max_side: u32) -> Result<RgbaImage> {
    guard("thumbnail", || decode_thumbnail_inner(path, max_side, false)).map(|t| t.0)
}

/// [`decode_thumbnail`] plus the source's size as shown (after EXIF orientation,
/// like [`probe_dimensions`]) when known. The size comes from the same decode
/// where possible, so the file is not opened again just to probe it.
pub fn decode_thumbnail_sized(path: &Path, max_side: u32) -> Result<(RgbaImage, Option<(u32, u32)>)> {
    guard("thumbnail", || decode_thumbnail_inner(path, max_side, true))
}

/// Width and height as shown for a `w` x `h` source with EXIF `orientation`.
fn oriented_size((w, h): (u32, u32), orientation: u8) -> (u32, u32) {
    if (5..=8).contains(&orientation) {
        (h, w)
    } else {
        (w, h)
    }
}

fn decode_thumbnail_inner(path: &Path, max_side: u32, want_size: bool) -> Result<(RgbaImage, Option<(u32, u32)>)> {
    let ext = formats::ext_of(path);
    let probed = |img: RgbaImage| (img, if want_size { probe_dimensions(path) } else { None });
    // HEIF, RAW and video: Explorer's thumbnail cache first (a miss costs little).
    if shellthumb::worth_trying(&ext) {
        if let Some(img) = shellthumb::cached(path, max_side) {
            return Ok(probed(img));
        }
    }
    if crate::video::is_video_ext(&ext) {
        return crate::video::thumbnail(path, max_side).map(probed);
    }
    // Vector and document formats render straight at the requested size.
    match ext.as_str() {
        "svg" | "svgz" => return svg::render(&read_file(path)?, Some(path), Some(max_side)).map(probed),
        "pdf" => return pdf::first_page(&read_file(path)?, max_side).map(probed),
        "wmf" | "emf" => return metafile::render(&read_file(path)?, Some(max_side)).map(|r| probed(r.0)),
        _ => {}
    }
    // WIC can scale JPEGs during decode (DCT scaling) and pull embedded RAW previews,
    // which is dramatically faster than a full decode for large photos.
    if formats::is_jpeg_ext(&ext) || formats::WIC_EXTS.contains(&ext.as_str()) || ext == "tif" || ext == "tiff" {
        if let Ok((img, size)) = wic::decode_scaled_sized(path, max_side) {
            return Ok((img, Some(size)));
        }
    }
    // A RAW file Windows has no codec for: its embedded JPEG.
    if formats::is_raw_ext(&ext) {
        if let Ok(Some(img)) = wic::raw_jpeg_scaled(path, max_side) {
            return Ok((img, None));
        }
    }
    // A full decode: big images take turns (several threads make thumbnails).
    let _permit = big_decode_permit_for_file(path);
    let decoded = decode_file(path, DecodeOptions { color_manage: true, animations: false })?;
    let thumb = crate::imaging::resize_to_fit(&decoded.image, max_side, max_side);
    let size = match ext.as_str() {
        // Their probes read their own headers (ICO: the largest entry).
        _ if !want_size => None,
        "ico" | "cur" | "psd" | "psb" | "pcx" | "tif" | "tiff" => probe_dimensions(path),
        _ => Some(oriented_size(decoded.source_size, decoded.orientation)),
    };
    Ok((thumb, size))
}

/// A quick low-resolution first paint for a big file, only where it costs far
/// less than the full decode that follows: an embedded preview big enough,
/// decoding scaled down by at least half (JPEG), or the first page of a PDF
/// (the full decode renders every page). None otherwise, since a preview would
/// then be a second full decode before the real one.
pub fn decode_preview(path: &Path, max_side: u32) -> Option<RgbaImage> {
    guard("preview", || {
        let ext = formats::ext_of(path);
        if ext == "pdf" {
            return pdf::first_page(&read_file(path)?, max_side).map(Some);
        }
        if formats::is_jpeg_ext(&ext) || formats::WIC_EXTS.contains(&ext.as_str()) || ext == "tif" || ext == "tiff" {
            return wic::decode_scaled_cheap(path, max_side);
        }
        Ok(None)
    })
    .ok()
    .flatten()
}

fn read_head(path: &Path, n: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; n];
    let mut got = 0;
    while got < n {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(k) => got += k,
            Err(_) => return None,
        }
    }
    buf.truncate(got);
    Some(buf)
}

/// Cheap header-only probe of image dimensions.
pub fn probe_dimensions(path: &Path) -> Option<(u32, u32)> {
    guard("probe", || Ok(probe_dimensions_inner(path, || exif_orientation_from_file(path)))).ok().flatten()
}

/// [`probe_dimensions`] for a caller that has read the file's EXIF already:
/// `orientation` is its orientation (1 without EXIF), so it is not read again.
pub fn probe_dimensions_with_orientation(path: &Path, orientation: u8) -> Option<(u32, u32)> {
    guard("probe", || Ok(probe_dimensions_inner(path, || orientation))).ok().flatten()
}

/// `orientation` gives the EXIF orientation when the format needs it.
fn probe_dimensions_inner(path: &Path, orientation: impl Fn() -> u8) -> Option<(u32, u32)> {
    let ext = formats::ext_of(path);
    match ext.as_str() {
        "psd" | "psb" => return psd::probe(&read_head(path, 26)?),
        "pcx" => return pcx::probe(&read_head(path, 128)?),
        "ico" | "cur" => return ico::probe(&read_file(path).ok()?),
        "svg" | "svgz" => return svg::probe(&read_file(path).ok()?),
        "wmf" | "emf" => return metafile::probe(&read_file(path).ok()?),
        "pdf" => return pdf::probe(&read_file(path).ok()?),
        _ => {}
    }
    if formats::NATIVE_EXTS.contains(&ext.as_str()) {
        if let Ok(r) = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()) {
            if let Ok(dec) = r.into_decoder() {
                let (w, h) = dec.dimensions();
                let swap = matches!(orientation(), 5..=8);
                return Some(if swap { (h, w) } else { (w, h) });
            }
        }
    }
    let size = wic::stored_size(path).ok()?;
    Some(oriented_size(size, if wic::needs_exif_orientation(path) { orientation() } else { 1 }))
}

pub fn exif_orientation_from_file(path: &Path) -> u8 {
    crate::meta::exif_from_file(path).map_or(1, |e| orientation_of(&e))
}

/// The EXIF orientation (1..=8) of parsed EXIF; 1 when it has none.
pub fn orientation_of(exif: &exif::Exif) -> u8 {
    exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .map(|v| v.clamp(1, 8) as u8)
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn friendly_errors_dedupe_and_rephrase() {
        // A fake PNG through the image crate.
        let e = anyhow::Error::from(image::load_from_memory_with_format(b"not a png at all", image::ImageFormat::Png).unwrap_err());
        let m = friendly_error(&e);
        assert_eq!(m.matches("signature").count(), 1, "{m}");
        assert!(m.starts_with("This file is not a valid PNG image"), "{m}");
        let e = anyhow!("outer: inner detail").context("Cannot open");
        assert_eq!(friendly_error(&e), "Cannot open: outer: inner detail.");
    }

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumen-decode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn png_bytes(img: DynamicImage) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn jpeg_bytes(w: u16, h: u16) -> Vec<u8> {
        let rgb: Vec<u8> = (0..w as usize * h as usize).flat_map(|i| [(i * 7) as u8, 128, 200]).collect();
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, 90).encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
        out
    }

    #[test]
    fn empty_and_truncated_files() {
        let d = tmpdir("trunc");
        for ext in ["png", "jpg", "psd", "svg", "pdf", "pcx", "emf", "heic", "tif"] {
            let p = d.join(format!("empty.{ext}"));
            std::fs::write(&p, b"").unwrap();
            let e = decode_file(&p, DecodeOptions::default()).err().unwrap_or_else(|| panic!("{ext} decoded"));
            assert!(format!("{e:#}").contains("empty"), "{ext}: {e:#}");
            assert!(decode_thumbnail(&p, 64).is_err());
            assert_eq!(probe_dimensions(&p), None);
        }
        let png = png_bytes(DynamicImage::ImageRgb8(image::RgbImage::new(64, 64)));
        let jpg = jpeg_bytes(64, 64);
        for (ext, data) in [("png", &png), ("jpg", &jpg)] {
            for cut in [8usize, 30, data.len() / 2] {
                let p = d.join(format!("cut{cut}.{ext}"));
                std::fs::write(&p, &data[..cut]).unwrap();
                // Must not panic; a partial decode via WIC is acceptable.
                let _ = decode_file(&p, DecodeOptions::default());
                let _ = decode_thumbnail(&p, 32);
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn huge_claimed_dimensions_are_refused() {
        // A PNG header claiming 60000 x 60000 (13.4 GB of RGBA).
        let mut png = png_bytes(DynamicImage::ImageRgb8(image::RgbImage::new(1, 1)));
        png[16..20].copy_from_slice(&60000u32.to_be_bytes());
        png[20..24].copy_from_slice(&60000u32.to_be_bytes());
        // Fix the IHDR CRC so decoders accept the header.
        let crc = crc32(&png[12..29]);
        png[29..33].copy_from_slice(&crc.to_be_bytes());
        let e = decode_bytes(&png, "png", DecodeOptions::default()).err().expect("must fail");
        assert!(format!("{e}").contains("too large"), "{e}");
        let d = tmpdir("huge");
        let p = d.join("huge.png");
        std::fs::write(&p, &png).unwrap();
        let e = decode_file(&p, DecodeOptions::default()).err().expect("must fail");
        assert!(format!("{e}").contains("too large"), "{e}");
        assert!(check_alloc(30000, 30000).is_err());
        assert!(check_alloc(16000, 16000).is_ok());
        assert!(check_alloc(0, 10).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn crc32(b: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &x in b {
            c ^= x as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }

    #[test]
    fn png_variants() {
        // 16-bit RGBA
        let mut img16 = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::new(3, 2);
        for p in img16.pixels_mut() {
            p.0 = [65535, 32768, 0, 65535];
        }
        let d = decode_bytes(&png_bytes(DynamicImage::ImageRgba16(img16)), "png", DecodeOptions::default()).unwrap();
        assert_eq!(d.bit_depth, 16);
        assert_eq!(d.image.get_pixel(0, 0).0, [255, 128, 0, 255]);
        assert!(!d.has_alpha);
        // Grayscale + alpha
        let la = image::GrayAlphaImage::from_pixel(2, 2, image::LumaA([90, 40]));
        let d = decode_bytes(&png_bytes(DynamicImage::ImageLumaA8(la)), "png", DecodeOptions::default()).unwrap();
        assert_eq!(d.image.get_pixel(1, 1).0, [90, 90, 90, 40]);
        assert!(d.has_alpha);
        assert_eq!(d.bit_depth, 8);
        // Palette with tRNS
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 2, 1);
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_palette(vec![255, 0, 0, 0, 0, 255]);
            enc.set_trns(vec![255, 0]);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[0, 1]).unwrap();
        }
        let d = decode_bytes(&out, "png", DecodeOptions::default()).unwrap();
        assert_eq!(d.image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(d.image.get_pixel(1, 0).0[3], 0);
        assert!(d.has_alpha);
    }

    #[test]
    fn cmyk_jpeg_colors() {
        // Pure cyan, pure black, white (CMYK input; jpeg-encoder writes Adobe APP14).
        let cmyk = [255u8, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0];
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, 100).encode(&cmyk, 3, 1, jpeg_encoder::ColorType::Cmyk).unwrap();
        let d = decode_bytes(&out, "jpg", DecodeOptions::default()).unwrap();
        let near = |a: [u8; 4], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() < 40);
        assert!(near(d.image.get_pixel(0, 0).0, [0, 255, 255]), "cyan {:?}", d.image.get_pixel(0, 0));
        assert!(near(d.image.get_pixel(1, 0).0, [0, 0, 0]), "black {:?}", d.image.get_pixel(1, 0));
        assert!(near(d.image.get_pixel(2, 0).0, [255, 255, 255]), "white {:?}", d.image.get_pixel(2, 0));
    }

    #[test]
    fn unicode_long_and_locked_paths() {
        let d = tmpdir("paths");
        // Unicode names.
        let uni = d.join("\u{1F600} caf\u{e9} \u{0444}\u{043e}\u{0442}\u{043e}.jpg");
        std::fs::write(&uni, jpeg_bytes(40, 20)).unwrap();
        assert_eq!(decode_file(&uni, DecodeOptions::default()).unwrap().image.dimensions(), (40, 20));
        assert!(decode_thumbnail(&uni, 16).is_ok());
        assert_eq!(probe_dimensions(&uni), Some((40, 20)));
        // Long path (> MAX_PATH).
        let mut deep = d.clone();
        while deep.as_os_str().len() < 300 {
            deep = deep.join("a_rather_long_directory_name_for_testing");
        }
        std::fs::create_dir_all(&deep).unwrap();
        let long = deep.join("photo.jpg");
        std::fs::write(&long, jpeg_bytes(40, 20)).unwrap();
        assert_eq!(decode_file(&long, DecodeOptions::default()).unwrap().image.dimensions(), (40, 20));
        assert_eq!(decode_thumbnail(&long, 16).unwrap().width(), 16);
        assert_eq!(wic::decode_full(&long, true).unwrap().image.dimensions(), (40, 20));
        // Open for writing by "another program" that only shares reading.
        let locked = d.join("locked.jpg");
        std::fs::write(&locked, jpeg_bytes(40, 20)).unwrap();
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _hold = std::fs::OpenOptions::new().read(true).write(true).share_mode(1).open(&locked).unwrap();
            assert!(decode_file(&locked, DecodeOptions::default()).is_ok());
            assert!(wic::decode_scaled(&locked, 16).is_ok());
        }
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _hold = std::fs::OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();
            let e = decode_file(&locked, DecodeOptions::default()).err().expect("exclusive lock");
            assert!(format!("{e:#}").contains("locked"), "{e:#}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A TIFF/EXIF blob with only an Orientation tag.
    fn orientation_exif(o: u16) -> Vec<u8> {
        let mut v = b"II*\0".to_vec();
        v.extend_from_slice(&8u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&0x0112u16.to_le_bytes());
        v.extend_from_slice(&3u16.to_le_bytes());
        v.extend_from_slice(&1u32.to_le_bytes());
        v.extend_from_slice(&(o as u32).to_le_bytes());
        v.extend_from_slice(&0u32.to_le_bytes());
        v
    }

    fn jpeg_with_orientation(w: u16, h: u16, o: u16) -> Vec<u8> {
        let rgb: Vec<u8> = (0..w as usize * h as usize).flat_map(|i| [(i * 7) as u8, 128, 200]).collect();
        let mut out = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut out, 90);
        enc.add_exif_metadata(&orientation_exif(o)).unwrap();
        enc.encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
        out
    }

    #[test]
    fn sized_thumbnails_report_the_probed_size() {
        let d = tmpdir("sized");
        let rotated = d.join("rotated.jpg");
        std::fs::write(&rotated, jpeg_with_orientation(64, 32, 6)).unwrap();
        let plain = d.join("plain.jpg");
        std::fs::write(&plain, jpeg_bytes(48, 20)).unwrap();
        let png = d.join("a.png");
        std::fs::write(&png, png_bytes(DynamicImage::ImageRgb8(image::RgbImage::new(30, 10)))).unwrap();
        let svg = d.join("a.svg");
        std::fs::write(&svg, br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#00f"/></svg>"##).unwrap();
        let psd_path = d.join("a.psd");
        std::fs::write(&psd_path, psd::tests::build(false, 3, 8, 4, 2, &[vec![9; 8], vec![8; 8], vec![7; 8]], true, false)).unwrap();
        for p in [&rotated, &plain, &png, &svg, &psd_path] {
            let (img, size) = decode_thumbnail_sized(p, 16).unwrap();
            assert_eq!(size, probe_dimensions(p), "{}", p.display());
            assert_eq!(img.dimensions(), decode_thumbnail(p, 16).unwrap().dimensions(), "{}", p.display());
        }
        assert_eq!(decode_thumbnail_sized(&rotated, 16).unwrap().1, Some((32, 64)));
        assert!(decode_thumbnail_sized(&d.join("missing.png"), 16).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn previews_only_where_cheap() {
        let d = tmpdir("preview");
        let big = d.join("big.jpg");
        std::fs::write(&big, jpeg_bytes(512, 256)).unwrap();
        // Scaled down 8x by the decoder: cheap.
        let prev = decode_preview(&big, 64).expect("JPEG preview");
        assert!(prev.width() <= 64 && prev.height() <= 32, "{:?}", prev.dimensions());
        // Less than half: the decoder cannot scale it, so no preview.
        assert!(decode_preview(&big, 400).is_none());
        assert!(decode_preview(&big, 1024).is_none());
        // PNG has no scaled decode.
        let png = d.join("a.png");
        std::fs::write(&png, png_bytes(DynamicImage::ImageRgb8(image::RgbImage::new(512, 256)))).unwrap();
        assert!(decode_preview(&png, 64).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn raw_embedded_jpeg_for_thumbnails_and_the_viewer() {
        let d = tmpdir("rawjpeg");
        let raw = d.join("camera.nef");
        std::fs::write(&raw, rawprev::tiff_with_jpeg(&jpeg_bytes(1200, 800))).unwrap();
        // No RAW codec can develop this file: the thumbnail is its JPEG.
        let t = decode_thumbnail(&raw, 300).expect("thumbnail from the embedded JPEG");
        assert_eq!(t.width().max(t.height()), 300, "{:?}", t.dimensions());
        assert_eq!(t.dimensions(), (300, 200));
        // The viewer shows it when asked to.
        set_raw_embedded(true);
        let shown = decode_first_page(&raw, DecodeOptions::default());
        set_raw_embedded(false);
        let shown = shown.expect("embedded JPEG");
        assert_eq!((shown.width(), shown.height()), (1200, 800));
        assert!(shown.format.contains("embedded JPEG"), "{}", shown.format);
        // A JPEG too small to view stays a thumbnail only.
        let small = d.join("small.nef");
        std::fs::write(&small, rawprev::tiff_with_jpeg(&jpeg_bytes(320, 200))).unwrap();
        set_raw_embedded(true);
        let r = decode_first_page(&small, DecodeOptions::default());
        set_raw_embedded(false);
        if let Ok(d) = r {
            assert!(!d.format.contains("embedded JPEG"), "{}", d.format);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cancelled_decodes_stop_and_the_flag_is_scoped() {
        let d = tmpdir("cancel");
        let p = d.join("a.png");
        std::fs::write(&p, png_bytes(DynamicImage::ImageRgb8(image::RgbImage::new(20, 10)))).unwrap();
        let flag = Arc::new(AtomicBool::new(true));
        assert!(with_cancel(&flag, || decode_file(&p, DecodeOptions::default())).is_err());
        // Outside the scope (and with the flag cleared) decodes run normally.
        assert!(decode_file(&p, DecodeOptions::default()).is_ok());
        flag.store(false, Ordering::Relaxed);
        assert!(with_cancel(&flag, || decode_file(&p, DecodeOptions::default())).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn big_decodes_take_turns() {
        // Small images never wait.
        assert!(big_decode_permit(4000, 3000).is_none());
        assert!(big_decode_may_start(0, 0, 400_000_000), "a huge one runs alone");
        assert!(big_decode_may_start(1, 60_000_000, 60_000_000));
        assert!(!big_decode_may_start(1, 120_000_000, 60_000_000), "over the pixel budget");
        assert!(!big_decode_may_start(2, 100_000_000, 50_000_000), "no free slot");
        // Real permits: a second huge decode waits until the first is dropped.
        let first = big_decode_permit(20_000, 10_000).expect("big");
        let started = Arc::new(AtomicBool::new(false));
        let t = {
            let started = started.clone();
            std::thread::spawn(move || {
                let _p = big_decode_permit(20_000, 10_000);
                started.store(true, Ordering::SeqCst);
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!started.load(Ordering::SeqCst));
        drop(first);
        t.join().unwrap();
        assert!(started.load(Ordering::SeqCst));
    }

    #[test]
    fn multipage_tiff_pages_become_frames() {
        let d = tmpdir("tiff");
        let p = d.join("pages.tif");
        {
            let f = std::fs::File::create(&p).unwrap();
            let mut enc = tiff::encoder::TiffEncoder::new(f).unwrap();
            for (i, side) in [(0u8, 8u32), (1, 8), (2, 6)] {
                let data = vec![i * 100; (side * side * 3) as usize];
                enc.write_image::<tiff::encoder::colortype::RGB8>(side, side, &data).unwrap();
            }
        }
        let dec = decode_file(&p, DecodeOptions::default()).unwrap();
        assert_eq!(dec.frame_count, 3);
        assert_eq!(dec.format, "TIFF (3 pages)");
        assert!(dec.is_paged());
        let frames = dec.frames.as_ref().unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[1].image.get_pixel(0, 0).0, [100, 100, 100, 255]);
        assert_eq!(frames[2].image.dimensions(), (6, 6));
        // Thumbnails / no-animation decodes stay single-page.
        let single = decode_file(&p, DecodeOptions { color_manage: true, animations: false }).unwrap();
        assert!(single.frames.is_none());
        assert!(!has_more_pages(&single));
        // For the viewer: page 1 first (saying how many there are), the rest after.
        let first = decode_first_page(&p, DecodeOptions::default()).unwrap();
        assert!(first.frames.is_none() && has_more_pages(&first));
        assert_eq!((first.frame_count, first.format.as_str()), (3, "TIFF (3 pages)"));
        let pages = decode_more_pages(&p, &first, true).unwrap();
        assert_eq!(pages.len(), 3);
        assert!(Arc::ptr_eq(&pages[0].image, &first.image));
        assert_eq!(pages[2].image.dimensions(), (6, 6));
        assert!(decode_more_pages(&p, &dec, true).is_none(), "all pages are there already");
        // No longer wanted: the pages are not decoded.
        let flag = Arc::new(AtomicBool::new(true));
        assert!(with_cancel(&flag, || decode_more_pages(&p, &first, true)).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn gif_bytes(frames: &[(u32, u32)], canvas: (u32, u32)) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
            for (i, &(w, h)) in frames.iter().enumerate() {
                let img = RgbaImage::from_pixel(w, h, image::Rgba([i as u8 * 60, 100, 200, 255]));
                enc.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(50, 1))).unwrap();
            }
        }
        // The logical screen size.
        out[6..8].copy_from_slice(&(canvas.0 as u16).to_le_bytes());
        out[8..10].copy_from_slice(&(canvas.1 as u16).to_le_bytes());
        out
    }

    #[test]
    fn animations_fit_the_memory_budget() {
        // Frames counted from the file's blocks, without decoding.
        let gif = gif_bytes(&[(8, 6), (8, 6), (8, 6)], (8, 6));
        assert_eq!(gif_frame_count(&gif), 3);
        assert_eq!(animation_frame_count(&gif, image::ImageFormat::Gif), 3);
        for cut in 0..gif.len() {
            assert!(gif_frame_count(&gif[..cut]) <= 3);
        }
        let riff = |k: &[u8], n: usize| [k, &(n as u32).to_le_bytes()[..], &vec![0u8; n + (n & 1)][..]].concat();
        let body = [riff(b"VP8X", 10), riff(b"ANIM", 6), riff(b"ANMF", 17), riff(b"ANMF", 16)].concat();
        let webp = [&b"RIFF"[..], &(body.len() as u32 + 4).to_le_bytes()[..], &b"WEBP"[..], &body[..]].concat();
        assert_eq!(animation_frame_count(&webp, image::ImageFormat::WebP), 2);
        let chunk = |k: &[u8], d: &[u8]| [&(d.len() as u32).to_be_bytes()[..], k, d, &[0u8; 4][..]].concat();
        let apng = [&b"\x89PNG\r\n\x1a\n"[..], &chunk(b"IHDR", &[0; 13])[..], &chunk(b"acTL", &[0, 0, 0, 5, 0, 0, 0, 0])[..], &chunk(b"IDAT", &[])[..]].concat();
        assert_eq!(animation_frame_count(&apng, image::ImageFormat::Png), 5);
        assert_eq!(animation_frame_count(&apng[..30], image::ImageFormat::Png), 0);
        let d = decode_bytes(&gif, "gif", DecodeOptions::default()).unwrap();
        assert_eq!((d.frames.as_ref().map(|f| f.len()), d.frame_count, d.format.as_str()), (Some(3), 3, "GIF (animated)"));
        // How many canvas-sized frames are kept: none of a 19000 x 19000 canvas
        // (each is 1.4 GB), a few of a large one, all of an ordinary one.
        assert_eq!(animation_frame_cap(19000, 19000), None);
        assert_eq!(animation_frame_cap(12000, 12000), None);
        assert_eq!(animation_frame_cap(8000, 8000), Some(4));
        assert!(animation_frame_cap(500, 500).unwrap() > 1000);
        assert!(animation_frame_cap(1, 1).unwrap() < MAX_DECODE_BYTES as usize / 256);
        // Over the cap: the frames that fit, and the format says so.
        let two = try_decode_animation_with(&gif, image::ImageFormat::Gif, |_, _| Some(2)).unwrap();
        let Animation::Done(d) = two else { panic!("decoded") };
        assert_eq!((d.frames.as_ref().map(|f| f.len()), d.frame_count, d.format.as_str()), (Some(2), 3, "GIF (animated, first 2 of 3 frames)"));
        // No room for two frames: the first one as a still image, still known
        // to be animated (so saving it in place is refused).
        assert!(matches!(try_decode_animation_with(&gif, image::ImageFormat::Gif, |_, _| None).unwrap(), Animation::TooBig(3)));
        let one = gif_bytes(&[(8, 6)], (8, 6));
        assert!(matches!(try_decode_animation_with(&one, image::ImageFormat::Gif, |_, _| None).unwrap(), Animation::Still));
        // No longer wanted: stops between frames.
        let flag = Arc::new(AtomicBool::new(true));
        let e = with_cancel(&flag, || decode_bytes(&gif, "gif", DecodeOptions::default())).err().expect("cancelled");
        assert!(format!("{e:#}").contains("cancelled"), "{e:#}");
    }

    #[test]
    fn gif_frames_bigger_than_the_canvas_are_refused_before_allocating() {
        // A 4 x 4 canvas whose frame claims 30000 x 30000 pixels (3.6 GB of RGBA).
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&[4, 0, 4, 0, 0x80, 0, 0]);
        gif.extend_from_slice(&[0, 0, 0, 255, 255, 255]);
        gif.push(0x2C);
        gif.extend_from_slice(&[0, 0, 0, 0]);
        gif.extend_from_slice(&30000u16.to_le_bytes());
        gif.extend_from_slice(&30000u16.to_le_bytes());
        gif.extend_from_slice(&[0, 2, 2, 0x44, 0x01, 0, 0x3B]);
        assert_eq!(gif_frame_count(&gif), 1);
        for animations in [true, false] {
            assert!(decode_bytes(&gif, "gif", DecodeOptions { color_manage: true, animations }).is_err(), "animations: {animations}");
        }
    }

    /// `cargo test --release -p lumen-core -- --ignored --nocapture bench_perf_`
    #[test]
    #[ignore]
    fn bench_perf_decode() {
        use crate::imaging::tests::{best_ms, synth};
        let (w, h) = (6000u32, 4000u32);
        let img = synth(w, h, false);
        let rgb = crate::encode::flatten_rgb(&img, [0, 0, 0]);
        let mut jpg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpg, 90).encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
        let opts = DecodeOptions { color_manage: true, animations: false };
        let t = best_ms(3, || {
            std::hint::black_box(decode_bytes(&jpg, "jpg", opts).unwrap());
        });
        eprintln!("decode_bytes 24 MP JPEG: {t:.2} ms");
        let rgb_img = image::RgbImage::from_raw(w, h, rgb).unwrap();
        let mut total = 0.0;
        for _ in 0..3 {
            let d = DynamicImage::ImageRgb8(rgb_img.clone());
            let s = std::time::Instant::now();
            std::hint::black_box(to_rgba8(d));
            let e = s.elapsed().as_secs_f64() * 1000.0;
            total = if total == 0.0 { e } else { f64::min(total, e) };
        }
        eprintln!("to_rgba8 Rgb8 24 MP: {total:.2} ms");
        for o in 2..=8u8 {
            let mut best = f64::INFINITY;
            for _ in 0..3 {
                let c = img.clone();
                let s = std::time::Instant::now();
                std::hint::black_box(apply_orientation(c, o));
                best = best.min(s.elapsed().as_secs_f64() * 1000.0);
            }
            eprintln!("apply_orientation {o} 24 MP: {best:.2} ms");
        }
        let t = best_ms(5, || {
            std::hint::black_box(image_has_alpha(&img));
        });
        eprintln!("image_has_alpha 24 MP: {t:.2} ms");
    }

    #[test]
    fn fast_rgba_conversion_matches_image_crate() {
        let img = crate::imaging::tests::synth(37, 23, false);
        let rgb = DynamicImage::ImageRgba8(img).into_rgb8();
        assert!(to_rgba8(DynamicImage::ImageRgb8(rgb.clone())) == DynamicImage::ImageRgb8(rgb.clone()).into_rgba8());
        let luma = DynamicImage::ImageRgb8(rgb).into_luma8();
        assert!(to_rgba8(DynamicImage::ImageLuma8(luma.clone())) == DynamicImage::ImageLuma8(luma).into_rgba8());
        let big = image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([x as u8, y as u8, (x * y) as u8]));
        assert!(to_rgba8(DynamicImage::ImageRgb8(big.clone())) == DynamicImage::ImageRgb8(big).into_rgba8());
    }

    #[test]
    fn new_formats_via_files() {
        let d = tmpdir("formats");
        let svg = d.join("a.svg");
        std::fs::write(&svg, br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><rect width="100" height="50" fill="#00f"/></svg>"##).unwrap();
        assert_eq!(decode_file(&svg, DecodeOptions::default()).unwrap().format, "SVG");
        assert_eq!(decode_thumbnail(&svg, 64).unwrap().dimensions(), (64, 32));
        assert_eq!(probe_dimensions(&svg), Some((100, 50)));
        let psd_path = d.join("a.psd");
        std::fs::write(&psd_path, psd::tests::build(false, 3, 8, 4, 2, &[vec![9; 8], vec![8; 8], vec![7; 8]], true, false)).unwrap();
        assert_eq!(decode_file(&psd_path, DecodeOptions::default()).unwrap().image.get_pixel(3, 1).0, [9, 8, 7, 255]);
        assert_eq!(probe_dimensions(&psd_path), Some((4, 2)));
        assert_eq!(decode_thumbnail(&psd_path, 2).unwrap().width(), 2);
        let pdf_path = d.join("a.pdf");
        std::fs::write(&pdf_path, pdf::tests::sample_pdf(2)).unwrap();
        assert_eq!(decode_thumbnail(&pdf_path, 100).unwrap().height(), 100);
        assert_eq!(decode_file(&pdf_path, DecodeOptions::default()).unwrap().frame_count, 2);
        assert!(probe_dimensions(&pdf_path).is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// True for a baseline/extended sequential JPEG (SOF0/SOF1) with more than one
/// component whose first scan does not contain all components.
pub fn jpeg_is_noninterleaved_baseline(d: &[u8]) -> bool {
    if d.len() < 4 || d[0] != 0xFF || d[1] != 0xD8 {
        return false;
    }
    let mut sof_components = 0u8;
    let mut baseline = false;
    let mut i = 2;
    while i + 4 <= d.len() {
        if d[i] != 0xFF {
            return false;
        }
        let m = d[i + 1];
        if m == 0xFF {
            i += 1;
            continue;
        }
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        match m {
            0xC0 | 0xC1 => {
                baseline = true;
                sof_components = *d.get(i + 9).unwrap_or(&0);
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return false,
            0xDA => {
                let scan_components = *d.get(i + 4).unwrap_or(&0);
                return baseline && sof_components > 1 && scan_components < sof_components;
            }
            _ => {}
        }
        i += 2 + len;
    }
    false
}

#[cfg(test)]
mod jpeg_layout_tests {
    #[test]
    fn detects_noninterleaved_baseline() {
        let img = image::RgbaImage::from_fn(32, 32, |x, y| image::Rgba([x as u8 * 8, y as u8 * 8, 77, 255]));
        let rgb = crate::encode::flatten_rgb(&img, [0, 0, 0]);
        let mut bad = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut bad, 90);
        enc.set_optimized_huffman_tables(true);
        enc.encode(&rgb, 32, 32, jpeg_encoder::ColorType::Rgb).unwrap();
        assert!(super::jpeg_is_noninterleaved_baseline(&bad));
        let mut good = Vec::new();
        jpeg_encoder::Encoder::new(&mut good, 90).encode(&rgb, 32, 32, jpeg_encoder::ColorType::Rgb).unwrap();
        assert!(!super::jpeg_is_noninterleaved_baseline(&good));
        assert!(!super::jpeg_is_noninterleaved_baseline(b"not a jpeg"));
    }
}
