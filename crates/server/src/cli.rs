//! The sharing side of the lan-remote app: `lan-remote share [options]`,
//! "Share this computer" from the app's start window, and the optional
//! Windows unattended add-on (`install-service` and friends).

use crate::platform::test::{Recorder, TestPlatform};
use crate::{serve, Config, Platform};
use std::io;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};

const USAGE: &str = "usage: lan-remote share [--password <pin>] [--port <port>] [--fps <n>] \
[--capture dxgi|gdi|stream|image] [--stats] [--no-swap] [--no-prompt] [--test-pattern]
       lan-remote install-service [--port <port>]   (Windows, admin, once; asks for the PIN)
       lan-remote uninstall-service                                  (Windows, admin)";

/// First arguments that start the sharing side instead of the viewer.
pub fn is_server_command(arg: &str) -> bool {
    matches!(
        arg,
        "share" | "service" | "agent" | "install-service" | "uninstall-service" | "probe"
    )
}

/// Set when sharing runs without a console (started from the app's window,
/// or from Finder): errors then show in a window.
static GUI: AtomicBool = AtomicBool::new(false);

struct Opts {
    port: u16,
    password: Option<String>,
    max_fps: u32,
    test_pattern: bool,
    stats: bool,
    swap_cmd_ctrl: bool,
    ask_allow: bool,
    capture: String,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            port: lanr_proto::DEFAULT_PORT,
            password: None,
            max_fps: 60,
            test_pattern: false,
            stats: false,
            swap_cmd_ctrl: true,
            ask_allow: true,
            capture: String::from("dxgi"),
        }
    }
}

/// `lan-remote share ...` and the other commands `is_server_command` accepts.
pub fn main() -> ! {
    let mut args = std::env::args().skip(1).peekable();
    #[cfg(target_os = "macos")]
    if args.peek().map(String::as_str) == Some("probe") {
        mac_probe();
        std::process::exit(0);
    }
    #[cfg(windows)]
    if let Some(cmd) = args.peek() {
        if unattended_command(cmd) {
            std::process::exit(0);
        }
    }
    if args.peek().map(String::as_str) == Some("share") {
        args.next();
    }
    let mut o = Opts::default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => {
                o.port = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| die(USAGE))
            }
            "--password" => o.password = args.next(),
            "--fps" => {
                o.max_fps = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| die(USAGE))
            }
            "--test-pattern" => o.test_pattern = true,
            "--stats" => o.stats = true,
            "--no-swap" => o.swap_cmd_ctrl = false,
            "--no-prompt" => o.ask_allow = false,
            "--capture" => o.capture = args.next().unwrap_or_else(|| die(USAGE)),
            "-h" | "--help" => die(USAGE),
            _ => die(&format!("unknown argument {a}\n{USAGE}")),
        }
    }
    run(o)
}

/// Mac: sharing as the app's start (the last mode used was Share): asks
/// for the PIN in its own window, then runs from the menu bar.
#[cfg(target_os = "macos")]
pub fn share_interactive() -> ! {
    run(Opts::default())
}

/// "Share this computer" from the app's start window, with the PIN chosen
/// there. Shows the sharing status in the menu bar (Mac) or a small window
/// (Windows) until the person stops sharing.
pub fn share_from_window(pin: String) -> ! {
    GUI.store(true, Ordering::SeqCst);
    run(Opts {
        password: Some(pin),
        ..Opts::default()
    })
}

