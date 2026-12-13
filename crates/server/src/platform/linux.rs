//! Ubuntu (GNOME on Wayland): sharing through the desktop's remote desktop
//! portal. The screen comes over PipeWire (`linux_pw`), input goes back
//! through the portal (`linux_portal`). Each viewer's session starts its
//! own portal session, which the desktop shows in its top bar while it
//! lasts.

use super::linux_portal::{self, Input, Monitor, Session};
use super::linux_pw::Stream;
use crate::{Capturer, Injector, Platform, Screen};
use lanr_proto::{Button, DisplayInfo};
use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The picture size of each monitor's stream (by PipeWire node), which
/// can differ from its desktop size when the display is scaled.
type Sizes = Arc<Mutex<HashMap<u32, (u32, u32)>>>;

#[derive(Default)]
pub struct LinuxPlatform {
    session: Arc<Mutex<Option<Arc<Session>>>>,
    sizes: Sizes,
}

impl LinuxPlatform {
    fn current(&self) -> Option<Arc<Session>> {
        self.session.lock().unwrap().clone()
    }
}

/// Ends the portal session when the viewer's session ends.
struct SessionGuard(Arc<Mutex<Option<Arc<Session>>>>);

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

fn find(session: &Session, d: &DisplayInfo) -> Option<Monitor> {
    session
        .monitors
        .iter()
        .find(|m| m.x == d.x && m.y == d.y)
        .copied()
}

impl Platform for LinuxPlatform {
    fn begin_session(&self) -> io::Result<Option<Box<dyn std::any::Any>>> {
        let session = Session::start()?;
        *self.session.lock().unwrap() = Some(Arc::new(session));
        Ok(Some(Box::new(SessionGuard(self.session.clone()))))
    }

    fn displays(&self) -> Vec<DisplayInfo> {
        let Some(s) = self.current() else {
            return Vec::new();
        };
        s.monitors
            .iter()
            .enumerate()
            .map(|(i, m)| DisplayInfo {
                x: m.x,
                y: m.y,
                width: m.width.clamp(0, u16::MAX as i32) as u16,
                height: m.height.clamp(0, u16::MAX as i32) as u16,
                primary: i == 0,
            })
            .collect()
    }

    fn capturer(&self, d: &DisplayInfo) -> io::Result<Box<dyn Capturer>> {
        let s = self
            .current()
            .ok_or_else(|| io::Error::other("no remote desktop session"))?;
        let m = find(&s, d).ok_or_else(|| io::Error::other("that monitor isn't shared"))?;
        let stream = Stream::start(s.pipewire_fd()?, m.node)?;
        Ok(Box::new(PwCapturer {
            stream,
            node: m.node,
            sizes: self.sizes.clone(),
            seq: 0,
            width: 0,
            height: 0,
            buf: Vec::new(),
            _session: s,
        }))
    }

    fn injector(&self) -> Box<dyn Injector> {
        let s = self.current();
        let input = s.as_ref().and_then(|s| s.input().ok());
        let monitor = s.as_ref().and_then(|s| s.monitors.first().copied());
        Box::new(PortalInjector {
            input,
            monitor,
            sizes: self.sizes.clone(),
            wheel: (0, 0),
            _session: s,
        })
    }

    fn screen_locked(&self) -> bool {
        linux_portal::screen_locked()
    }

    fn can_share_locked(&self) -> bool {
        false
    }

    fn keep_display_on(&self) -> Option<Box<dyn std::any::Any>> {
        let i = linux_portal::IdleInhibit::new("Someone is using this computer remotely")?;
        Some(Box::new(i))
    }
}

struct PwCapturer {
    stream: Stream,
    node: u32,
    sizes: Sizes,
    seq: u64,
    width: u32,
    height: u32,
    buf: Vec<u8>,
    /// Keeps the portal session open while the picture is used.
    _session: Arc<Session>,
}

impl Capturer for PwCapturer {
    fn capture(&mut self) -> io::Result<Screen<'_>> {
        // The first picture can take a moment; later ones only come when
        // something changed.
        let wait = if self.seq == 0 {
            Duration::from_secs(5)
        } else {
            Duration::ZERO
        };
        let newer = self.stream.wait_newer(self.seq, wait)?;
        if self.seq == 0 && !newer {
            return Err(io::Error::other("the screen stream sent no picture"));
        }
        if newer {
            let (m, _) = &*self.stream.frame;
            let mut f = m.lock().unwrap();
            // Swap buffers: each new picture is written whole, so the old
            // one can be reused for it.
            std::mem::swap(&mut self.buf, &mut f.bgra);
            self.seq = f.seq;
            self.width = f.width;
            self.height = f.height;
            self.sizes
                .lock()
                .unwrap()
                .insert(self.node, (f.width, f.height));
        }
        Ok(Screen {
            width: self.width.min(u16::MAX as u32) as u16,
            height: self.height.min(u16::MAX as u32) as u16,
            stride: self.width as usize * 4,
            bgra: &self.buf,
            changed: newer,
        })
    }
}

struct PortalInjector {
    input: Option<Input>,
    monitor: Option<Monitor>,
    sizes: Sizes,
    /// Wheel movement not yet sent (120 = one click).
    wheel: (i32, i32),
    _session: Option<Arc<Session>>,
}

/// Evdev button codes (BTN_LEFT...).
fn evdev_button(b: Button) -> i32 {
    match b {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

impl Injector for PortalInjector {
    fn pointer_move(&mut self, x: u16, y: u16) {
        let (Some(input), Some(m)) = (&self.input, self.monitor) else {
            return;
        };
        // Viewer coordinates are picture pixels; the portal wants the
        // desktop's (logical) pixels.
        let (pw, ph) = self
            .sizes
            .lock()
            .unwrap()
            .get(&m.node)
            .copied()
            .unwrap_or((m.width as u32, m.height as u32));
        let sx = m.width as f64 / pw.max(1) as f64;
        let sy = m.height as f64 / ph.max(1) as f64;
        input.motion(m.node, x as f64 * sx, y as f64 * sy);
    }

    fn pointer_button(&mut self, button: Button, down: bool) {
        if let Some(i) = &self.input {
            i.button(evdev_button(button), down);
        }
    }

    fn wheel(&mut self, dx: i16, dy: i16) {
        let Some(i) = &self.input else { return };
        self.wheel.0 += dx as i32;
        self.wheel.1 += dy as i32;
        let (h, v) = (self.wheel.0 / 120, self.wheel.1 / 120);
        self.wheel.0 -= h * 120;
        self.wheel.1 -= v * 120;
        // The wire's up is positive; the desktop's is negative.
        if v != 0 {
            i.wheel(0, -v);
        }
        if h != 0 {
            i.wheel(1, h);
        }
    }

    fn key(&mut self, hid_usage: u16, down: bool) {
        if let (Some(i), Some(code)) = (&self.input, lanr_proto::keymap::hid_to_evdev(hid_usage)) {
            i.key(code as i32, down);
        }
    }

    // Clipboard sharing on Ubuntu comes later (Wayland keeps it per app).
    fn set_clipboard_text(&mut self, _text: &str) {}

    fn poll_clipboard_text(&mut self) -> Option<String> {
        None
    }

    fn set_display(&mut self, d: DisplayInfo) {
        if let Some(s) = &self._session {
            if let Some(m) = find(s, &d) {
                self.monitor = Some(m);
            }
        }
    }
}
