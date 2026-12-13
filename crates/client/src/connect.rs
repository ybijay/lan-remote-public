//! The app's start window, shown when it is started without an address or
//! PIN (e.g. double-clicked): Connect to another computer, or Share this
//! computer. Plus error pop-ups for that mode. Native controls only: a
//! Win32 window on Windows, an `NSAlert` on macOS, zenity on Linux.

use crate::recent::{
    address_of, clean_name, find, format_recent, parse_recent, with_recent, Entry,
};
use std::path::PathBuf;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as imp;
#[cfg(target_os = "macos")]
use macos as imp;
#[cfg(windows)]
use windows as imp;

/// Whether this computer can show the start window (zenity is there).
#[cfg(target_os = "linux")]
pub fn available() -> bool {
    imp::available()
}

/// What the person picked in the start window.
pub enum Choice<T> {
    /// Connect (or Start sharing) with what was typed.
    Go(T),
    /// The other mode's button: "Share this computer" / "Connect to another".
    Switch,
    /// Cancel, or the window was closed.
    Quit,
}

/// One text box in a form.
pub struct Field<'a> {
    pub label: &'a str,
    pub value: &'a str,
    pub secret: bool,
}

/// A small window with text boxes, an error line and three buttons.
pub struct Form<'a> {
    /// Computers connected to before. When there are any, the form is the
    /// Connect form (address, name, PIN): the address box becomes a
    /// dropdown, and picking or typing one fills in its name and PIN.
    pub recent: &'a [Entry],
    pub window_title: &'a str,
    pub heading: &'a str,
    pub intro: &'a str,
    pub error: Option<&'a str>,
    pub fields: &'a [Field<'a>],
    /// Which box has the cursor at the start.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub focus: usize,
    pub ok: &'a str,
    pub switch: &'a str,
}

/// The Connect form. Returns (address, name, PIN). The address box is a
/// dropdown of the computers connected to before, shown by the name given
/// to them (optional); each one's PIN is remembered (encrypted) and filled
/// in with its name when it is picked.
pub fn ask(
    address: &str,
    name: &str,
    pin: &str,
    error: Option<&str>,
) -> Choice<(String, String, String)> {
    let recent: Vec<Entry> = recent_servers()
        .into_iter()
        .map(|mut e| {
            e.pin = saved_pin(&e.address).unwrap_or_default();
            e
        })
        .collect();
    let known = find(&recent, address);
    let shown = known.map_or_else(|| address.to_string(), Entry::label);
    let name = match (name, known) {
        ("", Some(e)) => e.name.clone(),
        _ => name.to_string(),
    };
    let pin = match (pin, known) {
        ("", Some(e)) => e.pin.clone(),
        _ => pin.to_string(),
    };
    let fields = [
        Field {
            label: "Computer to connect to (IP address):",
            value: &shown,
            secret: false,
        },
        Field {
            label: "Name for it (optional, e.g. \"office Mac\"):",
            value: &name,
            secret: false,
        },
        Field {
            label: "Password (PIN):",
            value: &pin,
            secret: true,
        },
    ];
    let form = Form {
        recent: &recent,
        window_title: &format!("lan-remote {}: connect", lanr_proto::app_version()),
        heading: "Connect to another computer",
        intro: "Enter the address lan-remote shows on the other computer, and its PIN. \
                Computers you connected to before are in the list.",
        error,
        fields: &fields,
        focus: if address.is_empty() { 0 } else { 2 },
        ok: "Connect",
        switch: if cfg!(target_os = "macos") {
            "Share this Mac\u{2026}"
        } else {
            "Share this computer\u{2026}"
        },
    };
    match imp::form(&form) {
        Choice::Go(v) if v.len() == 3 => {
            let addr = address_of(&recent, &v[0]);
            let name = clean_name(&v[1]);
            let mut pin = v[2].clone();
            if pin.is_empty() {
                pin = saved_pin(&addr).unwrap_or_default();
            }
            Choice::Go((addr, name, pin))
        }
        Choice::Go(_) | Choice::Quit => Choice::Quit,
        Choice::Switch => Choice::Switch,
    }
}

