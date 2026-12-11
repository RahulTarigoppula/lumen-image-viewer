//! Thumbnails Windows already made: Explorer keeps a thumbnail cache, so a
//! HEIC, RAW or video folder that was ever shown in Explorer has its
//! thumbnails there. Only the cache is read (nothing is generated here); on
//! a miss, or anything unexpected, the caller decodes the file as usual.

use image::RgbaImage;
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_INCACHEONLY, SIIGBF_THUMBNAILONLY};

/// True for files whose thumbnails cost a full decode (HEIF has no reduced
/// size decode) or a video engine, worth looking up in Windows' cache first.
pub fn worth_trying(ext: &str) -> bool {
    matches!(ext, "heic" | "heif" | "hif" | "avif") || crate::formats::is_raw_ext(ext) || crate::video::is_video_ext(ext)
}

/// Windows' cached thumbnail of `path` fitted into `max_side`, when the cache
/// has one at least that big. Never generates one.
pub fn cached(path: &Path, max_side: u32) -> Option<RgbaImage> {
    // COM on this thread (the WIC factory initialises it).
    super::wic::with_factory(|_| Ok(())).ok()?;
    let img = unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(super::wic::long_path(path).as_os_str()), None).ok()?;
        let side = max_side.min(i32::MAX as u32) as i32;
        let bitmap = factory.GetImage(SIZE { cx: side, cy: side }, SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let img = bitmap_to_rgba(bitmap);
        let _ = DeleteObject(bitmap.into());
        img?
    };
    if img.width().max(img.height()) < max_side {
        return None;
    }
    if crate::video::is_video_ext(&crate::formats::ext_of(path)) && has_side_bands(&img) {
        return None;
    }
    Some(crate::imaging::resize_to_fit(&img, max_side, max_side))
}

/// The pixels of a 32-bit top-down copy of `bitmap`.
unsafe fn bitmap_to_rgba(bitmap: HBITMAP) -> Option<RgbaImage> {
    unsafe {
        let mut bm = BITMAP::default();
        if GetObjectW(bitmap.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut _)) == 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth.unsigned_abs(), bm.bmHeight.unsigned_abs());
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return None;
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                // Negative: rows top to bottom.
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let dc = CreateCompatibleDC(None);
        let rows = GetDIBits(dc, bitmap, 0, h, Some(buf.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        if rows != h as i32 {
            return None;
        }
        bgra_to_rgba(&mut buf);
        RgbaImage::from_raw(w, h, buf)
    }
}

/// Shell bitmaps are BGRA, premultiplied; 32-bit copies of opaque images
/// often carry no alpha at all (every byte 0).
fn bgra_to_rgba(buf: &mut [u8]) {
    let no_alpha = buf.chunks_exact(4).all(|p| p[3] == 0);
    for p in buf.chunks_exact_mut(4) {
        p.swap(0, 2);
        if no_alpha {
            p[3] = 255;
        } else if p[3] != 255 && p[3] != 0 {
            let a = p[3] as u32;
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// True when both side edges are near black while the middle is not: the
/// film strip Windows draws around some video thumbnails (or a pillarboxed
/// frame); Lumen makes its own then.
fn has_side_bands(img: &RgbaImage) -> bool {
    let (w, h) = img.dimensions();
    let band = (w / 16).max(1);
    let mean = |x0: u32, x1: u32| {
        let mut sum = 0u64;
        let mut n = 0u64;
        for y in (0..h).step_by(4) {
            for x in x0..x1 {
                let p = img.get_pixel(x, y).0;
                sum += (p[0] as u64 * 3 + p[1] as u64 * 6 + p[2] as u64) / 10;
                n += 1;
            }
        }
        sum / n.max(1)
    };
    let (left, right, middle) = (mean(0, band), mean(w - band, w), mean(w / 4, w * 3 / 4));
    left < 24 && right < 24 && middle > left + 24
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_conversion() {
        // No alpha anywhere: opaque.
        let mut b = vec![10, 20, 30, 0, 40, 50, 60, 0];
        bgra_to_rgba(&mut b);
        assert_eq!(b, vec![30, 20, 10, 255, 60, 50, 40, 255]);
        // Premultiplied half-transparent pixel.
        let mut b = vec![50, 0, 100, 128, 1, 2, 3, 255];
        bgra_to_rgba(&mut b);
        assert_eq!(b, vec![199, 0, 100, 128, 3, 2, 1, 255]);
    }

    #[test]
    fn side_bands() {
        let mut img = RgbaImage::from_pixel(160, 90, image::Rgba([120, 130, 140, 255]));
        assert!(!has_side_bands(&img));
        for y in 0..90 {
            for x in (0..10).chain(150..160) {
                img.put_pixel(x, y, image::Rgba([5, 5, 5, 255]));
            }
        }
        assert!(has_side_bands(&img));
        assert!(!has_side_bands(&RgbaImage::from_pixel(160, 90, image::Rgba([0, 0, 0, 255]))));
    }

    #[test]
    fn missing_files_fall_through() {
        let p = std::env::temp_dir().join("lumen-no-such-file-shellthumb.heic");
        assert!(cached(&p, 256).is_none());
        assert!(worth_trying("heic") && worth_trying("cr3") && worth_trying("mp4"));
        assert!(!worth_trying("jpg") && !worth_trying("png"));
    }
}
