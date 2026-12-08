//! Two-way text clipboard sync shared by client and server.

use std::time::{Duration, Instant};

const POLL_EVERY: Duration = Duration::from_millis(250);
/// Clipboard text larger than this is not sent.
pub const MAX_TEXT: usize = 8 * 1024 * 1024;

pub struct ClipSync {
    cb: Option<arboard::Clipboard>,
    last: Option<String>,
    next_poll: Instant,
}

impl ClipSync {
    pub fn new() -> Self {
        let mut cb = arboard::Clipboard::new()
            .map_err(|e| eprintln!("clipboard unavailable: {e}"))
            .ok();
        // Whatever is on the clipboard at start is not "new"; don't push it.
        let last = cb.as_mut().and_then(|c| c.get_text().ok());
        ClipSync {
            cb,
            last,
            next_poll: Instant::now() + POLL_EVERY,
        }
    }

    /// Returns local clipboard text if it changed since the last poll or `set`.
    /// Cheap to call often; it only touches the OS clipboard every 250 ms.
    pub fn poll(&mut self) -> Option<String> {
        let now = Instant::now();
        if now < self.next_poll {
            return None;
        }
        self.next_poll = now + POLL_EVERY;
        let text = self.cb.as_mut()?.get_text().ok()?;
        if text.len() > MAX_TEXT || self.last.as_deref() == Some(text.as_str()) {
            return None;
        }
        self.last = Some(text.clone());
        Some(text)
    }

    /// Puts text from the peer on the local clipboard without echoing it back.
    pub fn set(&mut self, text: &str) {
        if self.last.as_deref() == Some(text) {
            return;
        }
        self.last = Some(text.to_string());
        if let Some(cb) = self.cb.as_mut() {
            if let Err(e) = cb.set_text(text) {
                eprintln!("clipboard write failed: {e}");
            }
        }
    }
}

impl Default for ClipSync {
    fn default() -> Self {
        Self::new()
    }
}