fn run(o: Opts) -> ! {
    let Opts {
        port,
        password,
        max_fps,
        test_pattern,
        stats,
        swap_cmd_ctrl,
        ask_allow,
        capture,
    } = o;
    // Started as a Mac app without a PIN (no Terminal): ask in a window.
    #[cfg(target_os = "macos")]
    let password = password.or_else(|| {
        use crate::platform::mac_banner::{ask_pin, relaunch, PinChoice};
        use std::io::IsTerminal;
        (!io::stdin().is_terminal()).then(|| {
            GUI.store(true, Ordering::SeqCst);
            // The PIN chosen last time is remembered in the Keychain (it is
            // also what unlocking uses as Screen Sharing's VNC password).
            let saved = crate::secrets::saved_share_pin();
            let mut error = None;
            loop {
                match ask_pin(error, saved.as_deref()) {
                    PinChoice::Pin(p) if p.is_empty() => match &saved {
                        Some(s) => break s.clone(),
                        None => error = Some("Choose a PIN first."),
                    },
                    PinChoice::Pin(p) => {
                        if !crate::secrets::save_share_pin(&p) {
                            eprintln!("could not remember the PIN in the Keychain");
                        }
                        break p;
                    }
                    PinChoice::Connect => {
                        if !relaunch(&["--connect"]) {
                            die("Could not reopen lan-remote to connect. Open it again.");
                        }
                        std::process::exit(0);
                    }
                    PinChoice::Quit => std::process::exit(0),
                }
            }
        })
    });
    let password = password.unwrap_or_else(|| {
        crate::secret_input::read_twice("Choose a password (PIN) for this session: ")
            .unwrap_or_else(|e| die(&e.to_string()))
    });
    if password.is_empty() {
        die("a password is required");
    }
    // Never a server and a client on the same computer (screens would nest).
    // The synthetic test pattern shows no real screen, so it is exempt.
    let _instance = if test_pattern {
        None
    } else {
        Some(lanr_proto::instance::claim_server().unwrap_or_else(|e| die(&e)))
    };

    #[cfg(windows)]
    crate::platform::windows::init_process();
    #[cfg(target_os = "macos")]
    if !test_pattern {
        crate::platform::macos::init_process();
    }

    let listener =
        TcpListener::bind(("0.0.0.0", port)).unwrap_or_else(|e| die(&listen_error(port, e)));
    let ips = lan_addresses();
    #[cfg_attr(
        not(any(windows, target_os = "macos", target_os = "linux")),
        allow(unused_variables)
    )]
    let waiting = match ips.first() {
        Some((ip, _)) => format!("Waiting for a connection at {ip}"),
        None => format!("Waiting for a connection on port {port}"),
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let waiting = format!(
        "{waiting} \u{2022} PIN {}",
        crate::secrets::masked(&password)
    );
    // Ubuntu's firewall, when on, silently drops connections it wasn't told
    // to allow: the other computer then only sees "timed out".
    #[cfg(target_os = "linux")]
    let waiting = if crate::platform::linux_share::firewall_on() {
        format!(
            "{waiting}\n\nUbuntu's firewall is on. If the other computer can't connect \
             (timed out), allow lan-remote once in a terminal:\n\
             sudo ufw allow {port}/tcp"
        )
    } else {
        waiting
    };
    match ips.as_slice() {
        [] => eprintln!("lan-remote is sharing this computer on port {port}."),
        [(ip, _)] => {
            eprintln!("lan-remote is sharing this computer. Connect to {ip} (port {port}).")
        }
        [(ip, _), rest @ ..] => {
            eprintln!("lan-remote is sharing this computer. Connect to {ip} (port {port}).");
            for (ip, name) in rest {
                eprintln!("  also reachable as {ip} ({name})");
            }
        }
    }
    eprintln!("Press Ctrl+C to stop sharing.");

    let cfg = Config {
        password,
        pin_sha256: None,
        unattended: false,
        max_fps,
        stats,
        swap_cmd_ctrl,
        ask_allow: ask_allow && !test_pattern,
    };
    if test_pattern {
        if let Err(e) = serve(listener, &cfg, &TestPlatform::new(Recorder::default())) {
            die(&e.to_string());
        }
        std::process::exit(0);
    }
    // The person at this machine always sees when someone is connected.
    #[cfg(windows)]
    {
        crate::platform::win_banner::start();
        crate::session::set_ask(crate::platform::win_banner::ask);
        if GUI.load(Ordering::SeqCst) {
            std::thread::spawn(move || {
                if let Err(e) = serve(listener, &cfg, &*real_platform(capture)) {
                    die(&e.to_string());
                }
                std::process::exit(0);
            });
            crate::platform::win_share::run(waiting);
        }
    }
    #[cfg(target_os = "macos")]
    {
        crate::session::set_ask(crate::platform::mac_banner::ask);
        std::thread::spawn(move || {
            if let Err(e) = serve(listener, &cfg, &*real_platform(capture)) {
                die(&e.to_string());
            }
            std::process::exit(0);
        });
        crate::platform::mac_banner::run(waiting);
    }
    #[cfg(target_os = "linux")]
    {
        crate::session::set_ask(crate::platform::linux_share::ask);
        if GUI.load(Ordering::SeqCst) {
            std::thread::spawn(move || {
                if let Err(e) = serve(listener, &cfg, &*real_platform(capture)) {
                    die(&e.to_string());
                }
                std::process::exit(0);
            });
            crate::platform::linux_share::run(waiting);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Err(e) = serve(listener, &cfg, &*real_platform(capture)) {
            die(&e.to_string());
        }
        std::process::exit(0)
    }
}

fn listen_error(port: u16, e: io::Error) -> String {
    use io::ErrorKind::{AddrInUse, PermissionDenied};
    if !matches!(e.kind(), AddrInUse | PermissionDenied) {
        return format!("Cannot share on port {port}: {e}");
    }
    // Held by the service's agent: in use, or access denied (Windows).
    #[cfg(windows)]
    if crate::platform::win_service::installed() {
        return "This PC is already shared by lan-remote's unattended access (the service \
                you installed), so there is no need to share it again: connect to it with \
                the service's PIN.\n\nTo share from this window instead, remove the \
                service first: in an administrator PowerShell, run this app with \
                uninstall-service (lan-remote.exe uninstall-service)."
            .into();
    }
    if e.kind() == PermissionDenied {
        return format!("Cannot share on port {port}: {e}");
    }
    format!(
        "Port {port} is already in use, probably by another lan-remote that is sharing \
         this computer. Close it first."
    )
}

/// The optional unattended add-on (Windows). Returns true if `cmd` was one.
#[cfg(windows)]
fn unattended_command(cmd: &str) -> bool {
    use crate::platform::win_service as svc;
    match cmd {
        // Started by Windows: keeps an agent running in the console session.
        "service" => {
            if let Err(e) = svc::run() {
                die(&e.to_string());
            }
        }
        // Started by the service as SYSTEM in the user's session.
        "agent" => {
            svc::log_to("agent.log");
            let conf = svc::read_conf().unwrap_or_else(|e| die(&format!("service.conf: {e}")));
            crate::platform::windows::init_process();
            let listener = TcpListener::bind(("0.0.0.0", conf.port))
                .unwrap_or_else(|e| die(&format!("cannot listen on port {}: {e}", conf.port)));
            eprintln!("agent listening on port {}", conf.port);
            let cfg = Config {
                password: String::new(),
                pin_sha256: Some(conf.pin_sha256),
                unattended: true,
                max_fps: 60,
                stats: false,
                swap_cmd_ctrl: true,
                ask_allow: false,
            };
            crate::platform::win_banner::start();
            if let Err(e) = serve(listener, &cfg, &*real_platform("dxgi".into())) {
                die(&e.to_string());
            }
        }
        "install-service" => {
            let mut pin = None;
            let mut port = lanr_proto::DEFAULT_PORT;
            let mut args = std::env::args().skip(2);
            while let Some(a) = args.next() {
                match a.as_str() {
                    "--password" => pin = args.next(),
                    "--port" => {
                        port = args
                            .next()
                            .and_then(|v| v.parse().ok())
                            .unwrap_or_else(|| die(USAGE))
                    }
                    _ => die(&format!("unknown argument {a}\n{USAGE}")),
                }
            }
            let pin = pin.unwrap_or_else(|| {
                crate::secret_input::read_twice("Choose a PIN for unattended access: ")
                    .unwrap_or_else(|e| die(&e.to_string()))
            });
            if pin.is_empty() {
                die("a PIN is required");
            }
            if pin.len() < 8 {
                eprintln!(
                    "Note: this PIN can unlock the computer remotely; a longer one \
                     (8+ characters) is safer."
                );
            }
            match svc::install(&pin, port) {
                Ok(()) => eprintln!(
                    "Unattended access is installed and running on port {port}. It starts \
                     with Windows, works at the lock screen, and shows the red bar while \
                     someone is connected.\nRemove it with: lan-remote uninstall-service"
                ),
                Err(e) => die(&format!("install failed: {e}")),
            }
        }
        "uninstall-service" => match svc::uninstall() {
            Ok(()) => eprintln!("Unattended access is removed."),
            Err(e) => die(&format!("uninstall failed: {e}")),
        },
        _ => return false,
    }
    true
}

#[cfg(windows)]
fn real_platform(kind: String) -> Box<dyn Platform> {
    Box::new(crate::platform::windows::WinPlatform { kind })
}

#[cfg(target_os = "macos")]
fn real_platform(kind: String) -> Box<dyn Platform> {
    Box::new(crate::platform::macos::MacPlatform { kind })
}

#[cfg(target_os = "linux")]
fn real_platform(_kind: String) -> Box<dyn Platform> {
    Box::new(crate::platform::linux::LinuxPlatform::default())
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn real_platform(_kind: String) -> Box<dyn Platform> {
    die("screen capture is only available on Windows, macOS and Linux; use --test-pattern")
}

/// IPv4 addresses other machines on the LAN could use, best guess first.
/// VPN and virtual adapters (WireGuard, VMware, Hyper-V/WSL...) sort last.
fn lan_addresses() -> Vec<(std::net::Ipv4Addr, String)> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut v: Vec<_> = ifaces
        .into_iter()
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => {
                Some((ip, i.name))
            }
            _ => None,
        })
        .collect();
    let rank = |(ip, name): &(std::net::Ipv4Addr, String)| {
        let n = name.to_lowercase();
        let virt = [
            "vpn",
            "wireguard",
            "surfshark",
            "nord",
            "tap",
            "tun",
            "vmware",
            "virtualbox",
            "vethernet",
            "wsl",
            "hyper-v",
            "docker",
            "tailscale",
            "zerotier",
            "loopback",
        ]
        .iter()
        .any(|k| n.contains(k));
        let o = ip.octets();
        let home = o[0] == 192 && o[1] == 168;
        (virt, !home, !ip.is_private())
    };
    v.sort_by_key(rank);
    v
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    if GUI.load(Ordering::SeqCst) {
        #[cfg(target_os = "macos")]
        crate::platform::mac_banner::alert(msg);
        #[cfg(windows)]
        crate::platform::win_share::show_error(msg);
        #[cfg(target_os = "linux")]
        crate::platform::linux_share::show_error(msg);
    }
    std::process::exit(2)
}

