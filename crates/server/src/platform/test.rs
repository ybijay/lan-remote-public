//! A synthetic screen and a logging injector, for tests and demos.

use crate::{Capturer, Injector, Screen};
use lanr_proto::Button;
use std::io;
use std::sync::{Arc, Mutex};

/// Gradient background with a box that moves one step per capture.
pub struct TestPattern {
    width: u16,
    height: u16,
    tick: usize,
    buf: Vec<u8>,
}

impl TestPattern {
    pub fn new(width: u16, height: u16) -> Self {
        let mut buf = vec![0u8; width as usize * height as usize * 4];
        for y in 0..height as usize {
            for x in 0..width as usize {
                let i = (y * width as usize + x) * 4;
                buf[i] = (x * 255 / width as usize) as u8;
                buf[i + 1] = (y * 255 / height as usize) as u8;
                buf[i + 2] = 96;
                buf[i + 3] = 255;
            }
        }
        TestPattern {
            width,
            height,
            tick: 0,
            buf,
        }
    }
}

impl Capturer for TestPattern {
    fn capture(&mut self) -> io::Result<Screen<'_>> {
        let (w, h) = (self.width as usize, self.height as usize);
        let size = 48.min(w).min(h);
        let span_x = (w - size).max(1);
        let span_y = (h - size).max(1);
        let bx = (self.tick * 8) % span_x;
        let by = (self.tick * 3) % span_y;
        for y in by..by + size {
            for x in bx..bx + size {
                let i = (y * w + x) * 4;
                self.buf[i..i + 4].copy_from_slice(&[255, 255, (self.tick * 7) as u8, 255]);
            }
        }
        self.tick += 1;
        Ok(Screen {
            width: self.width,
            height: self.height,
            stride: w * 4,
            bgra: &self.buf,
            changed: true,
        })
    }
}

/// Records every event so tests can inspect them.
#[derive(Default, Clone)]
pub struct Recorder {
    pub events: Arc<Mutex<Vec<String>>>,
    pub clipboard: Arc<Mutex<(String, bool)>>, // (text, changed locally since last poll)
}

impl Recorder {
    fn log(&self, s: String) {
        self.events.lock().unwrap().push(s);
    }
    /// Simulates a local copy on the server.
    pub fn local_copy(&self, text: &str) {
        *self.clipboard.lock().unwrap() = (text.to_string(), true);
    }
}

impl Injector for Recorder {
    fn pointer_move(&mut self, x: u16, y: u16) {
        self.log(format!("move {x},{y}"));
    }
    fn pointer_button(&mut self, b: Button, down: bool) {
        self.log(format!("button {b:?} {}", if down { "down" } else { "up" }));
    }
    fn wheel(&mut self, dx: i16, dy: i16) {
        self.log(format!("wheel {dx},{dy}"));
    }
    fn key(&mut self, hid: u16, down: bool) {
        self.log(format!(
            "key 0x{hid:02x} {}",
            if down { "down" } else { "up" }
        ));
    }
    fn set_clipboard_text(&mut self, text: &str) {
        *self.clipboard.lock().unwrap() = (text.to_string(), false);
        self.log(format!("clipboard {text}"));
    }
    fn set_display(&mut self, d: lanr_proto::DisplayInfo) {
        self.log(format!("display {},{} {}x{}", d.x, d.y, d.width, d.height));
    }
    fn poll_clipboard_text(&mut self) -> Option<String> {
        let mut c = self.clipboard.lock().unwrap();
        if c.1 {
            c.1 = false;
            Some(c.0.clone())
        } else {
            None
        }
    }
}

/// Two fake monitors side by side, for tests and `--test-pattern`.
pub struct TestPlatform {
    pub recorder: Recorder,
    /// Simulated lock state, for tests.
    pub locked: Arc<std::sync::atomic::AtomicBool>,
    pub displays: Vec<lanr_proto::DisplayInfo>,
}

impl TestPlatform {
    pub fn new(recorder: Recorder) -> Self {
        use lanr_proto::DisplayInfo;
        TestPlatform {
            recorder,
            locked: Default::default(),
            displays: vec![
                DisplayInfo {
                    x: 0,
                    y: 0,
                    width: 1280,
                    height: 720,
                    primary: true,
                },
                DisplayInfo {
                    x: 1280,
                    y: 0,
                    width: 640,
                    height: 480,
                    primary: false,
                },
            ],
        }
    }
}

impl crate::Platform for TestPlatform {
    fn displays(&self) -> Vec<lanr_proto::DisplayInfo> {
        self.displays.clone()
    }
    fn capturer(&self, d: &lanr_proto::DisplayInfo) -> io::Result<Box<dyn Capturer>> {
        Ok(Box::new(TestPattern::new(d.width, d.height)))
    }
    fn injector(&self) -> Box<dyn Injector> {
        Box::new(self.recorder.clone())
    }
    fn screen_locked(&self) -> bool {
        self.locked.load(std::sync::atomic::Ordering::SeqCst)
    }
}
