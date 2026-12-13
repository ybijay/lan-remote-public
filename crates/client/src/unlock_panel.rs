//! The panel drawn over a locked remote Mac: what to type, what happened,
//! and a dot per typed character.

#![cfg_attr(
    not(any(windows, target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]

use lanr_proto::UnlockOutcome;

/// The password of a locked remote Mac, as it is typed in the viewer.
#[derive(Default)]
pub struct Unlock {
    /// The remote is locked and takes a password to unlock.
    pub can: bool,
    pub typed: String,
    /// Sent; waiting for the result.
    pub busy: bool,
    /// The last result, shown until the next key.
    pub result: Option<UnlockOutcome>,
}

impl Unlock {
    /// Which line of `unlock_text.bin` to show, and whether it is a problem.
    fn line(&self) -> (usize, bool) {
        if self.busy {
            return (1, false);
        }
        match (self.result, self.typed.is_empty()) {
            (Some(UnlockOutcome::Done), true) => (1, false),
            (Some(UnlockOutcome::WrongPassword), true) => (2, true),
            (Some(UnlockOutcome::NoScreenSharing), true) => (3, true),
            (Some(UnlockOutcome::Failed), true) => (4, true),
            _ => (0, false),
        }
    }

    pub fn prompt(&self) -> String {
        match self.line() {
            (0, _) if !self.typed.is_empty() => format!(
                "Mac password: {} typed, press Return to unlock",
                self.typed.chars().count()
            ),
            (0, _) => "REMOTE MAC IS LOCKED: type its password here and press Return \
                       (if it lists users, click yours first)"
                .into(),
            (1, _) => "Unlocking the Mac...".into(),
            (2, _) => "Wrong password: type the Mac's password again and press Return".into(),
            (3, _) => "Can't unlock from here: turn on Screen Sharing on that Mac".into(),
            _ => "Unlocking didn't work: try again, or unlock it at that Mac".into(),
        }
    }
}

/// The lines shown over a locked Mac, pre-rendered at 2x by
/// assets/make-unlock-text.py: per line, u16 width, u16 height, then alpha.
static UNLOCK_TEXT: &[u8] = include_bytes!("unlock_text.bin");

/// Line `n` of `UNLOCK_TEXT`: (width, height, alpha).
fn unlock_text(n: usize) -> Option<(usize, usize, &'static [u8])> {
    let mut b = UNLOCK_TEXT;
    for i in 0.. {
        if b.len() < 4 {
            return None;
        }
        let w = u16::from_le_bytes([b[0], b[1]]) as usize;
        let h = u16::from_le_bytes([b[2], b[3]]) as usize;
        let data = b.get(4..4 + w * h)?;
        if i == n {
            return Some((w, h, data));
        }
        b = &b[4 + w * h..];
    }
    None
}

/// A panel at the bottom of the window while the remote Mac is locked: what
/// to do (or what happened), and a dot per typed character, like the lock
/// screen's own field. The text is drawn large so it can't be missed, and
/// at half size only when the window is too narrow for it.
pub fn draw_password(buf: &mut [u32], ww: usize, wh: usize, u: &Unlock) {
    let (line, problem) = u.line();
    let text = unlock_text(line);
    let full_w = text.map_or(0, |(w, _, _)| w);
    let k = if full_w + 64 > ww { 2 } else { 1 };
    let (tw, th) = text.map_or((0, 0), |(w, h, _)| ((w / k) as i32, (h / k) as i32));
    let unit = 2 / k as i32; // 1 on normal screens, 2 on Retina-like ones
    let dots = if u.busy {
        3
    } else {
        u.typed.chars().count().min(24)
    };
    let (r, gap, pad) = (6 * unit, 22 * unit, 16 * unit);
    let dots_w = dots as i32 * gap;
    let bw = (tw.max(dots_w) + 2 * pad).min(ww as i32);
    let dots_h = if dots > 0 { 2 * r + pad / 2 } else { 0 };
    let bh = pad + th + dots_h + pad;
    // Low down, clear of the lock screen's own password field.
    let (bx, by) = ((ww as i32 - bw) / 2, wh as i32 - bh - 8 * unit);
    if bx < 0 || by < 0 {
        return;
    }
    let blend = |p: &mut u32, c: u32, a: u32| {
        let mix = |s: u32, d: u32| (s * a + d * (255 - a)) / 255;
        let (sr, sg, sb) = ((c >> 16) & 255, (c >> 8) & 255, c & 255);
        *p =
            (mix(sr, (*p >> 16) & 255) << 16) | (mix(sg, (*p >> 8) & 255) << 8) | mix(sb, *p & 255);
    };
    let panel = if problem { 0x4a1418 } else { 0x101820 };
    for y in by..by + bh {
        for x in bx..bx + bw {
            blend(&mut buf[y as usize * ww + x as usize], panel, 215);
        }
    }
    if let Some((w, _, alpha)) = text {
        let colour = if problem { 0xffb4b4 } else { 0xffffff };
        let (x0, y0) = (bx + (bw - tw) / 2, by + pad);
        for ty in 0..th {
            for tx in 0..tw.min(bw - 2) {
                // Average a k×k block of the 2x rendering.
                let mut a = 0u32;
                for dy in 0..k {
                    for dx in 0..k {
                        let (sx, sy) = (tx as usize * k + dx, ty as usize * k + dy);
                        a += alpha[sy * w + sx] as u32;
                    }
                }
                let a = a / (k * k) as u32;
                if a > 0 {
                    let (x, y) = (x0 + tx, y0 + ty);
                    if x >= 0 && (x as usize) < ww {
                        blend(&mut buf[y as usize * ww + x as usize], colour, a);
                    }
                }
            }
        }
    }
    let first = bx + (bw - (dots as i32 - 1) * gap) / 2;
    let cy = by + pad + th + pad / 2 + r;
    for i in 0..dots as i32 {
        let cx = first + i * gap;
        let colour = if u.busy { 0x7fb0ff } else { 0xffffff };
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                let inside = x >= 0 && (x as usize) < ww && y >= 0 && (y as usize) < wh;
                if inside && (x - cx).pow(2) + (y - cy).pow(2) <= r * r {
                    blend(&mut buf[y as usize * ww + x as usize], colour, 255);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unlock(typed: &str, busy: bool, result: Option<UnlockOutcome>) -> Unlock {
        Unlock {
            can: true,
            typed: typed.into(),
            busy,
            result,
        }
    }

    #[test]
    fn password_panel_fits_any_window() {
        let cases = [
            unlock("", false, None),
            unlock("secret", false, None),
            unlock("", true, None),
            unlock("", false, Some(UnlockOutcome::WrongPassword)),
            unlock(&"x".repeat(40), false, Some(UnlockOutcome::NoScreenSharing)),
            unlock("", false, Some(UnlockOutcome::Failed)),
        ];
        for (ww, wh) in [(1, 1), (120, 90), (400, 300), (800, 600), (2560, 1600)] {
            for u in &cases {
                let mut buf = vec![0u32; ww * wh];
                draw_password(&mut buf, ww, wh, u);
            }
        }
    }

    #[test]
    fn wrong_password_is_drawn_in_red() {
        let (ww, wh) = (1280, 800);
        let mut buf = vec![0u32; ww * wh];
        draw_password(
            &mut buf,
            ww,
            wh,
            &unlock("", false, Some(UnlockOutcome::WrongPassword)),
        );
        let reddish = buf
            .iter()
            .filter(|&&p| (p >> 16) & 255 > 2 * (p & 255) + 20)
            .count();
        assert!(reddish > 1000, "{reddish}");
    }

    #[test]
    fn every_line_exists() {
        for n in 0..5 {
            let (w, h, a) = unlock_text(n).expect("line");
            assert_eq!(a.len(), w * h);
        }
    }
}
