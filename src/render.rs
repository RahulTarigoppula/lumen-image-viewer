//! GPU presentation of (possibly gigantic) images.
//!
//! An image is kept as a CPU mip pyramid (level 0 = full resolution, each next
//! level half the size). Only the tiles of the level matching the current zoom
//! that are actually visible get uploaded, so a 200-megapixel photo opens and
//! pans as smoothly as a small one. While a tile is uploading, the finest
//! coarser level already on the GPU is drawn in its place (at worst the
//! coarsest level, always resident as a single small texture).

use egui::{Color32, ColorImage, Pos2, Rect, TextureHandle, TextureOptions, Vec2};
use image::RgbaImage;
use std::sync::Arc;
use std::time::Instant;

pub const TILE: u32 = 1024;
/// Texels of neighbouring image content copied around every tile texture.
/// Linear filtering (and the first mip level that trilinear sampling blends in
/// between pyramid levels) then reads real neighbour pixels at tile edges
/// instead of clamping to the tile's own border, which removed visible seams
/// at 30-70% zoom. The level chosen for a zoom keeps the GPU LOD below 1, so
/// 2 texels at mip 0 (= 1 texel at mip 1) are enough.
pub const GUTTER: u32 = 2;
/// The coarsest level is at most this big so it fits in one texture.
pub const TOP_MAX: u32 = 1024;
/// Most tiles uploaded per frame, by all images together (see `GpuImage::paint`).
const MAX_TILE_UPLOADS: usize = 2;
/// Most time spent copying tiles per frame, by all images together.
const UPLOAD_TIME: std::time::Duration = std::time::Duration::from_millis(8);

/// Tiles uploaded and time spent on them so far in a frame: one budget for
/// every image painted (four Compare panes zooming must not upload four
/// times as much as one).
#[derive(Clone, Copy, Default)]
struct FrameUploads {
    frame: u64,
    tiles: usize,
    spent: std::time::Duration,
}

impl FrameUploads {
    fn id() -> egui::Id {
        egui::Id::NULL.with("render-frame-uploads")
    }

    /// What this frame has used (nothing in a new frame).
    fn get(ctx: &egui::Context) -> FrameUploads {
        let frame = ctx.cumulative_frame_nr();
        ctx.data(|d| d.get_temp::<FrameUploads>(Self::id())).filter(|u| u.frame == frame).unwrap_or(FrameUploads { frame, ..Default::default() })
    }

    fn left(&self, tiles: usize, spent: std::time::Duration) -> bool {
        self.tiles + tiles < MAX_TILE_UPLOADS && self.spent + spent < UPLOAD_TIME
    }

    fn add(mut self, ctx: &egui::Context, tiles: usize, spent: std::time::Duration) {
        if tiles > 0 {
            self.tiles += tiles;
            self.spent += spent;
            ctx.data_mut(|d| d.insert_temp(Self::id(), self));
        }
    }
}

/// Build the halving pyramid for `img` (level 0 is `img` itself).
pub fn build_pyramid(img: Arc<RgbaImage>) -> Vec<Arc<RgbaImage>> {
    let mut levels = vec![img];
    loop {
        let last = levels.last().unwrap();
        if last.width().max(last.height()) <= TOP_MAX {
            break;
        }
        let next = crate::imaging::half(last);
        levels.push(Arc::new(next));
    }
    levels
}

struct Level {
    cols: u32,
    rows: u32,
    tiles: Vec<Option<TextureHandle>>,
    last_used: Vec<u64>,
}

pub struct GpuImage {
    pub width: u32,
    pub height: u32,
    pyramid: Vec<Arc<RgbaImage>>,
    levels: Vec<Level>,
    top: Option<TextureHandle>,
    /// Full-resolution tiles uploaded with nearest-neighbour magnification.
    /// Kept apart from `levels[0]` (linear) so a view and the magnifier using
    /// different filters do not free and re-upload each other's tiles.
    nearest0: Level,
    frame_counter: u64,
    name: String,
}

