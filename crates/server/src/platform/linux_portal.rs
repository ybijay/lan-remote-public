//! Ubuntu (GNOME on Wayland): the desktop's own remote desktop permission,
//! through xdg-desktop-portal on the session D-Bus.
//!
//! Wayland lets no program read the screen or type into other windows on
//! its own. The RemoteDesktop portal asks the person at the computer once
//! ("Allow remote interaction?"), then hands over the screen as PipeWire
//! streams and takes pointer and key events. With "remember" (a restore
//! token, kept in lan-remote's config folder, readable only by this user)
//! later sessions start without asking again.

use std::collections::HashMap;
use std::io;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const DEST: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";
const CAST: &str = "org.freedesktop.portal.ScreenCast";

/// How long the person at the computer has to answer the portal's dialog.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);

/// One monitor the portal shares: its PipeWire node and where it sits on
/// the desktop, in the desktop's (logical) pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Monitor {
    pub node: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// A started remote desktop session. Closed when dropped.
pub struct Session {
    conn: Connection,
    handle: OwnedObjectPath,
    pub monitors: Vec<Monitor>,
}

fn err(what: &str, e: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{what}: {e}"))
}

fn portal(conn: &Connection, iface: &'static str) -> io::Result<Proxy<'static>> {
    Proxy::new(conn, DEST, PATH, iface).map_err(|e| err("screen-sharing portal", e))
}

/// Runs one portal request: `call` starts it with the given handle token,
/// then this waits for its Response. Ok(results) if it was granted.
fn request(
    conn: &Connection,
    what: &str,
    call: impl FnOnce(&str) -> zbus::Result<()>,
) -> io::Result<HashMap<String, OwnedValue>> {
    static N: AtomicU32 = AtomicU32::new(0);
    let token = format!(
        "lanr{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    );
    let sender = conn
        .unique_name()
        .map(|n| n.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let path = format!("{PATH}/request/{sender}/{token}");
    let req = Proxy::new(conn, DEST, path.clone(), "org.freedesktop.portal.Request")
        .map_err(|e| err(what, e))?;
    // Listen before asking, or a quick answer could be missed.
    let mut answers = req.receive_signal("Response").map_err(|e| err(what, e))?;
    call(&token).map_err(|e| err(what, e))?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Some(m) = answers.next() {
            let _ = tx.send(m.body().deserialize::<(u32, HashMap<String, OwnedValue>)>());
        }
    });
    match rx.recv_timeout(ANSWER_TIMEOUT) {
        Ok(Ok((0, results))) => Ok(results),
        Ok(Ok((1, _))) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "declined at this computer",
        )),
        Ok(Ok((code, _))) => Err(err(what, format!("the desktop refused (code {code})"))),
        Ok(Err(e)) => Err(err(what, e)),
        Err(_) => {
            let _ = req.call_noreply("Close", &());
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "nobody allowed it at this computer in time",
            ))
        }
    }
}

fn token_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config")))?;
    Some(base.join("lan-remote").join("remote-desktop-token"))
}

fn load_token() -> Option<String> {
    let t = std::fs::read_to_string(token_file()?).ok()?;
    let t = t.trim().to_string();
    (!t.is_empty()).then_some(t)
}

/// Keeps the token where only this user can read it: whoever holds it can
/// start controlling this desktop without the dialog.
fn save_token(token: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(path) = token_file() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path);
    if let Ok(mut f) = file {
        let _ = f.write_all(token.as_bytes());
    }
}

/// Forgets the saved permission, so the next session asks again.
pub fn forget_permission() {
    if let Some(p) = token_file() {
        let _ = std::fs::remove_file(p);
    }
}

/// Whether a desktop permission is saved (sessions then start without the
/// desktop's dialog, unless the person removed it in Settings).
pub fn has_permission() -> bool {
    load_token().is_some()
}

fn opts<'a, const N: usize>(pairs: [(&'a str, Value<'a>); N]) -> HashMap<&'a str, Value<'a>> {
    pairs.into_iter().collect()
}