/// The "Share this computer" form. Returns the PIN chosen for the session.
/// The PIN is remembered (encrypted) for next time, when it is shown
/// masked: an empty box keeps it, anything typed replaces it.
/// (On a Mac, sharing asks for its PIN itself: see `mac_banner::ask_pin`.)
#[cfg(any(windows, target_os = "linux"))]
pub fn ask_share_pin(error: Option<&str>) -> Choice<String> {
    let saved = secret_load(SHARE_KEY);
    let fields = [Field {
        label: if saved.is_some() {
            "New PIN (leave empty to keep the one above):"
        } else {
            "Choose a password (PIN) for sharing:"
        },
        value: "",
        secret: true,
    }];
    let intro = match &saved {
        Some(p) => format!(
            "PIN: {}  (the one you chose before). The person connecting types it; \
             you'll be asked before anyone connects.",
            lanr_server::secrets::masked(p)
        ),
        None => "The person connecting types this PIN; 6 or more characters is safer. \
                 lan-remote remembers it for next time."
            .to_string(),
    };
    let form = Form {
        recent: &[],
        window_title: &format!(
            "lan-remote {}: share this computer",
            lanr_proto::app_version()
        ),
        heading: "Share this computer",
        intro: &intro,
        error,
        fields: &fields,
        focus: 0,
        ok: "Start sharing",
        switch: "Connect to another computer\u{2026}",
    };
    match imp::form(&form) {
        Choice::Go(mut v) => {
            let pin = v.pop().unwrap_or_default();
            if pin.is_empty() {
                return Choice::Go(saved.unwrap_or_default());
            }
            secret_save(SHARE_KEY, &pin);
            Choice::Go(pin)
        }
        Choice::Switch => Choice::Switch,
        Choice::Quit => Choice::Quit,
    }
}

/// Shows an error message and waits for OK.
pub fn show_error(msg: &str) {
    imp::show_error(msg)
}

/// A note (not an error) with an OK button.
#[cfg(any(windows, target_os = "linux"))]
pub fn show_info(msg: &str) {
    imp::show_info(msg)
}

/// Hides the console window when it was opened just for us (double-click).
pub fn hide_own_console() {
    #[cfg(windows)]
    imp::hide_own_console();
}

fn data_file(name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let base = PathBuf::from(std::env::var_os("APPDATA")?);
    #[cfg(target_os = "macos")]
    let base = PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support");
    #[cfg(target_os = "linux")]
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?).join(".config"),
    };
    Some(base.join("lan-remote").join(name))
}

fn save(name: &str, text: &str) {
    if let Some(f) = data_file(name) {
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(f, text);
    }
}

const RECENT_FILE: &str = "recent-servers.txt";

/// The computers connected to before, most recent first, with their
/// names (their PINs are kept apart, encrypted).
pub fn recent_servers() -> Vec<Entry> {
    let read = |name| {
        data_file(name)
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default()
    };
    let mut text = read(RECENT_FILE);
    if text.trim().is_empty() {
        text = read("last-server.txt"); // from before the list
    }
    parse_recent(&text)
}

/// The address used last time (never the PIN).
pub fn last_server() -> Option<String> {
    recent_servers().into_iter().next().map(|e| e.address)
}

/// Remembers a computer that was connected to, the name given to it (empty
/// keeps the one it had), and its PIN (encrypted).
pub fn remember_server(address: &str, name: &str, pin: &str) {
    let address = address.trim();
    if address.is_empty() || address.contains(['\n', '\r', '\t']) {
        return;
    }
    let entry = Entry {
        address: address.to_string(),
        name: clean_name(name),
        pin: String::new(),
    };
    let (list, dropped) = with_recent(recent_servers(), entry);
    save(RECENT_FILE, &format_recent(&list));
    for e in dropped {
        forget_pin(&e.address);
    }
    if !pin.is_empty() && saved_pin(address).as_deref() != Some(pin) {
        secret_save(&pin_key(address), pin);
    }
}

/// The remembered PIN of a computer, if any.
pub fn saved_pin(address: &str) -> Option<String> {
    secret_load(&pin_key(address.trim()))
}