fn push_row(pixels: &mut Vec<Color32>, row: &[u8]) {
    // Opaque rows (the common case) need no premultiplication: copy bytes directly.
    // AND of all alpha bytes over whole pixels (vectorizes, unlike a strided `all`).
    if row.as_chunks::<4>().0.iter().fold(255u8, |m, p| m & p[3]) == 255 {
        pixels.extend_from_slice(bytemuck::cast_slice::<u8, Color32>(row));
    } else {
        pixels.extend(row.chunks_exact(4).map(|p| Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])));
    }
}

/// Copy the `w`x`h` region at (`x0`, `y0`) plus `g` texels on every side. Gutter
/// texels outside the image repeat the nearest edge pixel (like ClampToEdge).
fn to_color_image_gutter(img: &RgbaImage, x0: u32, y0: u32, w: u32, h: u32, g: u32) -> ColorImage {
    let (iw, ih) = (img.width() as i64, img.height() as i64);
    let stride = iw as usize * 4;
    let raw = img.as_raw();
    let (ow, oh) = (w + 2 * g, h + 2 * g);
    let mut pixels: Vec<Color32> = Vec::with_capacity(ow as usize * oh as usize);
    // Columns [xa, xb) are inside the image; the rest of the row is edge-clamped.
    let xa = (x0 as i64 - g as i64).max(0);
    let xb = (x0 as i64 + w as i64 + g as i64).min(iw);
    let left = (xa - (x0 as i64 - g as i64)) as usize;
    let right = ((x0 as i64 + w as i64 + g as i64) - xb) as usize;
    for oy in 0..oh as i64 {
        let y = (y0 as i64 - g as i64 + oy).clamp(0, ih - 1) as usize;
        let row = &raw[y * stride..(y + 1) * stride];
        let px = |x: i64| {
            let p = &row[x as usize * 4..x as usize * 4 + 4];
            Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])
        };
        pixels.extend(std::iter::repeat_n(px(xa), left));
        push_row(&mut pixels, &row[xa as usize * 4..xb as usize * 4]);
        pixels.extend(std::iter::repeat_n(px(xb - 1), right));
    }
    ColorImage::new([ow as usize, oh as usize], pixels)
}

fn to_color_image(img: &RgbaImage, x0: u32, y0: u32, w: u32, h: u32) -> ColorImage {
    to_color_image_gutter(img, x0, y0, w, h, 0)
}

pub fn color_image_from_rgba(img: &RgbaImage) -> ColorImage {
    to_color_image(img, 0, 0, img.width(), img.height())
}

/// UV rectangle of the real tile content inside a texture of `w`x`h` texels
/// surrounded by a `g`-texel gutter.
pub fn gutter_uv(w: u32, h: u32, g: u32) -> Rect {
    let (tw, th) = ((w + 2 * g) as f32, (h + 2 * g) as f32);
    Rect::from_min_max(Pos2::new(g as f32 / tw, g as f32 / th), Pos2::new((g + w) as f32 / tw, (g + h) as f32 / th))
}

/// Texture bytes of a resident texture, its mipmaps included.
fn tex_bytes(t: &TextureHandle) -> u64 {
    let [w, h] = t.size();
    (w * h * 4) as u64 * 4 / 3
}

