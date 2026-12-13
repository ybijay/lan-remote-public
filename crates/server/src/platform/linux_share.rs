//! Ubuntu: the sharing side's status and questions. While sharing, an icon
//! in the top bar (StatusNotifierItem, shown by Ubuntu's AppIndicator
//! support) says who is connected, with Disconnect and Stop sharing; where
//! the desktop has no such icons, a small zenity window instead. Questions
//! ("Allow this connection?") are zenity dialogs (the desktop's own tool).

use crate::session;
use std::process::{Command, Stdio};
use std::time::Duration;

fn zenity() -> Command {
    let mut cmd = Command::new("zenity");
    // zenity refuses non-ASCII text (the PIN's dots) unless the locale is
    // UTF-8, which a bare session may not set.
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default()
        .to_ascii_uppercase();
    if !locale.contains("UTF-8") && !locale.contains("UTF8") {
        cmd.env("LC_ALL", "C.UTF-8");
    }
    cmd.stderr(Stdio::null());
    cmd
}

fn markup(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// "Allow this connection?". When the desktop has no saved permission yet,
/// its own dialog asks instead (one question is enough).
pub fn ask(peer: &str) -> bool {
    if !super::linux_portal::has_permission() {
        return true;
    }
    zenity()
        .args([
            "--question".to_string(),
            "--title=lan-remote: allow this connection?".to_string(),
            format!("--text={}", markup(&session::ask_text(peer))),
            "--ok-label=Allow".to_string(),
            "--cancel-label=Decline".to_string(),
            format!("--timeout={}", session::ASK_TIMEOUT_SECS),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether Ubuntu's firewall (ufw) is switched on. Its rules can only be
/// read as root, so whether lan-remote's port is allowed is unknown.
pub fn firewall_on() -> bool {
    std::fs::read_to_string("/etc/ufw/ufw.conf").is_ok_and(|c| {
        c.lines()
            .map(str::trim)
            .any(|l| l.eq_ignore_ascii_case("ENABLED=yes"))
    })
}

/// Shows an error and waits for OK.
pub fn show_error(msg: &str) {
    let _ = zenity()
        .args([
            "--error".to_string(),
            "--title=lan-remote".to_string(),
            format!("--text={}", markup(msg)),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status();
}

/// The top-bar icon: a small monitor, filled red while someone is connected
/// (like the red bar on Windows and the Mac). ARGB32, 32 x 32.
fn monitor_icon(connected: bool) -> ksni::Icon {
    const N: i32 = 32;
    let mut data = vec![0u8; (N * N * 4) as usize];
    let mut put = |x: i32, y: i32, argb: [u8; 4]| {
        let i = ((y * N + x) * 4) as usize;
        data[i..i + 4].copy_from_slice(&argb);
    };
    let white = [255, 255, 255, 255];
    let red = [255, 0xe0, 0x1b, 0x24];
    for y in 5..23 {
        for x in 3..29 {
            let edge = !(5..27).contains(&x) || !(7..21).contains(&y);
            if edge {
                put(x, y, white);
            } else if connected {
                put(x, y, red);
            }
        }
    }
    for y in 23..26 {
        for x in 14..18 {
            put(x, y, white);
        }
    }
    for y in 26..28 {
        for x in 9..23 {
            put(x, y, white);
        }
    }
    ksni::Icon {
        width: N,
        height: N,
        data,
    }
}

struct ShareTray {
    /// "Waiting for a connection at ... • PIN ...", and any notes after it.
    waiting: String,
    /// Who is connected.
    peer: Option<String>,
}

impl ksni::Tray for ShareTray {
    fn id(&self) -> String {
        "lan-remote".into()
    }

    fn title(&self) -> String {
        "lan-remote".into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![monitor_icon(self.peer.is_some())]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: match &self.peer {
                Some(p) => session::banner_text(p),
                None => "lan-remote: sharing this computer".into(),
            },
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        let line = |label: String| -> ksni::MenuItem<Self> {
            StandardItem {
                label,
                enabled: false,
                ..Default::default()
            }
            .into()
        };
        let mut items = Vec::new();
        match &self.peer {
            Some(p) => {
                items.push(line(session::banner_text(p)));
                items.push(
                    StandardItem {
                        label: format!("Disconnect {p}"),
                        activate: Box::new(|_: &mut Self| session::disconnect()),
                        ..Default::default()
                    }
                    .into(),
                );
            }
            None => {
                items.push(line("Sharing this computer".into()));
                for l in self.waiting.lines().filter(|l| !l.trim().is_empty()) {
                    items.push(line(l.to_string()));
                }
            }
        }
        items.push(ksni::MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Stop sharing".into(),
                activate: Box::new(|_: &mut Self| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        );
        items.push(line(lanr_proto::about_line()));
        items
    }
}

/// Sharing's status until the person stops it (the process then exits):
/// the top-bar icon, or the window where the desktop shows no such icons.
pub fn run(waiting: String) -> ! {
    use ksni::blocking::TrayMethods;
    let tray = ShareTray {
        waiting: waiting.clone(),
        peer: None,
    };
    let Ok(handle) = tray.spawn() else {
        run_window(format!(
            "{waiting}\n\nTip: with Ubuntu AppIndicators turned on (Extensions app), \
             this shows as an icon in the top bar instead."
        ));
    };
    // Say where it went: the Share window closes and only the icon stays.
    let note = zenity()
        .args([
            "--notification".to_string(),
            "--text=lan-remote is sharing this computer. Its icon in the top bar shows \
             who is connected and stops sharing."
                .to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn();
    if let Ok(mut c) = note {
        std::thread::spawn(move || c.wait());
    }
    let mut shown = None;
    loop {
        let peer = session::active_peer();
        if peer != shown {
            handle.update(|t| t.peer = peer.clone());
            shown = peer;
        }
        if handle.is_closed() {
            // The top bar went away (the extension was turned off, say):
            // keep a way to see and stop sharing.
            run_window(waiting);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The status window, until the person clicks "Stop sharing" or closes it;
/// then sharing ends (the process exits). zenity can't change a message's
/// text, so when it changes (someone connects or leaves) the window is
/// shown again with the new text.
fn run_window(waiting: String) -> ! {
    let show = |text: &str| {
        zenity()
            .args([
                "--info".to_string(),
                format!("--title=lan-remote {}: sharing", lanr_proto::app_version()),
                format!("--text={}", markup(text)),
                "--ok-label=Stop sharing".to_string(),
                "--width=420".to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
    };
    let mut shown = String::new();
    let mut child = None;
    loop {
        let text = match session::active_peer() {
            Some(peer) => format!(
                "{}.\n\nUbuntu's top bar shows it too; you can end it there.",
                session::banner_text(&peer)
            ),
            None => format!("Sharing this computer.\n\n{waiting}"),
        };
        let text = format!("{text}\n\n{}", lanr_proto::about_line());
        if text != shown {
            if let Some(mut c) = child.take() {
                let _ = std::process::Child::kill(&mut c);
                let _ = c.wait();
            }
            match show(&text) {
                Ok(c) => child = Some(c),
                // No zenity: share until stopped in the terminal (Ctrl+C).
                Err(_) => loop {
                    std::thread::sleep(Duration::from_secs(3600));
                },
            }
            shown = text;
        }
        // Closed or "Stop sharing": the end.
        if let Some(c) = child.as_mut() {
            if let Ok(Some(_)) = c.try_wait() {
                std::process::exit(0);
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}
