//! lan-remote: one app that either views and controls another computer
//! (the default) or shares this one (`share`, or the start window's
//! "Share this computer" button).
//!
//! Ctrl+Alt+Enter toggles full screen (handled locally, not sent).
//! The viewer window lives in `gui.rs`; sharing lives in `lanr_server::cli`.

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod connect;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod gui;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod keyhook;
#[cfg(any(windows, target_os = "macos", target_os = "linux", test))]
mod recent;
#[cfg(any(windows, target_os = "macos", target_os = "linux", test))]
mod unlock_panel;

use lanr_client::{resolve, Connection, Event};
use std::io::{self, Write};
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const USAGE: &str =
    "usage: lan-remote                    (start window: connect, or share this computer)
       lan-remote <ip[:port]> [--password <pin>] [--bench <seconds> [--snapshot <file.bmp>]]
       lan-remote share [--password <pin>] [--port <port>] [more: lan-remote share --help]";

fn main() {
    if std::env::args()
        .nth(1)
        .is_some_and(|a| lanr_server::cli::is_server_command(&a))
    {
        lanr_server::cli::main();
    }
    let mut target = None;
    let mut password = None;
    let mut bench = None;
    let mut snapshot: Option<String> = None;
    // Reopened from the Mac's Share window: "Connect to another computer".
    let mut connect_mode = false;
    // Mac: started by the connect form to connect and view (see start_window).
    let mut view_mode = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--password" => password = args.next(),
            "--snapshot" => snapshot = args.next(),
            "--bench" => {
                bench = Some(
                    args.next()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or_else(|| die(USAGE)),
                )
            }
            "--connect" => connect_mode = true,
            "--view" => view_mode = true,
            "-h" | "--help" => die(USAGE),
            "-V" | "--version" => {
                println!("{}", lanr_proto::about_line());
                std::process::exit(0);
            }
            _ if target.is_none() && !a.starts_with('-') => target = Some(a),
            _ => die(&format!("unknown argument {a}\n{USAGE}")),
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let _ = (connect_mode, view_mode); // no start window here

    // Started without an address or PIN (e.g. double-clicked): show the
    // start window instead of asking in a console.
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if bench.is_none() && (target.is_none() || password.is_none()) {
        connect::hide_own_console();
        POPUP_ERRORS.store(true, Ordering::SeqCst);
        // With no console, a crash would vanish silently: show it instead.
        #[cfg(windows)]
        {
            let default_hook = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                default_hook(info);
                if POPUP_ERRORS.load(Ordering::SeqCst) {
                    connect::show_error(&format!("lan-remote crashed: {info}"));
                }
            }));
        }
        if connect_mode {
            connect::remember_mode(false);
        }
        #[cfg(windows)]
        let _ = view_mode;
        #[cfg(windows)]
        start_window(target, password);
        #[cfg(target_os = "macos")]
        start_window(target, password, view_mode);
        #[cfg(target_os = "linux")]
        {
            let _ = view_mode;
            // Without zenity (or a desktop), ask in the terminal instead.
            if connect::available() {
                start_window(target, password);
            }
            POPUP_ERRORS.store(false, Ordering::SeqCst);
        }
    }

    // Never a client and a server on the same computer (screens would nest).
    // Headless --bench shows nothing, so it stays available for testing.
    let _instance = if bench.is_none() {
        Some(lanr_proto::instance::claim_client().unwrap_or_else(|e| die(&e)))
    } else {
        None
    };
    let target = target.unwrap_or_else(|| prompt("Server IP address: "));
    let password = password.unwrap_or_else(|| {
        lanr_server::secret_input::read("Password: ").unwrap_or_else(|e| die(&e.to_string()))
    });

    let addr = resolve(&target).unwrap_or_else(|e| die(&format!("{target}: {e}")));
    #[cfg(target_os = "macos")]
    if bench.is_none() {
        keyhook::request_permission();
    }
    eprintln!("Connecting to {addr}...");
    let conn = Connection::connect(addr, &password)
        .unwrap_or_else(|e| die(&format!("Could not connect to {addr}: {e}")));

    if let Some(secs) = bench {
        run_bench(conn, secs, snapshot.as_deref());
        return;
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if let Err(msg) = gui::run(conn, addr) {
        die(&msg);
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    die("this build has no window on this OS; use --bench <seconds>");
}

/// Errors go to a pop-up instead of the console (start window mode).
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
static POPUP_ERRORS: AtomicBool = AtomicBool::new(false);

/// The start window: Connect (the default), or Share this computer. Opens
/// on whichever was used last; an address given on the command line means
/// Connect.
#[cfg(any(windows, target_os = "linux"))]
fn start_window(mut target: Option<String>, mut password: Option<String>) -> ! {
    use connect::Choice;
    let mut share = target.is_none() && connect::last_mode_was_share();
    let mut error: Option<String> = None;
    loop {
        if share {
            match connect::ask_share_pin(error.take().as_deref()) {
                Choice::Go(pin) if pin.is_empty() => {
                    error = Some("Choose a PIN first.".into());
                }
                Choice::Go(pin) => {
                    connect::remember_mode(true);
                    lanr_server::cli::share_from_window(pin);
                }
                Choice::Switch => share = false,
                Choice::Quit => std::process::exit(0),
            }
            continue;
        }
        match connect_with_form(target.take(), password.take()) {
            Some((conn, addr, _instance)) => {
                connect::remember_mode(false);
                if let Err(msg) = gui::run(conn, addr) {
                    die(&msg);
                }
                std::process::exit(0);
            }
            None => share = true,
        }
    }
}

/// The Mac start window. Viewing and sharing each run in their own fresh
/// start of the app: once one mode's windows have been up, macOS won't
/// reliably show the other's (the sharing bar and menu stayed invisible).
/// The same holds for the viewer after the connect form: its window opened
/// minimized or behind. So the form only asks, and a fresh copy of the app
/// (`--view`) connects and shows the remote screen; if that fails, it
/// reopens the form with the error. The PIN travels in the environment,
/// never on a command line.
#[cfg(target_os = "macos")]
fn start_window(target: Option<String>, password: Option<String>, view: bool) -> ! {
    use connect::Choice;
    use lanr_server::platform::mac_banner::{relaunch, relaunch_with};
    if view {
        view_from_form(target.unwrap_or_default());
    }
    if target.is_none() && connect::last_mode_was_share() {
        lanr_server::cli::share_interactive();
    }
    // Any macOS permission prompt comes now, not mid-connection.
    keyhook::request_permission();
    let mut error = take_env("LANR_FORM_ERROR");
    let mut target = target
        .or_else(|| take_env("LANR_FORM_TARGET"))
        .or_else(connect::last_server)
        .unwrap_or_default();
    let mut pin = password
        .or_else(|| take_env("LANR_PIN"))
        .unwrap_or_default();
    let mut name = take_env("LANR_FORM_NAME").unwrap_or_default();
    loop {
        match connect::ask(&target, &name, &pin, error.as_deref()) {
            Choice::Go((t, n, p)) => (target, name, pin) = (t, n, p),
            Choice::Switch => {
                connect::remember_mode(true);
                if !relaunch(&["share"]) {
                    connect::remember_mode(false);
                    die("Could not reopen lan-remote to share this Mac. Open it again.");
                }
                std::process::exit(0);
            }
            Choice::Quit => std::process::exit(0),
        }
        if target.is_empty() {
            error = Some(NO_ADDRESS.into());
            continue;
        }
        connect::remember_mode(false);
        if !relaunch_with(
            &["--view", &target],
            &[("LANR_PIN", &pin), ("LANR_FORM_NAME", &name)],
        ) {
            die("Could not reopen lan-remote to connect. Open it again.");
        }
        std::process::exit(0);
    }
}

/// The fresh copy started by the Mac connect form: connects, then shows
/// the remote screen. On failure it reopens the form with the reason.
#[cfg(target_os = "macos")]
fn view_from_form(target: String) -> ! {
    let pin = take_env("LANR_PIN").unwrap_or_default();
    let name = take_env("LANR_FORM_NAME").unwrap_or_default();
    match try_connect(&target, &pin) {
        Ok((conn, addr, _instance)) => {
            connect::remember_server(&target, &name, &pin);
            if let Err(msg) = gui::run(conn, addr) {
                die(&msg);
            }
            std::process::exit(0);
        }
        Err((error, wrong_pin)) => {
            let mut env = vec![
                ("LANR_FORM_ERROR", error.as_str()),
                ("LANR_FORM_TARGET", target.as_str()),
                ("LANR_FORM_NAME", name.as_str()),
            ];
            if wrong_pin {
                connect::forget_pin(&target);
            } else {
                env.push(("LANR_PIN", pin.as_str()));
            }
            if !lanr_server::platform::mac_banner::relaunch_with(&["--connect"], &env) {
                die(&error);
            }
            std::process::exit(0);
        }
    }
}

/// Reads and forgets a variable handed over by `relaunch_with`.
#[cfg(target_os = "macos")]
fn take_env(key: &str) -> Option<String> {
    let v = std::env::var(key).ok();
    std::env::remove_var(key);
    v.filter(|v| !v.is_empty())
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
const NO_ADDRESS: &str =
    "Type the other computer's IP address (lan-remote shows it there while sharing).";

/// One connection attempt from the start window. The error says why, and
/// whether it was the PIN.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn try_connect(
    target: &str,
    pin: &str,
) -> Result<
    (
        Connection,
        std::net::SocketAddr,
        lanr_proto::instance::InstanceLock,
    ),
    (String, bool),
> {
    // Counts as viewing only from here: an open start window doesn't
    // keep this computer from being viewed.
    let instance = lanr_proto::instance::claim_client().map_err(|e| (e, false))?;
    let result = resolve(target).and_then(|addr| {
        eprintln!("Connecting to {addr}...");
        Connection::connect(addr, pin).map(|c| (c, addr, instance))
    });
    result.map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            (
                "Wrong PIN. Check the PIN on the other computer and try again.".into(),
                true,
            )
        } else {
            (format!("Could not connect to {target}: {e}"), false)
        }
    })
}

