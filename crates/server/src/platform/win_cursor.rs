//! Reads the Windows mouse pointer's current shape (GetCursorInfo + GetIconInfo).

use crate::CursorImage;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, HCURSOR, ICONINFO,
};

const POLL_EVERY: Duration = Duration::from_millis(30);

pub struct WinCursor {
    /// Last handle sent; null means "hidden" was sent; `None` = nothing sent yet.
    last: Option<HCURSOR>,
    next: Instant,
}

unsafe impl Send for WinCursor {}

impl Default for WinCursor {
    fn default() -> Self {
        WinCursor {
            last: None,
            next: Instant::now(),
        }
    }
}

impl WinCursor {
    pub fn poll(&mut self) -> Option<CursorImage> {
        let now = Instant::now();
        if now < self.next {
            return None;
        }
        self.next = now + POLL_EVERY;
        unsafe {
            let mut ci: CURSORINFO = zeroed();
            ci.cbSize = size_of::<CURSORINFO>() as u32;
            if GetCursorInfo(&mut ci) == 0 {
                return None;
            }
            let h = if ci.flags & CURSOR_SHOWING == 0 {
                null_mut()
            } else {
                ci.hCursor
            };
            if self.last == Some(h) {
                return None;
            }
            self.last = Some(h);
            if h.is_null() {
                return Some(CursorImage {
                    hot_x: 0,
                    hot_y: 0,
                    width: 0,
                    height: 0,
                    rgba: Vec::new(),
                });
            }
            // If reading fails, send nothing; we'll retry when the shape changes.
            read_cursor(h)
        }
    }
}

/// Reads `bmp` as top-down 32-bit pixels (BGRA).
unsafe fn dib_bits(dc: HDC, bmp: HBITMAP, w: i32, h: i32) -> Option<Vec<u8>> {
    let mut bi: BITMAPINFO = zeroed();
    bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = w;
    bi.bmiHeader.biHeight = -h;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    bi.bmiHeader.biCompression = BI_RGB;
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let n = GetDIBits(
        dc,
        bmp,
        0,
        h as u32,
        buf.as_mut_ptr().cast(),
        &mut bi,
        DIB_RGB_COLORS,
    );
    (n == h).then_some(buf)
}

unsafe fn read_cursor(h: HCURSOR) -> Option<CursorImage> {
    let mut ii: ICONINFO = zeroed();
    if GetIconInfo(h, &mut ii) == 0 {
        return None;
    }
    let result = (|| {
        let mut bm: BITMAP = zeroed();
        if GetObjectW(
            ii.hbmMask,
            size_of::<BITMAP>() as i32,
            (&mut bm as *mut BITMAP).cast(),
        ) == 0
        {
            return None;
        }
        let w = bm.bmWidth;
        let mono = ii.hbmColor.is_null();
        // A monochrome cursor's mask holds AND (top half) and XOR (bottom half).
        let h = if mono { bm.bmHeight / 2 } else { bm.bmHeight };
        if w <= 0 || h <= 0 || w > 256 || h > 256 {
            return None;
        }
        let dc = GetDC(null_mut());
        let mask = dib_bits(dc, ii.hbmMask, w, if mono { h * 2 } else { h });
        let color = if mono {
            None
        } else {
            dib_bits(dc, ii.hbmColor, w, h)
        };
        ReleaseDC(null_mut(), dc);
        let mask = mask?;
        let n = (w * h) as usize;
        let mut rgba = vec![0u8; n * 4];
        if let Some(c) = color {
            let has_alpha = c.chunks_exact(4).any(|p| p[3] != 0);
            for i in 0..n {
                let (b, g, r, a) = (c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]);
                let a = if has_alpha {
                    a
                } else if mask[i * 4] == 0 {
                    255
                } else {
                    0
                };
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
            }
        } else {
            for i in 0..n {
                let and = mask[i * 4] != 0;
                let xor = mask[(n + i) * 4] != 0;
                // AND/XOR: 0/0 black, 0/1 white, 1/0 transparent, 1/1 "invert" (drawn black).
                let px = match (and, xor) {
                    (false, false) => [0, 0, 0, 255],
                    (false, true) => [255, 255, 255, 255],
                    (true, false) => [0, 0, 0, 0],
                    (true, true) => [0, 0, 0, 255],
                };
                rgba[i * 4..i * 4 + 4].copy_from_slice(&px);
            }
        }
        Some(CursorImage {
            hot_x: (ii.xHotspot as i32).clamp(0, w - 1) as u16,
            hot_y: (ii.yHotspot as i32).clamp(0, h - 1) as u16,
            width: w as u16,
            height: h as u16,
            rgba,
        })
    })();
    if !ii.hbmMask.is_null() {
        DeleteObject(ii.hbmMask);
    }
    if !ii.hbmColor.is_null() {
        DeleteObject(ii.hbmColor);
    }
    result
}
