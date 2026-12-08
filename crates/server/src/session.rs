//! The session currently connected, so the on-screen indicator can show it
//! and the person at this machine can end it.

use std::net::{Shutdown, TcpStream};
use std::sync::Mutex;

struct Active {
    peer: String,
    stream: TcpStream,
    /// False while the "Allow this connection?" question is open.
    approved: bool,
}

static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

/// Marks a session as live until the returned guard is dropped.
/// Returns None if another client already has the session.
pub fn begin(stream: &TcpStream) -> Option<Guard> {
    let peer = stream
        .peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "another computer".into());
    let s = stream.try_clone().ok()?;
    let mut active = ACTIVE.lock().unwrap();
    if active.is_some() {
        return None;
    }
    *active = Some(Active {
        peer,
        stream: s,
        approved: false,
    });
    Some(Guard)
}

/// Marks the current session as allowed, which shows the indicator.
pub fn approve() {
    if let Some(a) = ACTIVE.lock().unwrap().as_mut() {
        a.approved = true;
    }
}

/// Asks the person at this machine whether `peer` may connect. Set once
/// at start-up by the app that shows the question (Windows message box,
/// Mac alert). Returns true (no question) when none is set.
pub fn set_ask(f: fn(&str) -> bool) {
    let _ = ASK.set(f);
}

static ASK: std::sync::OnceLock<fn(&str) -> bool> = std::sync::OnceLock::new();

/// Waits for the answer: true to allow. Unanswered questions time out as "no".
pub fn ask_allow(peer: &str) -> bool {
    ASK.get().is_none_or(|f| f(peer))
}

/// How long the question waits for an answer.
pub const ASK_TIMEOUT_SECS: u32 = 30;

/// The question's text.
pub fn ask_text(peer: &str) -> String {
    format!(
        "{peer} wants to view and control this computer.\n\n\
         Allow it? If nobody answers within {ASK_TIMEOUT_SECS} seconds, it is declined."
    )
}

pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap() = None;
    }
}

/// The address of the computer viewing this screen, if any.
pub fn active_peer() -> Option<String> {
    ACTIVE
        .lock()
        .unwrap()
        .as_ref()
        .filter(|a| a.approved)
        .map(|a| a.peer.clone())
}

/// Ends the current session (the "Disconnect" button).
pub fn disconnect() {
    if let Some(a) = ACTIVE.lock().unwrap().as_ref() {
        let _ = a.stream.shutdown(Shutdown::Both);
    }
}

/// The indicator's text.
pub fn banner_text(peer: &str) -> String {
    format!("Remote session in progress, from {peer}")
}
