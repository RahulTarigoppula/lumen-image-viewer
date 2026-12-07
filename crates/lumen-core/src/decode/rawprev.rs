//! JPEG previews embedded in camera RAW files, found without decoding the
//! raw data: most RAW formats (CR2, NEF, ARW, DNG, ORF, RW2, PEF, ...) are
//! TIFF files whose IFDs point at one or more JPEGs, and Fujifilm RAF has
//! the offset of its preview in its header.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// A JPEG stream inside a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JpegRef {
    pub offset: u64,
    pub len: u64,
    pub width: u32,
    pub height: u32,
}

impl JpegRef {
    fn long_side(&self) -> u32 {
        self.width.max(self.height)
    }
}

/// IFDs read at most (the IFD chain, SubIFDs and the EXIF IFD of hostile files can loop).
const MAX_IFDS: usize = 32;
/// Entries read at most per IFD.
const MAX_ENTRIES: u16 = 1000;

/// Every baseline or progressive JPEG the file's TIFF structure (or RAF
/// header) points at, with its size from the JPEG's own header. Lossless
/// JPEG (the raw data of DNG and old Canon files) is left out.
pub fn find_jpegs<R: Read + Seek>(r: &mut R) -> Vec<JpegRef> {
    let file_len = r.seek(SeekFrom::End(0)).unwrap_or(0);
    let mut candidates: Vec<(u64, u64)> = Vec::new();
    let mut head = [0u8; 92];
    if r.seek(SeekFrom::Start(0)).is_err() || r.read_exact(&mut head[..8]).is_err() {
        return Vec::new();
    }
    if head.starts_with(b"FUJIFILM") {
        if r.read_exact(&mut head[8..]).is_ok() {
            let off = u32::from_be_bytes([head[84], head[85], head[86], head[87]]) as u64;
            let len = u32::from_be_bytes([head[88], head[89], head[90], head[91]]) as u64;
            candidates.push((off, len));
        }
    } else if let Some(t) = Tiff::new(&head[..8]) {
        candidates = t.jpegs(r);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (offset, len) in candidates {
        if len < 4 || offset.checked_add(len).is_none_or(|end| end > file_len) || !seen.insert(offset) {
            continue;
        }
        if let Some((width, height)) = jpeg_size(r, offset, len) {
            out.push(JpegRef { offset, len, width, height });
        }
    }
    out
}

/// The JPEGs of the file at `path` (empty when it has none or cannot be read).
pub fn find_jpegs_in_file(path: &Path) -> Vec<JpegRef> {
    match std::fs::File::open(path) {
        Ok(f) => find_jpegs(&mut std::io::BufReader::with_capacity(16 * 1024, f)),
        Err(_) => Vec::new(),
    }
}

/// The largest of `refs` (by pixel count).
pub fn largest(refs: &[JpegRef]) -> Option<JpegRef> {
    refs.iter().copied().max_by_key(|j| j.width as u64 * j.height as u64)
}

/// The smallest of `refs` whose longest side is at least `side` and that
/// `fits` accepts (e.g. has the image's aspect ratio).
pub fn smallest_at_least(refs: &[JpegRef], side: u32, fits: impl Fn(&JpegRef) -> bool) -> Option<JpegRef> {
    refs.iter().copied().filter(|j| j.long_side() >= side && fits(j)).min_by_key(|j| j.width as u64 * j.height as u64)
}

/// The bytes of `j` in the file at `path`.
pub fn read_jpeg(path: &Path, j: &JpegRef) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(j.offset))?;
    let mut buf = vec![0u8; j.len as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

/// Width and height from the frame header of the JPEG at `offset`; None when
/// it is not a JPEG, or a kind of JPEG other than baseline / progressive.
fn jpeg_size<R: Read + Seek>(r: &mut R, offset: u64, len: u64) -> Option<(u32, u32)> {
    r.seek(SeekFrom::Start(offset)).ok()?;
    let mut b = [0u8; 2];
    r.read_exact(&mut b).ok()?;
    if b != [0xFF, 0xD8] {
        return None;
    }
    let mut pos = 2u64;
    for _ in 0..256 {
        let mut m = [0u8; 4];
        r.read_exact(&mut m).ok()?;
        if m[0] != 0xFF {
            return None;
        }
        // Fill bytes before a marker.
        if m[1] == 0xFF {
            r.seek(SeekFrom::Current(-3)).ok()?;
            pos += 1;
            continue;
        }
        let seg = u16::from_be_bytes([m[2], m[3]]) as u64;
        match m[1] {
            // Baseline, extended, progressive.
            0xC0..=0xC2 => {
                let mut f = [0u8; 5];
                r.read_exact(&mut f).ok()?;
                let h = u16::from_be_bytes([f[1], f[2]]) as u32;
                let w = u16::from_be_bytes([f[3], f[4]]) as u32;
                return (w > 0 && h > 0).then_some((w, h));
            }
            // Lossless, hierarchical or arithmetic: not for us. Image data
            // before any frame header: not a JPEG we can use.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xDA | 0xD9 => return None,
            _ => {}
        }
        if seg < 2 {
            return None;
        }
        pos += 2 + seg;
        if pos >= len {
            return None;
        }
        r.seek(SeekFrom::Start(offset + pos)).ok()?;
    }
    None
}

/// Byte order of a TIFF file.
#[derive(Clone, Copy)]
struct Tiff {
    le: bool,
    ifd0: u32,
}

impl Tiff {
    fn new(h: &[u8]) -> Option<Tiff> {
        let le = match &h[..2] {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let t = Tiff { le, ifd0: 0 };
        // 42 (TIFF), "RO" / "RS" (Olympus ORF), 0x55 (Panasonic RW2).
        if !matches!(t.u16(&h[2..4]), 42 | 0x4F52 | 0x5352 | 0x55) {
            return None;
        }
        Some(Tiff { ifd0: t.u32(&h[4..8]), ..t })
    }

    fn u16(&self, b: &[u8]) -> u16 {
        let a = [b[0], b[1]];
        if self.le { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) }
    }

    fn u32(&self, b: &[u8]) -> u32 {
        let a = [b[0], b[1], b[2], b[3]];
        if self.le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) }
    }

    /// The first value of an entry (`ty` SHORT or LONG, count 1, held in the entry).
    fn value(&self, ty: u16, v: &[u8]) -> u32 {
        if ty == 3 { self.u16(v) as u32 } else { self.u32(v) }
    }

    /// (offset, length) of every JPEG the IFDs point at.
    fn jpegs<R: Read + Seek>(&self, r: &mut R) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut queue = vec![self.ifd0 as u64];
        let mut visited = HashSet::new();
        while let Some(at) = queue.pop() {
            if at == 0 || visited.len() >= MAX_IFDS || !visited.insert(at) {
                continue;
            }
            let Some(ifd) = self.read_ifd(r, at) else { continue };
            if let (Some(o), Some(l)) = (ifd.jpeg_offset, ifd.jpeg_len) {
                out.push((o as u64, l as u64));
            }
            // A JPEG stored as the IFD's only strip (Canon CR2 IFD0, DNG previews).
            if matches!(ifd.compression, Some(6 | 7)) {
                if let (Some(o), Some(l)) = (ifd.strip_offset, ifd.strip_len) {
                    out.push((o as u64, l as u64));
                }
            }
            if let Some(p) = ifd.jpg_from_raw {
                out.push(p);
            }
            queue.extend(ifd.children.iter().map(|&c| c as u64));
            queue.push(ifd.next as u64);
        }
        out
    }

    fn read_ifd<R: Read + Seek>(&self, r: &mut R, at: u64) -> Option<Ifd> {
        r.seek(SeekFrom::Start(at)).ok()?;
        let mut n = [0u8; 2];
        r.read_exact(&mut n).ok()?;
        let count = self.u16(&n);
        if count == 0 || count > MAX_ENTRIES {
            return None;
        }
        let mut raw = vec![0u8; count as usize * 12 + 4];
        r.read_exact(&mut raw).ok()?;
        let mut ifd = Ifd { next: self.u32(&raw[count as usize * 12..]), ..Default::default() };
        let mut sub_ifds: Option<(u32, u32)> = None;
        for e in raw[..count as usize * 12].chunks_exact(12) {
            let tag = self.u16(&e[0..2]);
            let ty = self.u16(&e[2..4]);
            let n = self.u32(&e[4..8]);
            let v = &e[8..12];
            let single = n == 1 && matches!(ty, 3 | 4 | 13);
            match tag {
                0x0103 if single => ifd.compression = Some(self.value(ty, v)),
                0x0111 if single => ifd.strip_offset = Some(self.value(ty, v)),
                0x0117 if single => ifd.strip_len = Some(self.value(ty, v)),
                0x0201 if single => ifd.jpeg_offset = Some(self.value(ty, v)),
                0x0202 if single => ifd.jpeg_len = Some(self.value(ty, v)),
                // SubIFDs: one offset in the entry, or a list elsewhere.
                0x014A if matches!(ty, 4 | 13) && n >= 1 => {
                    if n == 1 {
                        ifd.children.push(self.u32(v));
                    } else {
                        sub_ifds = Some((self.u32(v), n.min(MAX_IFDS as u32)));
                    }
                }
                // EXIF IFD.
                0x8769 if single => ifd.children.push(self.value(ty, v)),
                // Panasonic RW2 JpgFromRaw: the JPEG bytes are the value.
                0x002E if ty == 7 && n > 4 => ifd.jpg_from_raw = Some((self.u32(v) as u64, n as u64)),
                _ => {}
            }
        }
        if let Some((list, n)) = sub_ifds {
            if r.seek(SeekFrom::Start(list as u64)).is_ok() {
                let mut b = vec![0u8; n as usize * 4];
                if r.read_exact(&mut b).is_ok() {
                    ifd.children.extend(b.chunks_exact(4).map(|c| self.u32(c)));
                }
            }
        }
        Some(ifd)
    }
}