/// The tiles of a level of `size` pixels that cover `norm` (a rectangle in
/// 0..1 image coordinates): (tile index, the part of `norm` it covers, UV of
/// that part inside the tile's texture). None unless `resident` holds for
/// every tile needed.
fn cover(norm: Rect, size: (u32, u32), resident: impl Fn(usize) -> bool) -> Option<Vec<(usize, Rect, Rect)>> {
    let (lw, lh) = size;
    if lw == 0 || lh == 0 {
        return None;
    }
    let cols = lw.div_ceil(TILE);
    let (px0, px1) = (norm.min.x * lw as f32, norm.max.x * lw as f32);
    let (py0, py1) = (norm.min.y * lh as f32, norm.max.y * lh as f32);
    // A hundredth of a pixel over a tile edge (rounding between levels) does
    // not need the next tile.
    let first = |v: f32, n: u32| (((v + 0.01).max(0.0) as u32) / TILE).min(n.div_ceil(TILE) - 1);
    let last = |v: f32, n: u32| (((v - 0.01).ceil().max(1.0) as u32 - 1) / TILE).min(n.div_ceil(TILE) - 1);
    let mut out = Vec::new();
    for r in first(py0, lh)..=last(py1, lh) {
        for c in first(px0, lw)..=last(px1, lw) {
            let idx = (r * cols + c) as usize;
            if !resident(idx) {
                return None;
            }
            let (tx, ty) = (c * TILE, r * TILE);
            let (tw, th) = (TILE.min(lw - tx), TILE.min(lh - ty));
            let x0 = px0.max(tx as f32);
            let x1 = px1.min((tx + tw) as f32);
            let y0 = py0.max(ty as f32);
            let y1 = py1.min((ty + th) as f32);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let piece = Rect::from_min_max(Pos2::new(x0 / lw as f32, y0 / lh as f32), Pos2::new(x1 / lw as f32, y1 / lh as f32));
            let (gw, gh, g) = ((tw + 2 * GUTTER) as f32, (th + 2 * GUTTER) as f32, GUTTER as f32);
            let uv = Rect::from_min_max(
                Pos2::new((g + x0 - tx as f32) / gw, (g + y0 - ty as f32) / gh),
                Pos2::new((g + x1 - tx as f32) / gw, (g + y1 - ty as f32) / gh),
            );
            out.push((idx, piece, uv));
        }
    }
    Some(out)
}

pub(crate) fn tex_options(nearest: bool) -> TextureOptions {
    TextureOptions {
        magnification: if nearest { egui::TextureFilter::Nearest } else { egui::TextureFilter::Linear },
        minification: egui::TextureFilter::Linear,
        wrap_mode: egui::TextureWrapMode::ClampToEdge,
        mipmap_mode: Some(egui::TextureFilter::Linear),
    }
}

impl GpuImage {
    pub fn new(ctx: &egui::Context, name: &str, mut pyramid: Vec<Arc<RgbaImage>>) -> Self {
        // An empty image (a broken decoder) would make empty textures and
        // tile ranges that underflow: show one transparent pixel instead.
        if pyramid.first().is_none_or(|l| l.width() == 0 || l.height() == 0) {
            pyramid = vec![Arc::new(RgbaImage::new(1, 1))];
        }
        let width = pyramid[0].width();
        let height = pyramid[0].height();
        let t0 = Instant::now();
        let levels = pyramid
            .iter()
            .map(|img| {
                let cols = img.width().div_ceil(TILE);
                let rows = img.height().div_ceil(TILE);
                let n = (cols * rows) as usize;
                Level { cols, rows, tiles: vec![None; n], last_used: vec![0; n] }
            })
            .collect();
        let top_img = pyramid.last().unwrap();
        let top = Some(ctx.load_texture(
            format!("{name}#top"),
            color_image_from_rgba(top_img),
            tex_options(false),
        ));
        let nearest0 = {
            let (cols, rows) = (width.div_ceil(TILE), height.div_ceil(TILE));
            let n = (cols * rows) as usize;
            Level { cols, rows, tiles: vec![None; n], last_used: vec![0; n] }
        };
        crate::devhook::prof("gpu_new", t0);
        GpuImage { width, height, pyramid, levels, top, nearest0, frame_counter: 0, name: name.to_string() }
    }

    /// The whole image as one small texture (the coarsest level, at most
    /// [`TOP_MAX`] pixels on its long side, always resident): for overviews
    /// such as the zoom navigator.
    pub fn overview(&self) -> Option<egui::TextureId> {
        self.top.as_ref().map(|t| t.id())
    }

    /// GPU memory held by the textures uploaded so far (estimated, with mipmaps).
    pub fn resident_bytes(&self) -> u64 {
        let tiles: u64 = self.levels.iter().chain(std::iter::once(&self.nearest0)).flat_map(|l| l.tiles.iter().flatten()).map(tex_bytes).sum();
        tiles + self.top.as_ref().map_or(0, tex_bytes)
    }