impl Session {
    /// Starts a session: screen and input. Shows the desktop's dialog the
    /// first time (or when the saved permission no longer works).
    pub fn start() -> io::Result<Session> {
        let conn = Connection::session().map_err(|e| err("desktop session bus", e))?;
        let remote = portal(&conn, REMOTE)?;
        let cast = portal(&conn, CAST)?;

        // 1. A session.
        let results = request(&conn, "starting remote desktop", |t| {
            remote
                .call_method(
                    "CreateSession",
                    &(opts([
                        ("handle_token", Value::from(t)),
                        ("session_handle_token", Value::from(t)),
                    ]),),
                )
                .map(drop)
        })?;
        let handle: String = results
            .get("session_handle")
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
            .ok_or_else(|| err("starting remote desktop", "no session"))?;
        let handle =
            OwnedObjectPath::try_from(handle).map_err(|e| err("starting remote desktop", e))?;
        let mut session = Session {
            conn: conn.clone(),
            handle: handle.clone(),
            monitors: Vec::new(),
        };
        let h: ObjectPath = handle.as_ref();

        // 2. Keyboard and pointer, remembered until revoked.
        let saved = load_token();
        request(&conn, "asking for keyboard and pointer", |t| {
            let mut o = opts([
                ("handle_token", Value::from(t)),
                ("types", Value::from(1u32 | 2u32)),
                ("persist_mode", Value::from(2u32)),
            ]);
            if let Some(s) = &saved {
                o.insert("restore_token", Value::from(s.as_str()));
            }
            remote.call_method("SelectDevices", &(&h, o)).map(drop)
        })?;

        // 3. Every monitor, with the pointer drawn into the picture.
        let cursor_modes: u32 = cast.get_property("AvailableCursorModes").unwrap_or(1);
        let cursor_mode = if cursor_modes & 2 != 0 { 2u32 } else { 1u32 };
        request(&conn, "asking for the screen", |t| {
            cast.call_method(
                "SelectSources",
                &(
                    &h,
                    opts([
                        ("handle_token", Value::from(t)),
                        ("types", Value::from(1u32)),
                        ("multiple", Value::from(true)),
                        ("cursor_mode", Value::from(cursor_mode)),
                    ]),
                ),
            )
            .map(drop)
        })?;

        // 4. Start: the dialog, unless the saved permission still holds.
        let results = request(&conn, "starting screen sharing", |t| {
            remote
                .call_method("Start", &(&h, "", opts([("handle_token", Value::from(t))])))
                .map(drop)
        })?;
        match results
            .get("restore_token")
            .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        {
            Some(t) => save_token(&t),
            None => forget_permission(),
        }
        let monitors = results.get("streams").map(monitors).unwrap_or_default();
        if monitors.is_empty() {
            return Err(err(
                "starting screen sharing",
                "the desktop shared no screen",
            ));
        }
        session.monitors = monitors;
        Ok(session)
    }

    /// The PipeWire connection that carries the screen.
    pub fn pipewire_fd(&self) -> io::Result<OwnedFd> {
        let cast = portal(&self.conn, CAST)?;
        let fd: zbus::zvariant::OwnedFd = cast
            .call(
                "OpenPipeWireRemote",
                &(&self.handle, HashMap::<&str, Value>::new()),
            )
            .map_err(|e| err("opening the screen stream", e))?;
        Ok(fd.into())
    }