#[derive(Default)]
struct Ifd {
    compression: Option<u32>,
    strip_offset: Option<u32>,
    strip_len: Option<u32>,
    jpeg_offset: Option<u32>,
    jpeg_len: Option<u32>,
    jpg_from_raw: Option<(u64, u64)>,
    children: Vec<u32>,
    next: u32,
}

/// A minimal little-endian TIFF whose IFD0 points at `jpeg` (0x201/0x202),
/// like a camera RAW file, for tests.
#[cfg(test)]
pub(crate) fn tiff_with_jpeg(jpeg: &[u8]) -> Vec<u8> {
    let mut v = b"II*\0".to_vec();
    v.extend_from_slice(&8u32.to_le_bytes());
    let data_at = 8 + 2 + 2 * 12 + 4;
    v.extend_from_slice(&2u16.to_le_bytes());
    for (tag, value) in [(0x0201u16, data_at as u32), (0x0202, jpeg.len() as u32)] {
        v.extend_from_slice(&tag.to_le_bytes());
        v.extend_from_slice(&4u16.to_le_bytes());
        v.extend_from_slice(&1u32.to_le_bytes());
        v.extend_from_slice(&value.to_le_bytes());
    }
    v.extend_from_slice(&0u32.to_le_bytes());
    v.extend_from_slice(jpeg);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn jpeg(w: u16, h: u16) -> Vec<u8> {
        let rgb: Vec<u8> = (0..w as usize * h as usize).flat_map(|i| [(i * 3) as u8, 90, 160]).collect();
        let mut out = Vec::new();
        jpeg_encoder::Encoder::new(&mut out, 80).encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
        out
    }

    /// A lossless JPEG header (SOF3), like the raw data of a DNG.
    fn lossless_jpeg() -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xC3, 0, 11, 8, 0, 64, 0, 64, 1, 1, 0x11, 0];
        v.extend_from_slice(&[0u8; 64]);
        v.extend_from_slice(&[0xFF, 0xD9]);
        v
    }

    /// A TIFF writer for tests: IFDs of (tag, type, count, value) whose data
    /// is placed by the caller.
    struct W {
        le: bool,
        buf: Vec<u8>,
    }

    impl W {
        fn new(le: bool, magic: u16) -> W {
            let mut w = W { le, buf: if le { b"II".to_vec() } else { b"MM".to_vec() } };
            w.u16(magic);
            w.u32(0);
            w
        }
        fn u16(&mut self, v: u16) {
            let b = if self.le { v.to_le_bytes() } else { v.to_be_bytes() };
            self.buf.extend_from_slice(&b);
        }
        fn u32(&mut self, v: u32) {
            let b = if self.le { v.to_le_bytes() } else { v.to_be_bytes() };
            self.buf.extend_from_slice(&b);
        }
        fn blob(&mut self, b: &[u8]) -> u32 {
            let at = self.buf.len() as u32;
            self.buf.extend_from_slice(b);
            at
        }
        /// Write an IFD; returns its offset. `next` is patched later with [`W::link`].
        fn ifd(&mut self, entries: &[(u16, u16, u32, u32)]) -> u32 {
            let at = self.buf.len() as u32;
            self.u16(entries.len() as u16);
            for &(tag, ty, n, v) in entries {
                self.u16(tag);
                self.u16(ty);
                self.u32(n);
                if ty == 3 && n == 1 {
                    self.u16(v as u16);
                    self.u16(0);
                } else {
                    self.u32(v);
                }
            }
            self.u32(0);
            at
        }
        fn set_u32(&mut self, at: u32, v: u32) {
            let b = if self.le { v.to_le_bytes() } else { v.to_be_bytes() };
            self.buf[at as usize..at as usize + 4].copy_from_slice(&b);
        }
    }

    /// IFD0 with a small JPEG thumbnail (0x201/0x202), a SubIFD holding a
    /// bigger JPEG as its strip, and a SubIFD with lossless raw data.
    fn camera_like(le: bool) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (small, big, raw) = (jpeg(64, 48), jpeg(320, 240), lossless_jpeg());
        let mut w = W::new(le, 42);
        let s = w.blob(&small);
        let b = w.blob(&big);
        let l = w.blob(&raw);
        let sub_big = w.ifd(&[(0x0103, 3, 1, 6), (0x0111, 4, 1, b), (0x0117, 4, 1, big.len() as u32)]);
        let sub_raw = w.ifd(&[(0x0103, 3, 1, 7), (0x0111, 4, 1, l), (0x0117, 4, 1, raw.len() as u32)]);
        let list = w.blob(&[0u8; 8]);
        w.set_u32(list, sub_big);
        w.set_u32(list + 4, sub_raw);
        let ifd0 = w.ifd(&[(0x0201, 4, 1, s), (0x0202, 4, 1, small.len() as u32), (0x014A, 4, 2, list)]);
        w.set_u32(4, ifd0);
        (w.buf, small, big)
    }

    #[test]
    fn finds_jpegs_in_tiff_ifds() {
        for le in [true, false] {
            let (file, small, big) = camera_like(le);
            let found = find_jpegs(&mut Cursor::new(&file));
            let mut sizes: Vec<(u32, u32)> = found.iter().map(|j| (j.width, j.height)).collect();
            sizes.sort();
            assert_eq!(sizes, vec![(64, 48), (320, 240)], "le={le}");
            let l = largest(&found).unwrap();
            assert_eq!((l.width, l.height), (320, 240));
            assert_eq!(&file[l.offset as usize..(l.offset + l.len) as usize], &big[..]);
            let s = smallest_at_least(&found, 60, |_| true).unwrap();
            assert_eq!(&file[s.offset as usize..(s.offset + s.len) as usize], &small[..]);
            assert_eq!(smallest_at_least(&found, 100, |_| true).unwrap().width, 320);
            assert!(smallest_at_least(&found, 400, |_| true).is_none());
            assert!(smallest_at_least(&found, 60, |j| j.width > 100).is_some_and(|j| j.width == 320));
            // The decoded JPEG is the one written.
            let img = image::load_from_memory(&file[l.offset as usize..(l.offset + l.len) as usize]).unwrap();
            assert_eq!((img.width(), img.height()), (320, 240));
        }
    }

    #[test]
    fn finds_rw2_and_raf_previews() {
        let j = jpeg(96, 64);
        // Panasonic RW2: magic 0x55, JpgFromRaw (0x2E) holds the bytes.
        let mut w = W::new(true, 0x55);
        let at = w.blob(&j);
        let ifd0 = w.ifd(&[(0x002E, 7, j.len() as u32, at)]);
        w.set_u32(4, ifd0);
        let found = find_jpegs(&mut Cursor::new(&w.buf));
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].width, found[0].height), (96, 64));
        // Fujifilm RAF: offset and length at 84 and 88 (big-endian).
        let mut raf = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
        raf.resize(100, 0);
        let off = raf.len() as u32;
        raf[84..88].copy_from_slice(&off.to_be_bytes());
        raf[88..92].copy_from_slice(&(j.len() as u32).to_be_bytes());
        raf.extend_from_slice(&j);
        let found = find_jpegs(&mut Cursor::new(&raf));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].offset, off as u64);
    }

    #[test]
    fn hostile_files_do_not_hang_or_panic() {
        // IFD pointing at itself, entries past the end, offsets out of range.
        let mut w = W::new(true, 42);
        let ifd0 = w.ifd(&[(0x0201, 4, 1, 0xFFFF_FF00), (0x0202, 4, 1, 0xFFFF), (0x014A, 4, 1, 8), (0x8769, 4, 1, 8)]);
        w.set_u32(4, ifd0);
        let next = w.buf.len() as u32 - 4;
        w.set_u32(next, ifd0);
        assert!(find_jpegs(&mut Cursor::new(&w.buf)).is_empty());
        for cut in [0usize, 3, 8, 12, 20] {
            let (file, _, _) = camera_like(true);
            let _ = find_jpegs(&mut Cursor::new(&file[..cut.min(file.len())]));
        }
        assert!(find_jpegs(&mut Cursor::new(b"not a tiff at all")).is_empty());
        // A JPEG pointer whose data is not a JPEG.
        let mut w = W::new(true, 42);
        let at = w.blob(&[0u8; 64]);
        let ifd0 = w.ifd(&[(0x0201, 4, 1, at), (0x0202, 4, 1, 64)]);
        w.set_u32(4, ifd0);
        assert!(find_jpegs(&mut Cursor::new(&w.buf)).is_empty());
    }
}