/// Diagnostic for the Mac unattended design: from whatever context this runs
/// in (user, root, ssh...), can it see the screen and type into it?
/// Types "abc" (never Return) after 3 s, then grabs one frame.
#[cfg(target_os = "macos")]
fn mac_probe() {
    let mac = crate::platform::macos::MacPlatform {
        kind: "image".into(),
    };
    let uid = unsafe { libc_getuid() };
    println!(
        "uid {uid}, screen locked: {}",
        crate::Platform::screen_locked(&mac)
    );
    std::thread::sleep(std::time::Duration::from_secs(3));
    let mut inj = crate::Platform::injector(&mac);
    for hid in [0x04u16, 0x05, 0x06] {
        inj.key(hid, true);
        inj.key(hid, false);
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    println!("typed abc");
    let displays = crate::Platform::displays(&mac);
    println!("displays: {}", displays.len());
    if let Some(d) = displays.first() {
        match crate::Platform::capturer(&mac, d) {
            Ok(mut c) => match c.capture() {
                Ok(s) => {
                    let lit = s
                        .bgra
                        .chunks_exact(4)
                        .filter(|p| p[0] > 16 || p[1] > 16 || p[2] > 16)
                        .count();
                    println!(
                        "captured {}x{}, {:.1}% non-black",
                        s.width,
                        s.height,
                        100.0 * lit as f64 / (s.bgra.len() / 4).max(1) as f64
                    );
                }
                Err(e) => println!("capture failed: {e}"),
            },
            Err(e) => println!("no capturer: {e}"),
        }
    }
}

#[cfg(target_os = "macos")]
extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}
