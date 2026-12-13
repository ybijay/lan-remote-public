//! Full keyboard capture: while the client window is focused, every key,
//! including system shortcuts (Alt+Tab, the Windows key, Cmd+Tab, Cmd+Space),
//! goes to the remote machine instead of the local one.
//!
//! Windows uses a low-level keyboard hook and macOS a session event tap.
//! Neither needs admin rights; on macOS the app running the client needs the
//! Accessibility permission. If the hook can't be installed, the client falls
//! back to ordinary window key events (system shortcuts then stay local).

use lanr_client::Sender;
use lanr_proto::keymap::hid;
use lanr_proto::Msg;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

/// Local shortcuts the hook keeps for the client instead of sending them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    /// Ctrl+Alt+Enter.
    Fullscreen,
    /// Ctrl+Alt+Right / Ctrl+Alt+Left: next or previous remote monitor.
    /// Only taken when the remote has more than one monitor.
    NextDisplay,
    PrevDisplay,
}

/// Set by the UI when the remote has several monitors.
pub static MULTI_DISPLAY: AtomicBool = AtomicBool::new(false);

/// Which local shortcut, if any, `hid_usage` makes with Ctrl+Alt held.
pub fn shortcut(hid_usage: u16, ctrl: bool, alt: bool) -> Option<Shortcut> {
    if !(ctrl && alt) {
        return None;
    }
    let multi = MULTI_DISPLAY.load(Ordering::Relaxed);
    match hid_usage {
        hid::ENTER => Some(Shortcut::Fullscreen),
        hid::RIGHT_ARROW if multi => Some(Shortcut::NextDisplay),
        hid::LEFT_ARROW if multi => Some(Shortcut::PrevDisplay),
        _ => None,
    }
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
struct State {
    sender: Sender,
    on_shortcut: Box<dyn Fn(Shortcut) + Send>,
    pressed: Vec<u16>,
    /// Keys whose press we kept local (a client shortcut); their
    /// release is swallowed too.
    swallowed: Vec<u16>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static FOCUSED: AtomicBool = AtomicBool::new(false);

/// macOS: ask for Accessibility up front (see `macos::request_permission`).
#[cfg(target_os = "macos")]
pub fn request_permission() {
    macos::request_permission();
}

/// Installs the hook for `window`. Returns false if this OS or the current
/// permissions don't allow it.
pub fn install(
    window: &winit::window::Window,
    sender: Sender,
    on_shortcut: Box<dyn Fn(Shortcut) + Send>,
) -> bool {
    *STATE.lock().unwrap() = Some(State {
        sender,
        on_shortcut,
        pressed: Vec::new(),
        swallowed: Vec::new(),
    });
    #[cfg(windows)]
    let ok = windows::install(window);
    #[cfg(target_os = "macos")]
    let ok = macos::install(window);
    // Linux: Wayland doesn't let apps take system shortcuts this way, so
    // they stay on this computer (ordinary keys still go through).
    #[cfg(target_os = "linux")]
    let ok = {
        let _ = window;
        false
    };
    if !ok {
        *STATE.lock().unwrap() = None;
    }
    ok
}

pub fn set_focused(focused: bool) {
    FOCUSED.store(focused, Ordering::SeqCst);
    if !focused {
        release_all();
    }
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
fn focused() -> bool {
    FOCUSED.load(Ordering::SeqCst)
}

/// Sends key-ups for everything still held, so nothing sticks remotely.
pub fn release_all() {
    if let Some(st) = STATE.lock().unwrap().as_mut() {
        for k in std::mem::take(&mut st.pressed) {
            let _ = st.sender.send(&Msg::Key {
                hid_usage: k,
                down: false,
            });
        }
        st.swallowed.clear();
    }
}

/// Called by the platform hook for each key while focused. Returns true if
/// the key was consumed (sent to the remote or used locally) and must not
/// reach the local system.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn on_key(hid_usage: u16, down: bool) -> bool {
    let mut guard = STATE.lock().unwrap();
    let Some(st) = guard.as_mut() else {
        return false;
    };
    if down {
        let ctrl = st
            .pressed
            .iter()
            .any(|&k| k == hid::LEFT_CTRL || k == hid::RIGHT_CTRL);
        let alt = st
            .pressed
            .iter()
            .any(|&k| k == hid::LEFT_ALT || k == hid::RIGHT_ALT);
        if let Some(sc) = shortcut(hid_usage, ctrl, alt) {
            if !st.swallowed.contains(&hid_usage) {
                st.swallowed.push(hid_usage);
                (st.on_shortcut)(sc);
            }
            return true;
        }
        if !st.pressed.contains(&hid_usage) {
            st.pressed.push(hid_usage);
        }
    } else if let Some(i) = st.swallowed.iter().position(|&k| k == hid_usage) {
        st.swallowed.remove(i);
        return true;
    } else if !st.pressed.contains(&hid_usage) {
        // Pressed before we had focus: let the local system see the release.
        return false;
    } else {
        st.pressed.retain(|&k| k != hid_usage);
    }
    let _ = st.sender.send(&Msg::Key { hid_usage, down });
    true
}

/// True if `hid_usage` is currently held according to the hook.
#[cfg(target_os = "macos")]
fn is_pressed(hid_usage: u16) -> bool {
    STATE
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|st| st.pressed.contains(&hid_usage))
}
