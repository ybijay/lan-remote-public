//! Dirty-tile encoder (server) and decoder (client).

use crate::pixel::{bgra_to_565, rgb565_to_xrgb};
use crate::{Encoding, TileData, TILE};
use std::io;

/// Remembers the previous screen and emits only tiles that changed.
pub struct Encoder {
    width: usize,
    height: usize,
    prev: Vec<u8>, // packed BGRA, width * 4 bytes per row
    have_prev: bool,
    scratch: Vec<u8>,
}

impl Encoder {
    pub fn new(width: u16, height: u16) -> Self {
        let (w, h) = (width as usize, height as usize);
        Encoder {
            width: w,
            height: h,
            prev: vec![0; w * h * 4],
            have_prev: false,
            scratch: Vec::new(),
        }
    }

    pub fn size(&self) -> (u16, u16) {
        (self.width as u16, self.height as u16)
    }

    /// True until the first full frame has been encoded.
    pub fn needs_full(&self) -> bool {
        !self.have_prev
    }

    /// Makes the next `encode` send every tile.
    pub fn force_full(&mut self) {
        self.have_prev = false;
    }

    /// Encodes the changed tiles of a BGRA screen whose rows are `stride` bytes apart.
    pub fn encode(&mut self, bgra: &[u8], stride: usize) -> Vec<TileData> {
        assert!(
            stride >= self.width * 4
                && bgra.len() >= stride * (self.height.max(1) - 1) + self.width * 4
        );
        let t = TILE as usize;
        let mut out = Vec::new();
        for ty in (0..self.height).step_by(t) {
            let th = t.min(self.height - ty);
            for tx in (0..self.width).step_by(t) {
                let tw = t.min(self.width - tx);
                let row_bytes = tw * 4;
                let changed = !self.have_prev
                    || (ty..ty + th).any(|y| {
                        let s = y * stride + tx * 4;
                        let p = y * self.width * 4 + tx * 4;
                        bgra[s..s + row_bytes] != self.prev[p..p + row_bytes]
                    });
                if !changed {
                    continue;
                }
                for y in ty..ty + th {
                    let s = y * stride + tx * 4;
                    let p = y * self.width * 4 + tx * 4;
                    self.prev[p..p + row_bytes].copy_from_slice(&bgra[s..s + row_bytes]);
                }
                out.push(self.encode_tile(bgra, stride, tx, ty, tw, th));
            }
        }
        self.have_prev = true;
        out
    }

    fn encode_tile(
        &mut self,
        bgra: &[u8],
        stride: usize,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
    ) -> TileData {
        self.scratch.clear();
        let first = {
            let s = y * stride + x * 4;
            bgra_to_565(bgra[s], bgra[s + 1], bgra[s + 2])
        };
        let mut solid = true;
        for row in y..y + h {
            let s = row * stride + x * 4;
            for px in bgra[s..s + w * 4].chunks_exact(4) {
                let p = bgra_to_565(px[0], px[1], px[2]);
                solid &= p == first;
                self.scratch.extend_from_slice(&p.to_le_bytes());
            }
        }
        let (encoding, data) = if solid {
            (Encoding::Solid, first.to_le_bytes().to_vec())
        } else {
            let c = lz4_flex::compress_prepend_size(&self.scratch);
            if c.len() < self.scratch.len() {
                (Encoding::Lz4, c)
            } else {
                (Encoding::Raw, self.scratch.clone())
            }
        };
        TileData {
            x: x as u16,
            y: y as u16,
            w: w as u16,
            h: h as u16,
            encoding,
            data,
        }
    }
}

/// Client-side framebuffer in `0x00RRGGBB`, ready to blit.
pub struct Framebuffer {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
    /// Bounding box (x0, y0, x1, y1) of pixels changed since `take_dirty`.
    dirty: Option<(usize, usize, usize, usize)>,
}

impl Framebuffer {
    pub fn new(width: u16, height: u16) -> Self {
        let (w, h) = (width as usize, height as usize);
        Framebuffer {
            width: w,
            height: h,
            pixels: vec![0; w * h],
            dirty: Some((0, 0, w, h)),
        }
    }

    /// Returns and clears the region changed since the last call.
    pub fn take_dirty(&mut self) -> Option<(usize, usize, usize, usize)> {
        self.dirty.take()
    }

    fn mark(&mut self, x: usize, y: usize, w: usize, h: usize) {
        let r = (x, y, x + w, y + h);
        self.dirty = Some(match self.dirty {
            None => r,
            Some(d) => (d.0.min(r.0), d.1.min(r.1), d.2.max(r.2), d.3.max(r.3)),
        });
    }