    /// Choose the pyramid level for a zoom factor (physical px per image px).
    fn level_for_zoom(&self, zoom: f32) -> usize {
        if zoom >= 1.0 {
            return 0;
        }
        let l = (1.0 / zoom).log2().floor() as i32;
        (l.max(0) as usize).min(self.pyramid.len() - 1)
    }

    /// Paint the image. `dest` is the screen rect (in points) the whole image maps to;
    /// `clip` is the visible area; `zoom` is in physical pixels per image pixel.
    pub fn paint(
        &mut self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        dest: Rect,
        clip: Rect,
        zoom: f32,
        nearest: bool,
        tint: Color32,
    ) -> bool {
        self.frame_counter += 1;
        let li = self.level_for_zoom(zoom);
        let started = Instant::now();
        // The copy below is timed; the driver upload of each tile (4 MB plus
        // mipmaps) happens later when the frame is painted, so the number of
        // tiles per frame is capped as well, for all images together. The
        // coarse level fills in meanwhile.
        let frame = FrameUploads::get(ctx);
        let mut uploads = 0;
        let mut pending = false;

        let level_img = self.pyramid[li].clone();
        let (lw, lh) = (level_img.width(), level_img.height());
        // Nothing to draw for a collapsed or not-yet-laid-out view (NaN or
        // zero sizes happen for a frame while the window changes display).
        if lw == 0 || lh == 0 || !dest.is_finite() || !clip.is_finite() || dest.width() <= 0.0 || dest.height() <= 0.0 {
            return false;
        }
        let sx = dest.width() / lw as f32;
        let sy = dest.height() / lh as f32;
        let visible = dest.intersect(clip);
        if visible.width() <= 0.0 || visible.height() <= 0.0 {
            return false;
        }
        // Visible range in level pixel coordinates.
        let vx0 = (((visible.min.x - dest.min.x) / sx).floor().max(0.0)) as u32;
        let vy0 = (((visible.min.y - dest.min.y) / sy).floor().max(0.0)) as u32;
        let vx1 = (((visible.max.x - dest.min.x) / sx).ceil() as u32).min(lw);
        let vy1 = (((visible.max.y - dest.min.y) / sy).ceil() as u32).min(lh);
        let use_nearest = li == 0 && nearest;
        let level = if use_nearest { &mut self.nearest0 } else { &mut self.levels[li] };
        let c0 = vx0 / TILE;
        let r0 = vy0 / TILE;
        let c1 = vx1.saturating_sub(1) / TILE;
        let r1 = vy1.saturating_sub(1) / TILE;

        // Center-out ordering so the middle of the screen sharpens first.
        let mut order: Vec<(u32, u32)> = Vec::new();
        for r in r0..=r1.min(level.rows.saturating_sub(1)) {
            for c in c0..=c1.min(level.cols.saturating_sub(1)) {
                order.push((c, r));
            }
        }
        let cc = (c0 + c1) as f32 / 2.0;
        let cr = (r0 + r1) as f32 / 2.0;
        order.sort_by(|a, b| {
            let da = (a.0 as f32 - cc).powi(2) + (a.1 as f32 - cr).powi(2);
            let db = (b.0 as f32 - cc).powi(2) + (b.1 as f32 - cr).powi(2);
            da.total_cmp(&db)
        });

        let opts = tex_options(use_nearest);
        let tag = if use_nearest { "n" } else { "" };
        let top_tex = self.top.as_ref().map(|t| t.id());
        let mut meshes: Vec<(egui::TextureId, Rect, Rect)> = Vec::new();
        // Tiles still missing: (screen rect, the same rect in 0..1 image coordinates).
        let mut missing: Vec<(Rect, Rect)> = Vec::new();
        for (c, r) in order {
            let idx = (r * level.cols + c) as usize;
            let tx = c * TILE;
            let ty = r * TILE;
            let tw = TILE.min(lw - tx);
            let th = TILE.min(lh - ty);
            let screen = Rect::from_min_max(
                Pos2::new(dest.min.x + tx as f32 * sx, dest.min.y + ty as f32 * sy),
                Pos2::new(dest.min.x + (tx + tw) as f32 * sx, dest.min.y + (ty + th) as f32 * sy),
            );
            if level.tiles[idx].is_none() && (frame.left(uploads, started.elapsed()) || meshes.is_empty() && li == self.pyramid.len() - 1) {
                uploads += 1;
                let ci = to_color_image_gutter(&level_img, tx, ty, tw, th, GUTTER);
                level.tiles[idx] = Some(ctx.load_texture(format!("{}#{li}{tag}/{idx}", self.name), ci, opts));
            }
            level.last_used[idx] = self.frame_counter;
            match &level.tiles[idx] {
                Some(t) => meshes.push((t.id(), screen, gutter_uv(tw, th, GUTTER))),
                None => {
                    pending = true;
                    // This tile within the whole image.
                    let norm = Rect::from_min_max(
                        Pos2::new(tx as f32 / lw as f32, ty as f32 / lh as f32),
                        Pos2::new((tx + tw) as f32 / lw as f32, (ty + th) as f32 / lh as f32),
                    );
                    missing.push((screen, norm));
                }
            }
        }
        // A missing tile shows the finest level that has that part on the GPU
        // (for the nearest set, the linear full-resolution tiles first), and
        // only failing that the coarsest level.
        let first_fallback = if use_nearest { 0 } else { li + 1 };
        for (screen, norm) in missing {
            let found = (first_fallback..self.levels.len()).find_map(|k| {
                let img = &self.pyramid[k];
                let lv = &self.levels[k];
                cover(norm, (img.width(), img.height()), |i| lv.tiles[i].is_some()).map(|pieces| (k, pieces))
            });
            match found {
                Some((k, pieces)) => {
                    let lv = &mut self.levels[k];
                    for (i, piece, uv) in pieces {
                        lv.last_used[i] = self.frame_counter;
                        if let Some(t) = &lv.tiles[i] {
                            let rect = Rect::from_min_max(
                                dest.min + Vec2::new(piece.min.x * dest.width(), piece.min.y * dest.height()),
                                dest.min + Vec2::new(piece.max.x * dest.width(), piece.max.y * dest.height()),
                            );
                            meshes.push((t.id(), rect, uv));
                        }
                    }
                }
                None => {
                    if let Some(top) = top_tex {
                        meshes.push((top, screen, norm));
                    }
                }
            }
        }
        frame.add(ctx, uploads, started.elapsed());
        for (tex, rect, uv) in meshes {
            let mut mesh = egui::Mesh::with_texture(tex);
            mesh.add_rect_with_uv(rect, uv, tint);
            painter.add(egui::Shape::mesh(mesh));
        }
        self.evict(if use_nearest { usize::MAX } else { li });
        crate::devhook::prof("gpu_paint", started);
        if pending {
            ctx.request_repaint();
        }
        pending
    }