    /// A handle for sending input from another thread.
    pub fn input(&self) -> io::Result<Input> {
        Ok(Input {
            proxy: portal(&self.conn, REMOTE)?,
            handle: self.handle.clone(),
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(p) = Proxy::new(
            &self.conn,
            DEST,
            self.handle.as_ref(),
            "org.freedesktop.portal.Session",
        ) {
            let _ = p.call_method("Close", &());
        }
    }
}

/// Sends pointer and key events into the session.
pub struct Input {
    proxy: Proxy<'static>,
    handle: OwnedObjectPath,
}

fn none() -> HashMap<&'static str, Value<'static>> {
    HashMap::new()
}

impl Input {
    /// Moves the pointer to (x, y) on the monitor's stream, in the
    /// desktop's (logical) pixels.
    pub fn motion(&self, node: u32, x: f64, y: f64) {
        let _ = self.proxy.call_noreply(
            "NotifyPointerMotionAbsolute",
            &(&self.handle, none(), node, x, y),
        );
    }

    /// `button` is an evdev code (BTN_LEFT = 0x110...).
    pub fn button(&self, button: i32, down: bool) {
        let _ = self.proxy.call_noreply(
            "NotifyPointerButton",
            &(&self.handle, none(), button, u32::from(down)),
        );
    }

    /// Wheel clicks: `axis` 0 is vertical (positive scrolls down), 1 horizontal.
    pub fn wheel(&self, axis: u32, steps: i32) {
        let _ = self.proxy.call_noreply(
            "NotifyPointerAxisDiscrete",
            &(&self.handle, none(), axis, steps),
        );
    }

    /// `keycode` is an evdev code (KEY_A = 30...).
    pub fn key(&self, keycode: i32, down: bool) {
        let _ = self.proxy.call_noreply(
            "NotifyKeyboardKeycode",
            &(&self.handle, none(), keycode, u32::from(down)),
        );
    }
}

/// The monitors in Start's "streams" result (a(ua{sv})).
fn monitors(streams: &OwnedValue) -> Vec<Monitor> {
    let streams: Vec<(u32, HashMap<String, OwnedValue>)> = streams
        .try_clone()
        .ok()
        .and_then(|v| v.try_into().ok())
        .unwrap_or_default();
    let pair = |m: &HashMap<String, OwnedValue>, k: &str| -> Option<(i32, i32)> {
        <(i32, i32)>::try_from(m.get(k)?.try_clone().ok()?).ok()
    };
    streams
        .iter()
        .map(|(node, props)| {
            let (x, y) = pair(props, "position").unwrap_or((0, 0));
            let (width, height) = pair(props, "size").unwrap_or((0, 0));
            Monitor {
                node: *node,
                x,
                y,
                width,
                height,
            }
        })
        .collect()
}

/// Keeps the desktop from going idle (and so locking itself, which would
/// end remote control) until dropped.
pub struct IdleInhibit {
    conn: Connection,
    cookie: u32,
}

impl IdleInhibit {
    pub fn new(reason: &str) -> Option<IdleInhibit> {
        let conn = Connection::session().ok()?;
        let p = Proxy::new(
            &conn,
            "org.gnome.SessionManager",
            "/org/gnome/SessionManager",
            "org.gnome.SessionManager",
        )
        .ok()?;
        // Flag 8: inhibit the session from being marked idle.
        let cookie: u32 = p
            .call("Inhibit", &("lan-remote", 0u32, reason, 8u32))
            .ok()?;
        Some(IdleInhibit { conn, cookie })
    }
}

impl Drop for IdleInhibit {
    fn drop(&mut self) {
        if let Ok(p) = Proxy::new(
            &self.conn,
            "org.gnome.SessionManager",
            "/org/gnome/SessionManager",
            "org.gnome.SessionManager",
        ) {
            let _ = p.call_method("Uninhibit", &(self.cookie,));
        }
    }
}

/// True while GNOME's lock screen is up. Asks GNOME Shell, and logind's
/// LockedHint for this session (which GNOME sets too) as a second opinion.
pub fn screen_locked() -> bool {
    // Asked once a second during a session: one connection each for all of it.
    static SESSION: std::sync::OnceLock<Option<Connection>> = std::sync::OnceLock::new();
    static SYSTEM: std::sync::OnceLock<Option<Connection>> = std::sync::OnceLock::new();
    static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let note = |what: &str, e: &dyn std::fmt::Display| {
        if !LOGGED.swap(true, Ordering::SeqCst) {
            eprintln!("lock state: {what}: {e}");
        }
    };
    let shell = SESSION
        .get_or_init(|| Connection::session().ok())
        .as_ref()
        .map(|c| {
            Proxy::new(
                c,
                "org.gnome.ScreenSaver",
                "/org/gnome/ScreenSaver",
                "org.gnome.ScreenSaver",
            )
            .and_then(|p| p.call::<_, _, bool>("GetActive", &()))
        });
    let shell = match shell {
        Some(Ok(locked)) => locked,
        Some(Err(e)) => {
            note("GNOME Shell", &e);
            false
        }
        None => false,
    };
    if shell {
        return true;
    }
    let hint = SYSTEM
        .get_or_init(|| Connection::system().ok())
        .as_ref()
        .map(|c| {
            Proxy::new(
                c,
                "org.freedesktop.login1",
                "/org/freedesktop/login1/session/auto",
                "org.freedesktop.login1.Session",
            )
            .and_then(|p| p.get_property::<bool>("LockedHint"))
        });
    match hint {
        Some(Ok(locked)) => locked,
        Some(Err(e)) => {
            note("logind", &e);
            false
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_monitors_the_desktop_shares() {
        // Built the way the portal sends it: a(ua{sv}).
        let mut a = HashMap::new();
        a.insert("position", Value::from((0i32, 0i32)));
        a.insert("size", Value::from((1920i32, 1080i32)));
        a.insert("source_type", Value::from(1u32));
        let mut b = HashMap::new();
        b.insert("position", Value::from((1920i32, 0i32)));
        b.insert("size", Value::from((1280i32, 1024i32)));
        let streams = vec![(57u32, a), (61u32, b)];
        let v = OwnedValue::try_from(Value::from(streams)).unwrap();
        assert_eq!(
            monitors(&v),
            vec![
                Monitor {
                    node: 57,
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080
                },
                Monitor {
                    node: 61,
                    x: 1920,
                    y: 0,
                    width: 1280,
                    height: 1024
                },
            ]
        );
    }
}