/// Forgets a computer's PIN (it was wrong).
pub fn forget_pin(address: &str) {
    secret_forget(&pin_key(address.trim()));
}

fn pin_key(address: &str) -> String {
    address.to_ascii_lowercase()
}

// Secrets: the Mac keeps them in the login Keychain, Windows encrypts them
// for this Windows user (DPAPI) in a file next to the other settings, and
// Linux keeps them in the desktop's keyring (Secret Service). If there is no
// keyring, nothing is remembered: never plain text.

#[cfg(target_os = "linux")]
fn keyring_entry(key: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(lanr_server::secrets::VIEWER_SERVICE, key).ok()
}

#[cfg(target_os = "linux")]
fn secret_load(key: &str) -> Option<String> {
    keyring_entry(key)?
        .get_password()
        .ok()
        .filter(|s| !s.is_empty())
}

#[cfg(target_os = "linux")]
fn secret_save(key: &str, secret: &str) {
    let saved = keyring_entry(key).map(|e| e.set_password(secret));
    if !matches!(saved, Some(Ok(()))) {
        eprintln!("Note: no keyring available, so this PIN isn't remembered.");
    }
}

#[cfg(target_os = "linux")]
fn secret_forget(key: &str) {
    if let Some(e) = keyring_entry(key) {
        let _ = e.delete_credential();
    }
}

#[cfg(any(windows, target_os = "linux"))]
const SHARE_KEY: &str = "share this computer";

#[cfg(target_os = "macos")]
fn secret_load(key: &str) -> Option<String> {
    use lanr_server::secrets::{keychain_load, VIEWER_SERVICE};
    keychain_load(VIEWER_SERVICE, Some(key))
}

#[cfg(target_os = "macos")]
fn secret_save(key: &str, secret: &str) {
    use lanr_server::secrets::{keychain_save, VIEWER_SERVICE};
    keychain_save(VIEWER_SERVICE, key, secret);
}

#[cfg(target_os = "macos")]
fn secret_forget(key: &str) {
    use lanr_server::secrets::{keychain_forget, VIEWER_SERVICE};
    keychain_forget(VIEWER_SERVICE, key);
}

#[cfg(windows)]
const SECRETS_FILE: &str = "saved-pins.txt";

/// Lines of `key<TAB>hex of the DPAPI-encrypted secret`.
#[cfg(windows)]
fn secret_lines() -> Vec<(String, String)> {
    data_file(SECRETS_FILE)
        .and_then(|f| std::fs::read_to_string(f).ok())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[cfg(windows)]
fn write_secret_lines(lines: &[(String, String)]) {
    let text: String = lines.iter().map(|(k, v)| format!("{k}\t{v}\n")).collect();
    save(SECRETS_FILE, &text);
}

#[cfg(windows)]
fn secret_load(key: &str) -> Option<String> {
    let (_, hex) = secret_lines().into_iter().find(|(k, _)| k == key)?;
    imp::unprotect(&hex).filter(|s| !s.is_empty())
}

#[cfg(windows)]
fn secret_save(key: &str, secret: &str) {
    if key.contains(['\t', '\n', '\r']) {
        return;
    }
    let Some(hex) = imp::protect(secret) else {
        return;
    };
    let mut lines = secret_lines();
    lines.retain(|(k, _)| k != key);
    lines.push((key.to_string(), hex));
    write_secret_lines(&lines);
}

#[cfg(windows)]
fn secret_forget(key: &str) {
    let mut lines = secret_lines();
    let n = lines.len();
    lines.retain(|(k, _)| k != key);
    if lines.len() != n {
        write_secret_lines(&lines);
    }
}

/// Whether the app was last used to share this computer (else to connect).
pub fn last_mode_was_share() -> bool {
    data_file("start-mode.txt")
        .and_then(|f| std::fs::read_to_string(f).ok())
        .is_some_and(|s| s.trim() == "share")
}

pub fn remember_mode(share: bool) {
    save("start-mode.txt", if share { "share" } else { "connect" });
}
