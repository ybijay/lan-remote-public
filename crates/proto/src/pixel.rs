//! Pixel conversions between 32-bit capture/display formats and RGB565.

/// BGRA8 (Windows DXGI/GDI and macOS capture order) to RGB565.
#[inline]
pub fn bgra_to_565(b: u8, g: u8, r: u8) -> u16 {
    ((r as u16 & 0xf8) << 8) | ((g as u16 & 0xfc) << 3) | (b as u16 >> 3)
}

/// RGB565 to `0x00RRGGBB`, the format `softbuffer` and most blitters expect.
/// Low bits are filled by replication so white stays white.
#[inline]
pub fn rgb565_to_xrgb(p: u16) -> u32 {
    let r = ((p >> 11) & 0x1f) as u32;
    let g = ((p >> 5) & 0x3f) as u32;
    let b = (p & 0x1f) as u32;
    let r = (r << 3) | (r >> 2);
    let g = (g << 2) | (g >> 4);
    let b = (b << 3) | (b >> 2);
    (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extremes() {
        assert_eq!(bgra_to_565(255, 255, 255), 0xffff);
        assert_eq!(bgra_to_565(0, 0, 0), 0);
        assert_eq!(rgb565_to_xrgb(0xffff), 0x00ff_ffff);
        assert_eq!(rgb565_to_xrgb(0), 0);
        assert_eq!(rgb565_to_xrgb(bgra_to_565(0, 0, 255)), 0x00ff_0000);
    }
}