/// Asks for the address and PIN until a connection works. None if the
/// person chose "Share this computer" instead; exits if they cancel.
#[cfg(any(windows, target_os = "linux"))]
fn connect_with_form(
    target: Option<String>,
    password: Option<String>,
) -> Option<(
    Connection,
    std::net::SocketAddr,
    lanr_proto::instance::InstanceLock,
)> {
    use connect::Choice;
    let mut target = target.or_else(connect::last_server).unwrap_or_default();
    let mut pin = password.unwrap_or_default();
    let mut name = String::new();
    let mut error: Option<String> = None;
    loop {
        match connect::ask(&target, &name, &pin, error.as_deref()) {
            Choice::Go((t, n, p)) => (target, name, pin) = (t, n, p),
            Choice::Switch => return None,
            Choice::Quit => std::process::exit(0),
        }
        if target.is_empty() {
            error = Some(NO_ADDRESS.into());
            continue;
        }
        match try_connect(&target, &pin) {
            Ok(ok) => {
                connect::remember_server(&target, &name, &pin);
                return Some(ok);
            }
            Err((e, wrong_pin)) => {
                error = Some(e);
                if wrong_pin {
                    connect::forget_pin(&target);
                    pin.clear();
                }
            }
        }
    }
}

/// Headless mode for measuring throughput: `--bench <seconds>`.
fn run_bench(mut conn: Connection, seconds: u64, snapshot: Option<&str>) {
    {
        let fb = conn.fb.lock().unwrap();
        println!("remote screen {}x{}", fb.width, fb.height);
    }
    // Frames are counted on a reader thread so a quiet (unchanging) screen
    // can't keep us waiting past the deadline.
    let fb = conn.fb.clone();
    let frames = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    {
        let frames = frames.clone();
        std::thread::spawn(move || loop {
            match conn.next_event() {
                Ok(Event::Redraw) => {
                    frames.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                Ok(Event::Cursor { width, height, .. }) => {
                    println!("remote cursor: {width}x{height}");
                }
                Ok(Event::ScreenLocked { locked, .. }) => {
                    println!(
                        "remote screen {}",
                        if locked { "locked" } else { "unlocked" }
                    )
                }
                Ok(Event::UnlockResult(r)) => println!("unlock: {r:?}"),
                Ok(Event::Displays { current, list }) => {
                    let all: Vec<String> = list
                        .iter()
                        .map(|d| format!("{}x{} at {},{}", d.width, d.height, d.x, d.y))
                        .collect();
                    println!(
                        "remote monitors: {} (showing {}): {}",
                        list.len(),
                        current + 1,
                        all.join(", ")
                    );
                }
                Ok(_) => {}
                Err(e) => die(&format!("connection lost: {e}")),
            }
        });
    }
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(seconds));
    let frames = frames.load(std::sync::atomic::Ordering::Relaxed);
    let secs = start.elapsed().as_secs_f64();
    println!(
        "{frames} frames in {secs:.1}s ({:.1} fps)",
        frames as f64 / secs
    );
    if let Some(path) = snapshot {
        let fb = fb.lock().unwrap();
        match write_bmp(path, fb.width, fb.height, &fb.pixels) {
            Ok(()) => println!("saved what the client received to {path}"),
            Err(e) => eprintln!("could not save {path}: {e}"),
        }
    }
}