    /// Free tiles of other levels and tiles not drawn recently to bound VRAM use.
    /// `current` is the level just drawn (`usize::MAX` for the nearest set).
    fn evict(&mut self, current: usize) {
        let now = self.frame_counter;
        for (t, used) in self.nearest0.tiles.iter_mut().zip(self.nearest0.last_used.iter()) {
            if t.is_some() && (current != usize::MAX && now - *used > 120 || now - *used > 600) {
                *t = None;
            }
        }
        let last = self.levels.len() - 1;
        for (li, level) in self.levels.iter_mut().enumerate() {
            if li == last {
                continue;
            }
            for (t, used) in level.tiles.iter_mut().zip(level.last_used.iter()) {
                if t.is_some() && (li != current && now - *used > 120 || now - *used > 600) {
                    *t = None;
                }
            }
        }
    }
}

/// Draw a checkerboard (for transparent images) inside `rect`.
pub fn paint_checkerboard(painter: &egui::Painter, rect: Rect, cell: f32, dark: bool) {
    let (a, b) = if dark {
        (Color32::from_gray(48), Color32::from_gray(64))
    } else {
        (Color32::from_gray(204), Color32::from_gray(240))
    };
    painter.rect_filled(rect, 0.0, a);
    let clip = painter.clip_rect().intersect(rect);
    if clip.width() <= 0.0 {
        return;
    }
    let x0 = ((clip.min.x - rect.min.x) / cell).floor() as i64;
    let y0 = ((clip.min.y - rect.min.y) / cell).floor() as i64;
    let x1 = ((clip.max.x - rect.min.x) / cell).ceil() as i64;
    let y1 = ((clip.max.y - rect.min.y) / cell).ceil() as i64;
    if (x1 - x0) * (y1 - y0) > 40_000 {
        return; // too many cells; plain background is fine
    }
    let mut mesh = egui::Mesh::default();
    for y in y0..y1 {
        for x in x0..x1 {
            if (x + y) % 2 == 0 {
                continue;
            }
            let r = Rect::from_min_size(
                Pos2::new(rect.min.x + x as f32 * cell, rect.min.y + y as f32 * cell),
                Vec2::splat(cell),
            )
            .intersect(rect);
            mesh.add_colored_rect(r, b);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| image::Rgba([x as u8, y as u8, 7, 255]))
    }

    #[test]
    fn gutter_copies_neighbours_inside_the_image() {
        let img = numbered(40, 30);
        let ci = to_color_image_gutter(&img, 10, 8, 12, 9, 2);
        assert_eq!(ci.size, [16, 13]);
        // Texel (0,0) is image pixel (8,6); the content starts at (2,2) = (10,8).
        assert_eq!(ci.pixels[0], Color32::from_rgb(8, 6, 7));
        assert_eq!(ci.pixels[2 * 16 + 2], Color32::from_rgb(10, 8, 7));
        // Last texel = image (10+12+1, 8+9+1).
        assert_eq!(*ci.pixels.last().unwrap(), Color32::from_rgb(23, 18, 7));
    }

    #[test]
    fn gutter_clamps_at_image_borders() {
        let img = numbered(5, 4);
        let ci = to_color_image_gutter(&img, 0, 0, 5, 4, 2);
        assert_eq!(ci.size, [9, 8]);
        assert_eq!(ci.pixels.len(), 72);
        for oy in 0..8usize {
            for ox in 0..9usize {
                let x = (ox as i32 - 2).clamp(0, 4) as u8;
                let y = (oy as i32 - 2).clamp(0, 3) as u8;
                assert_eq!(ci.pixels[oy * 9 + ox], Color32::from_rgb(x, y, 7), "at {ox},{oy}");
            }
        }
        // Without a gutter it is a plain copy.
        let plain = to_color_image(&img, 1, 1, 3, 2);
        assert_eq!(plain.size, [3, 2]);
        assert_eq!(plain.pixels[0], Color32::from_rgb(1, 1, 7));
    }

    #[test]
    fn gutter_keeps_premultiplication() {
        let mut img = numbered(4, 4);
        img.put_pixel(0, 0, image::Rgba([200, 100, 50, 128]));
        let ci = to_color_image_gutter(&img, 0, 0, 2, 2, 1);
        let expect = Color32::from_rgba_unmultiplied(200, 100, 50, 128);
        assert_eq!(ci.pixels[0], expect); // clamped corner
        assert_eq!(ci.pixels[4 + 1], expect);
    }

    /// `cargo test --release -p lumen --no-default-features -- --ignored --nocapture bench_perf_`
    #[test]
    #[ignore]
    fn bench_perf_render() {
        let mut s = 1u32;
        let mut synth = |w: u32, h: u32, alpha: bool| {
            RgbaImage::from_fn(w, h, |x, y| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let n = (s >> 28) as u8;
                image::Rgba([(x % 256) as u8 ^ n, (y % 256) as u8, n, if alpha { (x % 256) as u8 } else { 255 }])
            })
        };
        let best = |f: &mut dyn FnMut()| {
            (0..5)
                .map(|_| {
                    let s = Instant::now();
                    f();
                    s.elapsed().as_secs_f64() * 1000.0
                })
                .fold(f64::INFINITY, f64::min)
        };
        for alpha in [false, true] {
            let img = Arc::new(synth(6000, 4000, alpha));
            let t = best(&mut || {
                std::hint::black_box(build_pyramid(img.clone()));
            });
            eprintln!("build_pyramid 24 MP alpha={alpha}: {t:.2} ms");
            let t = best(&mut || {
                for k in 0..8 {
                    std::hint::black_box(to_color_image_gutter(&img, k * TILE % 4000, 1024, TILE, TILE, GUTTER));
                }
            });
            eprintln!("8 tile copies alpha={alpha}: {t:.2} ms");
        }
    }

    #[test]
    fn cover_finds_the_tiles_under_a_rectangle() {
        // 1500x600 level: two tile columns, one row.
        let all = |_: usize| true;
        // The left half lies in tile 0 only, at its texture coordinates.
        let left = Rect::from_min_max(Pos2::ZERO, Pos2::new(0.5, 1.0));
        let p = cover(left, (1500, 600), all).unwrap();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].0, 0);
        assert_eq!(p[0].1, left);
        let g = GUTTER as f32;
        assert!((p[0].2.min.x - g / (1024.0 + 2.0 * g)).abs() < 1e-6);
        assert!((p[0].2.max.x - (g + 750.0) / (1024.0 + 2.0 * g)).abs() < 1e-6);
        assert!((p[0].2.max.y - (g + 600.0) / (600.0 + 2.0 * g)).abs() < 1e-6);
        // The right two thirds span both tiles, split at x = 1024.
        let right = Rect::from_min_max(Pos2::new(0.4, 0.0), Pos2::new(1.0, 1.0));
        let p = cover(right, (1500, 600), all).unwrap();
        assert_eq!(p.iter().map(|x| x.0).collect::<Vec<_>>(), vec![0, 1]);
        assert!((p[0].1.max.x - 1024.0 / 1500.0).abs() < 1e-6);
        assert!((p[1].1.min.x - 1024.0 / 1500.0).abs() < 1e-6);
        assert!((p[1].2.max.x - (g + 476.0) / (476.0 + 2.0 * g)).abs() < 1e-6);
        // Any tile missing: no cover.
        assert!(cover(right, (1500, 600), |i| i == 0).is_none());
        assert!(cover(left, (1500, 600), |i| i == 0).is_some());
        // The whole image of a 2x2-tile level.
        assert_eq!(cover(Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), (2048, 1100), all).unwrap().len(), 4);
    }

    #[test]
    fn upload_budget_is_shared_by_the_frame() {
        let ctx = egui::Context::default();
        let zero = std::time::Duration::ZERO;
        let f = FrameUploads::get(&ctx);
        assert!(f.left(0, zero) && f.left(MAX_TILE_UPLOADS - 1, zero) && !f.left(MAX_TILE_UPLOADS, zero));
        assert!(!f.left(0, UPLOAD_TIME));
        // A second image in the same frame gets what the first left over.
        f.add(&ctx, MAX_TILE_UPLOADS - 1, std::time::Duration::from_millis(1));
        let g = FrameUploads::get(&ctx);
        assert_eq!(g.tiles, MAX_TILE_UPLOADS - 1);
        assert!(!g.left(1, zero) && g.left(0, zero));
        // The next frame starts afresh.
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
        assert_eq!(FrameUploads::get(&ctx).tiles, 0);
    }

    #[test]
    fn gutter_uv_maps_content() {
        let uv = gutter_uv(1024, 1000, 2);
        assert!((uv.min.x - 2.0 / 1028.0).abs() < 1e-7);
        assert!((uv.max.x - 1026.0 / 1028.0).abs() < 1e-7);
        assert!((uv.min.y - 2.0 / 1004.0).abs() < 1e-7);
        assert!((uv.max.y - 1002.0 / 1004.0).abs() < 1e-7);
        assert_eq!(gutter_uv(10, 10, 0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)));
    }
}