    pub fn apply(&mut self, t: &TileData) -> io::Result<()> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
        let (x, y, w, h) = (t.x as usize, t.y as usize, t.w as usize, t.h as usize);
        if x + w > self.width || y + h > self.height {
            return Err(bad("tile outside framebuffer"));
        }
        self.mark(x, y, w, h);
        let n = w * h;
        let fill = |pixels: &mut [u32], src: &mut dyn Iterator<Item = u32>| {
            for row in y..y + h {
                let d = row * self.width + x;
                for (dst, v) in pixels[d..d + w].iter_mut().zip(&mut *src) {
                    *dst = v;
                }
            }
        };
        match t.encoding {
            Encoding::Solid => {
                if t.data.len() != 2 {
                    return Err(bad("solid tile must be 2 bytes"));
                }
                let c = rgb565_to_xrgb(u16::from_le_bytes([t.data[0], t.data[1]]));
                fill(&mut self.pixels, &mut std::iter::repeat(c));
            }
            Encoding::Raw | Encoding::Lz4 => {
                let raw;
                let bytes: &[u8] = if t.encoding == Encoding::Lz4 {
                    raw = lz4_flex::decompress_size_prepended(&t.data)
                        .map_err(|_| bad("lz4 decode failed"))?;
                    &raw
                } else {
                    &t.data
                };
                if bytes.len() != n * 2 {
                    return Err(bad("tile size mismatch"));
                }
                let mut it = bytes
                    .chunks_exact(2)
                    .map(|c| rgb565_to_xrgb(u16::from_le_bytes([c[0], c[1]])));
                fill(&mut self.pixels, &mut it);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        let mut v = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let [b, g, r] = f(x, y);
                v.extend_from_slice(&[b, g, r, 255]);
            }
        }
        v
    }

    #[test]
    fn full_then_incremental() {
        let (w, h) = (150usize, 70usize); // non-multiple of 64 exercises edge tiles
        let mut enc = Encoder::new(w as u16, h as u16);
        let mut fb = Framebuffer::new(w as u16, h as u16);

        let s1 = screen(w, h, |x, y| [(x * 3) as u8, (y * 5) as u8, 200]);
        let tiles = enc.encode(&s1, w * 4);
        assert_eq!(tiles.len(), 3 * 2);
        for t in &tiles {
            fb.apply(t).unwrap();
        }
        assert_eq!(fb.pixels[0], rgb565_to_xrgb(bgra_to_565(0, 0, 200)));

        // Nothing changed: nothing sent.
        assert!(enc.encode(&s1, w * 4).is_empty());

        // Change one pixel in the bottom-right tile.
        let mut s2 = s1.clone();
        let i = (69 * w + 149) * 4;
        s2[i..i + 3].copy_from_slice(&[255, 255, 255]);
        let tiles = enc.encode(&s2, w * 4);
        assert_eq!(tiles.len(), 1);
        assert_eq!(
            (tiles[0].x, tiles[0].y, tiles[0].w, tiles[0].h),
            (128, 64, 22, 6)
        );
        fb.apply(&tiles[0]).unwrap();
        assert_eq!(fb.pixels[69 * w + 149], 0x00ff_ffff);
    }

    #[test]
    fn solid_and_padded_stride() {
        let (w, h) = (64usize, 64usize);
        let stride = w * 4 + 32;
        let buf = vec![0x10u8; stride * h];
        let mut enc = Encoder::new(w as u16, h as u16);
        let tiles = enc.encode(&buf, stride);
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].encoding, Encoding::Solid);
    }

    #[test]
    fn tracks_dirty_region() {
        let mut fb = Framebuffer::new(200, 100);
        assert_eq!(fb.take_dirty(), Some((0, 0, 200, 100)));
        assert_eq!(fb.take_dirty(), None);
        let solid = |x, y| TileData {
            x,
            y,
            w: 10,
            h: 10,
            encoding: Encoding::Solid,
            data: vec![0, 0],
        };
        fb.apply(&solid(20, 30)).unwrap();
        fb.apply(&solid(100, 5)).unwrap();
        assert_eq!(fb.take_dirty(), Some((20, 5, 110, 40)));
    }

    #[test]
    fn rejects_out_of_bounds_tile() {
        let mut fb = Framebuffer::new(10, 10);
        let t = TileData {
            x: 8,
            y: 0,
            w: 4,
            h: 1,
            encoding: Encoding::Solid,
            data: vec![0, 0],
        };
        assert!(fb.apply(&t).is_err());
    }
}