/// Writes a 32-bit top-down BMP (no extra dependencies).
fn write_bmp(path: &str, w: usize, h: usize, px: &[u32]) -> io::Result<()> {
    let data = (w * h * 4) as u32;
    let mut b = Vec::with_capacity(54 + data as usize);
    b.extend_from_slice(b"BM");
    b.extend_from_slice(&(54 + data).to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&54u32.to_le_bytes());
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&(w as i32).to_le_bytes());
    b.extend_from_slice(&(-(h as i32)).to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&32u16.to_le_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&data.to_le_bytes());
    b.extend_from_slice(&[0; 16]);
    for p in px {
        b.extend_from_slice(&(p | 0xff00_0000).to_le_bytes());
    }
    std::fs::write(path, b)
}

fn prompt(q: &str) -> String {
    eprint!("{q}");
    let _ = io::stderr().flush();
    let mut s = String::new();
    io::stdin()
        .read_line(&mut s)
        .unwrap_or_else(|e| die(&e.to_string()));
    s.trim().to_string()
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if POPUP_ERRORS.load(Ordering::SeqCst) {
        connect::show_error(msg);
        std::process::exit(2);
    }
    if cfg!(windows) && std::env::args().len() == 1 {
        eprintln!("Press Enter to close.");
        let _ = io::stdin().read_line(&mut String::new());
    }
    std::process::exit(2)
}
