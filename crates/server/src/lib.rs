//! lan-remote server: accepts one client at a time, streams the screen,
//! and injects the client's mouse, keyboard and clipboard.

pub mod cli;
pub mod mac_unlock;
pub mod platform;
pub mod secret_input;
pub mod secrets;
pub mod session;

use lanr_proto::secure::{is_decrypt_error, OpenReader, Pake, SealWriter};
use lanr_proto::tile::Encoder;
use lanr_proto::wire::{read_msg, write_msg};
use lanr_proto::*;
use std::io::{self, BufReader, BufWriter, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A captured screen in BGRA8.
pub struct Screen<'a> {
    pub width: u16,
    pub height: u16,
    pub stride: usize,
    pub bgra: &'a [u8],
    /// False when the capturer knows nothing changed since the last capture
    /// (DXGI reports this), so the server can skip comparing tiles.
    pub changed: bool,
}

/// Grabs the screen. Implemented per OS in `platform`.
pub trait Capturer: Send {
    fn capture(&mut self) -> io::Result<Screen<'_>>;
    /// The pointer shape, returned only when it changed since the last call.
    fn cursor(&mut self) -> Option<CursorImage> {
        None
    }
}

/// A pointer image in RGBA8. `width == 0` means the pointer is hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorImage {
    pub hot_x: u16,
    pub hot_y: u16,
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
}

/// Injects input and reads/writes the clipboard. Implemented per OS in `platform`.
pub trait Injector: Send {
    fn pointer_move(&mut self, x: u16, y: u16);
    fn pointer_button(&mut self, button: Button, down: bool);
    fn wheel(&mut self, dx: i16, dy: i16);
    fn key(&mut self, hid_usage: u16, down: bool);
    fn set_clipboard_text(&mut self, text: &str);
    /// Returns the clipboard text if it changed since the last call.
    fn poll_clipboard_text(&mut self) -> Option<String>;
    /// The monitor now being shown; pointer coordinates are relative to it.
    fn set_display(&mut self, _display: DisplayInfo) {}
    /// Where the pointer is on the monitor being shown, but only when it was
    /// moved at this machine: None while it sits where `pointer_move` last
    /// put it, or when it is on another monitor or unknown.
    fn pointer_position(&mut self) -> Option<(u16, u16)> {
        None
    }
}

/// Everything OS-specific the server needs.
pub trait Platform: Sync {
    /// The monitors, in the order clients see them.
    fn displays(&self) -> Vec<DisplayInfo>;
    fn capturer(&self, display: &DisplayInfo) -> io::Result<Box<dyn Capturer>>;
    fn injector(&self) -> Box<dyn Injector>;
    /// Gets this computer ready for a session that was just allowed, and
    /// keeps it so until the returned guard is dropped (on Ubuntu: the
    /// desktop's remote desktop permission, which may ask the person at
    /// the computer). PermissionDenied means it was declined there.
    fn begin_session(&self) -> io::Result<Option<Box<dyn std::any::Any>>> {
        Ok(None)
    }
    /// True while the screen is locked (the OS then ignores injected input).
    fn screen_locked(&self) -> bool {
        false
    }
    /// False where a locked screen can't be shared at all (Ubuntu): a
    /// viewer is then turned away with `HelloStatus::Locked`.
    fn can_share_locked(&self) -> bool {
        true
    }
    /// Keeps the display on (so the idle lock doesn't kick in) until the
    /// returned guard is dropped. Called on the session's thread.
    fn keep_display_on(&self) -> Option<Box<dyn std::any::Any>> {
        None
    }
    /// Wakes a sleeping display (on a Mac it then drops out of the display
    /// list) and keeps it awake until the returned guard is dropped.
    fn wake_display(&self) -> Option<Box<dyn std::any::Any>> {
        None
    }
}

/// The monitors, waking the display first if none are on (a Mac whose
/// display slept lists none). Waits up to 5 seconds for them.
fn displays_awake(platform: &dyn Platform) -> io::Result<Vec<DisplayInfo>> {
    let displays = platform.displays();
    if !displays.is_empty() {
        return Ok(displays);
    }
    let _wake = platform.wake_display();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        let displays = platform.displays();
        if !displays.is_empty() {
            return Ok(displays);
        }
    }
    Err(io::Error::other(
        "no displays found (the display did not wake)",
    ))
}

pub struct Config {
    /// The PIN clients must know. Ignored when `pin_sha256` is set.
    pub password: String,
    /// The unattended service stores only a hash of the PIN.
    pub pin_sha256: Option<[u8; 32]>,
    /// Always-on unattended server: refuse viewers while a lan-remote
    /// client runs on this machine (see `lanr_proto::instance`).
    pub unattended: bool,
    /// Upper bound on frames per second.
    pub max_fps: u32,
    /// Print capture/encode timings once a second.
    pub stats: bool,
    /// Between a Mac and a PC, swap Ctrl and Cmd/Win so shortcuts like
    /// copy and paste use the key each user is used to.
    pub swap_cmd_ctrl: bool,
    /// Ask the person at this machine "Allow this connection?" before a
    /// session starts (see `session::set_ask`). Off for the unattended
    /// service, where nobody may be there to answer.
    pub ask_allow: bool,
}

impl Config {
    /// What both sides feed into the key exchange.
    fn secret(&self) -> [u8; 32] {
        self.pin_sha256
            .unwrap_or_else(|| lanr_proto::secure::pin_secret(&self.password))
    }
}

/// SHA-256 of a PIN, as stored by the unattended service.
pub fn pin_hash(pin: &str) -> [u8; 32] {
    lanr_proto::secure::pin_secret(pin)
}

/// True when one side is a Mac and the other isn't.
pub fn needs_cmd_ctrl_swap(client: Os, server: Os) -> bool {
    let mac = |o| o == Os::MacOs;
    client != Os::Unknown && server != Os::Unknown && mac(client) != mac(server)
}

/// Swaps Ctrl ↔ GUI (Cmd/Win), left and right.
pub fn swap_cmd_ctrl(hid: u16) -> u16 {
    use lanr_proto::keymap::hid::*;
    match hid {
        LEFT_CTRL => LEFT_GUI,
        LEFT_GUI => LEFT_CTRL,
        RIGHT_CTRL => RIGHT_GUI,
        RIGHT_GUI => RIGHT_CTRL,
        h => h,
    }
}

/// Per-second timing counters, printed with `--stats`.
#[derive(Default)]
struct Stats {
    since: Option<Instant>,
    captures: u32,
    capture_time: Duration,
    encode_time: Duration,
    frames: u32,
    tiles: u32,
    bytes: u64,
}

impl Stats {
    fn maybe_print(&mut self) {
        let since = *self.since.get_or_insert_with(Instant::now);
        let el = since.elapsed();
        if el < Duration::from_secs(1) {
            return;
        }
        let per = |d: Duration| d.as_secs_f64() * 1000.0 / self.captures.max(1) as f64;
        eprintln!(
            "stats: {:.0} captures/s (capture {:.1} ms, encode {:.1} ms avg), {:.0} frames/s, {:.0} tiles/s, {:.2} MB/s",
            self.captures as f64 / el.as_secs_f64(),
            per(self.capture_time),
            per(self.encode_time),
            self.frames as f64 / el.as_secs_f64(),
            self.tiles as f64 / el.as_secs_f64(),
            self.bytes as f64 / el.as_secs_f64() / 1e6,
        );
        *self = Stats {
            since: Some(Instant::now()),
            ..Default::default()
        };
    }
}

/// While the viewer's own unlock is under way (typing, then waiting for the
/// lock screen to go). The screen unlocking in that time is the viewer's
/// doing, not someone at the Mac's. One session at a time, so one flag.
static UNLOCKING: AtomicBool = AtomicBool::new(false);

/// Wrong PINs in a row, from anyone. PIN checks take turns (see
/// `handle_client`), so this caps guessing for the whole machine, however
/// many connections or addresses a guesser uses.
static PIN_CHECK: Mutex<u32> = Mutex::new(0);

/// How long a wrong PIN holds up the next check: 1 s for the first two
/// (typos), then doubling up to a minute.
fn wrong_pin_delay(in_a_row: u32) -> Duration {
    let secs = if in_a_row <= 2 {
        1
    } else {
        1u64 << (in_a_row - 2).min(6)
    };
    Duration::from_secs(secs.min(60))
}

/// Listens forever, serving one client at a time.
pub fn serve(listener: TcpListener, cfg: &Config, platform: &dyn Platform) -> io::Result<()> {
    // Each connection gets a thread so a second client is told "busy" at
    // once instead of waiting; `session::begin` lets only one in.
    std::thread::scope(|scope| {
        for stream in listener.incoming() {
            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("accept failed: {e}");
                    continue;
                }
            };
            scope.spawn(move || {
                let peer = stream
                    .peer_addr()
                    .map(|a| a.to_string())
                    .unwrap_or_default();
                // A bug in one session must not stop the server (it may be
                // the always-on unattended one): catch it and log it.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    handle_client(stream, cfg, platform)
                }))
                .unwrap_or_else(|_| Err(io::Error::other("session crashed (see log)")));
                // On a Mac this also goes to ~/Library/Logs/lan-remote.log.
                match r {
                    Ok(()) => mac_unlock::note(&format!("client disconnected: {peer}")),
                    Err(e) if e.kind() == io::ErrorKind::ResourceBusy => {
                        mac_unlock::note(&format!("refused {peer}: already serving another client"))
                    }
                    Err(e) => mac_unlock::note(&format!("client {peer} ended: {e}")),
                }
            });
        }
    });
    Ok(())
}

/// Runs one session until the client disconnects.
pub fn handle_client(stream: TcpStream, cfg: &Config, platform: &dyn Platform) -> io::Result<()> {
    stream.set_nodelay(true)?;
    // The monitors are looked up only once the PIN checks out: on a Mac
    // whose display slept that means waking it, which a stranger mustn't do.
    let mut displays = Vec::new();
    let mut current = 0;

    // Handshake. Nothing is captured until the PIN checks out.
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let (version, client_pake, client_os) = match read_msg(&mut &stream)? {
        Msg::Hello { version, pake, os } => (version, pake, os),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "expected Hello")),
    };
    if version != VERSION {
        write_msg(
            &mut &stream,
            &Msg::HelloAck {
                status: HelloStatus::BadVersion,
                width: 0,
                height: 0,
                format: PixelFormat::Rgb565,
            },
        )?;
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("client speaks protocol version {version}, this server {VERSION}"),
        ));
    }
    // One PIN check at a time, so the delay after a wrong PIN can't be
    // dodged by guessing over many connections at once.
    let mut wrong_in_a_row = PIN_CHECK.lock().unwrap_or_else(|e| e.into_inner());
    // Key exchange from the PIN (never sent), then everything is encrypted.
    let (pake, mine) = Pake::start(&cfg.secret());
    write_msg(&mut &stream, &Msg::PakeReply { pake: mine })?;
    let keys = pake.finish(&client_pake)?;
    let mut reader = BufReader::with_capacity(
        64 * 1024,
        OpenReader::new(stream.try_clone()?, &keys.client_to_server),
    );
    let writer = Arc::new(Mutex::new(BufWriter::with_capacity(
        256 * 1024,
        SealWriter::new(stream.try_clone()?, &keys.server_to_client),
    )));
    let status = match read_msg(&mut reader) {
        Ok(Msg::KeyConfirm) => {
            *wrong_in_a_row = 0;
            HelloStatus::Ok
        }
        Err(e) if is_decrypt_error(&e) => {
            // Wrong PIN. Slow down guessing, holding up every other check.
            *wrong_in_a_row = wrong_in_a_row.saturating_add(1);
            let n = *wrong_in_a_row;
            if n >= 3 {
                let peer = stream.peer_addr().map(|a| a.ip().to_string());
                mac_unlock::note(&format!(
                    "wrong PIN from {}: {n} in a row, next try waits {} s",
                    peer.unwrap_or_default(),
                    wrong_pin_delay(n).as_secs()
                ));
            }
            std::thread::sleep(wrong_pin_delay(n));
            HelloStatus::BadPassword
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected KeyConfirm",
            ))
        }
        Err(e) => return Err(e),
    };
    drop(wrong_in_a_row);
    // One client at a time. The guard also drives the on-screen indicator
    // (shown once the session is approved).
    let mut active = if status == HelloStatus::Ok {
        session::begin(&stream)
    } else {
        None
    };
    // The always-on unattended server: never be viewed while this machine
    // is viewing another (that's how loops form).
    let session_lock = if cfg.unattended && active.is_some() {
        if lanr_proto::instance::client_running() {
            None
        } else {
            lanr_proto::instance::hold_session()
        }
    } else {
        None
    };
    let mut status = if status == HelloStatus::Ok
        && (active.is_none() || (cfg.unattended && session_lock.is_none()))
    {
        HelloStatus::Busy
    } else {
        status
    };
    // A locked Mac can't show "Allow this connection?", and nobody is there
    // to answer it. So the viewer gets in with the PIN alone, but only as far
    // as the lock screen: no input and no clipboard until it unlocks the Mac
    // with the Mac's password (`Unlock`).
    let mut password_gate = false;
    // Nothing to show or control, and nobody there to ask: say so.
    if status == HelloStatus::Ok && !platform.can_share_locked() {
        let locked = platform.screen_locked();
        eprintln!("screen locked: {locked}");
        if locked {
            eprintln!("the screen is locked: turning the viewer away");
            status = HelloStatus::Locked;
            drop(active.take());
        }
    }
    if status == HelloStatus::Ok {
        let peer = stream
            .peer_addr()
            .map(|a| a.ip().to_string())
            .unwrap_or_default();
        if cfg.ask_allow && platform.screen_locked() && mac_unlock::supported() {
            mac_unlock::note(&format!(
                "this Mac is locked: {peer} may connect, but must unlock it to use it"
            ));
            password_gate = true;
            session::approve();
        } else if !cfg.ask_allow || session::ask_allow(&peer) {
            session::approve();
        } else {
            status = HelloStatus::Denied;
            drop(active.take()); // frees the slot for the next viewer
        }
    }
    // Held until the session ends (see `Platform::begin_session`).
    let mut _platform_session = None;
    if status == HelloStatus::Ok {
        match platform.begin_session() {
            Ok(guard) => _platform_session = guard,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                eprintln!("{e}");
                status = HelloStatus::Denied;
                drop(active.take());
            }
            Err(e) => {
                eprintln!("could not start sharing the screen: {e}");
                status = HelloStatus::Denied;
                drop(active.take());
            }
        }
    }
    let swap = cfg.swap_cmd_ctrl && needs_cmd_ctrl_swap(client_os, Os::current());
    let mut cap = None;
    let mut injector = None;
    let (width, height) = if status == HelloStatus::Ok {
        let what = |step: &str, e: io::Error| io::Error::new(e.kind(), format!("{step}: {e}"));
        displays = displays_awake(platform)?;
        current = displays.iter().position(|d| d.primary).unwrap_or(0);
        let mut c = platform
            .capturer(&displays[current])
            .map_err(|e| what("starting screen capture", e))?;
        let size = {
            let s = c.capture().map_err(|e| what("first screen capture", e))?;
            (s.width, s.height)
        };
        let mut i = platform.injector();
        i.set_display(displays[current]);
        cap = Some(c);
        injector = Some(i);
        size
    } else {
        (0, 0)
    };
    {
        let mut w = writer.lock().unwrap();
        write_msg(
            &mut *w,
            &Msg::HelloAck {
                status,
                width,
                height,
                format: PixelFormat::Rgb565,
            },
        )?;
        w.flush()?;
    }
    match status {
        HelloStatus::Ok => eprintln!(
            "client connected: {}",
            session::active_peer().unwrap_or_default()
        ),
        HelloStatus::Busy => return Err(io::Error::new(io::ErrorKind::ResourceBusy, "busy")),
        HelloStatus::Denied => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "declined at this computer",
            ))
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{status:?}"),
            ))
        }
    }
    let (Some(mut cap), Some(injector)) = (cap, injector) else {
        unreachable!("set when status is Ok")
    };
    stream.set_read_timeout(None)?;
    send_displays(&writer, current, &displays)?;
    // A viewer is working on this machine: don't let it idle-lock under them.
    let _display_on = platform.keep_display_on();
    let mut locked = false;
    let mut pointer_sent: Option<(u16, u16)> = None;
    let mut lock_checked = Instant::now() - Duration::from_secs(10);

    let acked = Arc::new(AtomicU32::new(0));
    let requested = Arc::new(AtomicUsize::new(current));
    let alive = Arc::new(AtomicBool::new(true));
    // Locked, and the client may send a password to unlock (see mac_unlock).
    let unlockable = Arc::new(AtomicBool::new(false));
    // Admitted without the Allow question: only the lock screen until the
    // viewer unlocks it with the Mac's password.
    let gate = Arc::new(AtomicBool::new(password_gate));
    let injector = Arc::new(Mutex::new(injector));

    // Input thread: everything the client sends.
    let input = {
        let (acked, alive, writer, injector, requested, unlockable, gate) = (
            acked.clone(),
            alive.clone(),
            writer.clone(),
            injector.clone(),
            requested.clone(),
            unlockable.clone(),
            gate.clone(),
        );
        let count = displays.len();
        std::thread::spawn(move || {
            let r = input_loop(
                &mut reader,
                &acked,
                &writer,
                &injector,
                swap,
                &unlockable,
                &gate,
                |i| {
                    if i < count {
                        requested.store(i, Ordering::SeqCst);
                    }
                },
            );
            alive.store(false, Ordering::SeqCst);
            r
        })
    };

    #[cfg(windows)]
    platform::win_desktop::session_started();

    // Screen loop.
    let mut enc = Encoder::new(width, height);
    let mut frame_id: u32 = 0;
    let frame_time = Duration::from_secs(1) / cfg.max_fps.max(1);
    let mut stats = Stats::default();
    let result = (|| -> io::Result<()> {
        // Set after a monitor switch: tell the client once the Resize is out.
        let mut announce = false;
        while alive.load(Ordering::SeqCst) {
            let started = Instant::now();

            // The client asked for another monitor.
            let want = requested.load(Ordering::SeqCst);
            if want != current {
                match platform.capturer(&displays[want]) {
                    Ok(c) => {
                        cap = c;
                        current = want;
                        injector.lock().unwrap().set_display(displays[current]);
                        enc = Encoder::new(0, 0); // forces Resize + a full frame
                        announce = true;
                    }
                    Err(e) => {
                        eprintln!("cannot show display {want}: {e}");
                        requested.store(current, Ordering::SeqCst);
                    }
                }
            }

            // Lock state, checked once a second; told to the client on change.
            if lock_checked.elapsed() >= Duration::from_secs(1) {
                lock_checked = Instant::now();
                let now_locked = platform.screen_locked();
                if !now_locked && gate.load(Ordering::SeqCst) && !UNLOCKING.load(Ordering::SeqCst) {
                    // Unlocked at the Mac itself, not with this viewer's
                    // password: the viewer was never allowed in, so it goes.
                    mac_unlock::note("unlocked here, not by the viewer: ending the session");
                    return Ok(());
                }
                if now_locked != locked {
                    locked = now_locked;
                    let can_unlock = locked && mac_unlock::supported();
                    unlockable.store(can_unlock, Ordering::SeqCst);
                    let mut w = writer.lock().unwrap();
                    write_msg(&mut *w, &Msg::ScreenLocked { locked, can_unlock })?;
                    w.flush()?;
                }
            }

            // Clipboard: server → client (never before the gate opens).
            let clip = if gate.load(Ordering::SeqCst) {
                None
            } else {
                injector.lock().unwrap().poll_clipboard_text()
            };
            if let Some(text) = clip {
                let mut w = writer.lock().unwrap();
                write_msg(
                    &mut *w,
                    &Msg::Clipboard {
                        format: ClipFormat::Text,
                        data: text.into_bytes(),
                    },
                )?;
                w.flush()?;
            }

            // Pointer moved at this machine (someone here is pointing at
            // something): tell the viewer, once per new position.
            let moved_here = injector.lock().unwrap().pointer_position();
            if moved_here.is_some() && moved_here != pointer_sent {
                if let Some((x, y)) = moved_here {
                    let mut w = writer.lock().unwrap();
                    write_msg(&mut *w, &Msg::PointerPos { x, y })?;
                    w.flush()?;
                }
            }
            pointer_sent = moved_here;

            // Pointer shape: sent only when it changes.
            if let Some(c) = cap.cursor() {
                let mut w = writer.lock().unwrap();
                write_msg(
                    &mut *w,
                    &Msg::Cursor {
                        hot_x: c.hot_x,
                        hot_y: c.hot_y,
                        width: c.width,
                        height: c.height,
                        rgba: c.rgba,
                    },
                )?;
                w.flush()?;
            }

            if frame_id.wrapping_sub(acked.load(Ordering::SeqCst)) < MAX_FRAMES_IN_FLIGHT {
                let t0 = Instant::now();
                let screen = cap.capture()?;
                let t1 = Instant::now();
                stats.captures += 1;
                stats.capture_time += t1 - t0;
                if (screen.width, screen.height) != enc.size() {
                    enc = Encoder::new(screen.width, screen.height);
                    let mut w = writer.lock().unwrap();
                    write_msg(
                        &mut *w,
                        &Msg::Resize {
                            width: screen.width,
                            height: screen.height,
                        },
                    )?;
                    drop(w);
                    if std::mem::take(&mut announce) {
                        send_displays(&writer, current, &displays)?;
                    }
                }
                let tiles = if screen.changed || enc.needs_full() {
                    enc.encode(screen.bgra, screen.stride)
                } else {
                    Vec::new()
                };
                stats.encode_time += t1.elapsed();
                if !tiles.is_empty() {
                    stats.frames += 1;
                    stats.tiles += tiles.len() as u32;
                    stats.bytes += tiles.iter().map(|t| t.data.len() as u64 + 13).sum::<u64>();
                    // 64px tiles: even an 8K screen is ~8,100 tiles, far below u16::MAX.
                    frame_id = frame_id.wrapping_add(1);
                    let mut w = writer.lock().unwrap();
                    write_msg(&mut *w, &Msg::Frame { frame_id, tiles })?;
                    w.flush()?;
                }
            }

            if cfg.stats {
                stats.maybe_print();
            }
            if let Some(rest) = frame_time.checked_sub(started.elapsed()) {
                std::thread::sleep(rest);
            }
        }
        Ok(())
    })();

    let _ = stream.shutdown(std::net::Shutdown::Both);
    let input_result = input.join().unwrap_or(Ok(()));
    // A Mac unlocked from this session locks again now that it is over.
    mac_unlock::release();
    // So does a PC whose lock screen the viewer saw (and likely unlocked).
    #[cfg(windows)]
    platform::win_desktop::relock_after_session();
    // A client that closes while we are mid-write shows up as a reset; that's a normal goodbye.
    match result.and(input_result) {
        Err(e) if is_disconnect(&e) => Ok(()),
        r => r,
    }
}

fn send_displays(
    writer: &Mutex<impl Write>,
    current: usize,
    displays: &[DisplayInfo],
) -> io::Result<()> {
    let mut w = writer.lock().unwrap();
    write_msg(
        &mut *w,
        &Msg::Displays {
            current: current as u8,
            list: displays.to_vec(),
        },
    )?;
    w.flush()
}

fn is_disconnect(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
    )
}

/// Keys and mouse buttons the viewer is holding down on this machine.
#[derive(Default)]
struct Held {
    keys: Vec<u16>,
    buttons: Vec<Button>,
}

impl Held {
    fn key(&mut self, hid: u16, down: bool) {
        self.keys.retain(|&k| k != hid);
        if down {
            self.keys.push(hid);
        }
    }
    fn button(&mut self, b: Button, down: bool) {
        self.buttons.retain(|&x| x != b);
        if down {
            self.buttons.push(b);
        }
    }
    /// Lets go of everything still held, newest first.
    fn release(&mut self, injector: &mut dyn Injector) {
        for k in std::mem::take(&mut self.keys).into_iter().rev() {
            injector.key(k, false);
        }
        for b in std::mem::take(&mut self.buttons).into_iter().rev() {
            injector.pointer_button(b, false);
        }
    }
}

/// Reads the viewer's input until it goes. However the session ends (the
/// viewer closes, the network drops, Disconnect is clicked), anything it was
/// still holding is released, so Ctrl or Cmd doesn't stay pressed here.
#[allow(clippy::too_many_arguments)]
fn input_loop(
    reader: &mut impl io::Read,
    acked: &AtomicU32,
    writer: &Mutex<impl Write>,
    injector: &Mutex<Box<dyn Injector>>,
    swap: bool,
    unlockable: &AtomicBool,
    gate: &AtomicBool,
    select_display: impl Fn(usize),
) -> io::Result<()> {
    let mut held = Held::default();
    let r = read_input(
        reader,
        acked,
        writer,
        injector,
        swap,
        unlockable,
        gate,
        select_display,
        &mut held,
    );
    let mut inj = injector.lock().unwrap_or_else(|e| e.into_inner());
    held.release(&mut **inj);
    r
}

#[allow(clippy::too_many_arguments)]
fn read_input(
    reader: &mut impl io::Read,
    acked: &AtomicU32,
    writer: &Mutex<impl Write>,
    injector: &Mutex<Box<dyn Injector>>,
    swap: bool,
    unlockable: &AtomicBool,
    gate: &AtomicBool,
    select_display: impl Fn(usize),
    held: &mut Held,
) -> io::Result<()> {
    loop {
        let msg = match read_msg(reader) {
            Ok(m) => m,
            Err(e) if is_disconnect(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        let gated = gate.load(Ordering::SeqCst);
        match msg {
            Msg::PointerMove { .. }
            | Msg::PointerButton { .. }
            | Msg::Wheel { .. }
            | Msg::Key { .. }
            | Msg::Clipboard { .. }
                if gated => {}
            Msg::FrameAck { frame_id } => acked.store(frame_id, Ordering::SeqCst),
            Msg::PointerMove { x, y } => injector.lock().unwrap().pointer_move(x, y),
            Msg::PointerButton { button, down } => {
                held.button(button, down);
                injector.lock().unwrap().pointer_button(button, down)
            }
            Msg::Wheel { dx, dy } => injector.lock().unwrap().wheel(dx, dy),
            Msg::Key { hid_usage, down } => {
                let hid = if swap {
                    swap_cmd_ctrl(hid_usage)
                } else {
                    hid_usage
                };
                held.key(hid, down);
                injector.lock().unwrap().key(hid, down)
            }
            Msg::Clipboard {
                format: ClipFormat::Text,
                data,
            } => {
                if let Ok(text) = String::from_utf8(data) {
                    injector.lock().unwrap().set_clipboard_text(&text);
                }
            }
            Msg::Ping { nanos } => {
                let mut w = writer.lock().unwrap();
                write_msg(&mut *w, &Msg::Pong { nanos })?;
                w.flush()?;
            }
            Msg::Pong { .. } => {}
            Msg::SelectDisplay { index } => select_display(index as usize),
            Msg::Unlock { password } => {
                // Takes a few seconds; input meanwhile waits, which is fine
                // while locked (nothing else gets through anyway).
                UNLOCKING.store(true, Ordering::SeqCst);
                let result = if unlockable.load(Ordering::SeqCst) {
                    mac_unlock::unlock_session(&password)
                } else {
                    UnlockOutcome::Failed
                };
                if result == UnlockOutcome::Done {
                    gate.store(false, Ordering::SeqCst);
                }
                // Cleared only after the gate: the session loop must never see
                // "unlocked, still gated, no unlock under way" for our own.
                UNLOCKING.store(false, Ordering::SeqCst);
                eprintln!("unlock request: {result:?}");
                let mut w = writer.lock().unwrap();
                write_msg(&mut *w, &Msg::UnlockResult { result })?;
                w.flush()?;
            }
            other => eprintln!(
                "ignoring unexpected message type 0x{:02x}",
                other.type_byte()
            ),
        }
    }
}

#[cfg(test)]
mod held_tests {
    use super::*;

    #[derive(Default)]
    struct Record(Vec<String>);
    impl Injector for Record {
        fn pointer_move(&mut self, _: u16, _: u16) {}
        fn pointer_button(&mut self, b: Button, down: bool) {
            self.0.push(format!("{b:?} {down}"));
        }
        fn wheel(&mut self, _: i16, _: i16) {}
        fn key(&mut self, hid: u16, down: bool) {
            self.0.push(format!("{hid:#x} {down}"));
        }
        fn set_clipboard_text(&mut self, _: &str) {}
        fn poll_clipboard_text(&mut self) -> Option<String> {
            None
        }
    }

    #[test]
    fn whatever_is_still_held_is_released_at_the_end() {
        let mut held = Held::default();
        held.key(0xE0, true); // Ctrl
        held.key(0x06, true); // C
        held.key(0x06, false);
        held.key(0xE3, true); // Cmd / Windows key
        held.key(0xE3, true); // auto-repeat: still once
        held.button(Button::Left, true);
        let mut rec = Record::default();
        held.release(&mut rec);
        assert_eq!(rec.0, ["0xe3 false", "0xe0 false", "Left false"]);
        // Nothing left to release a second time.
        held.release(&mut rec);
        assert_eq!(rec.0.len(), 3);
    }
}

#[cfg(test)]
mod pin_tests {
    #[test]
    fn wrong_pins_slow_down_to_a_minute() {
        let d = |n| super::wrong_pin_delay(n).as_secs();
        let got = [1, 2, 3, 4, 5, 7, 8, 1000].map(d);
        assert_eq!(got, [1, 1, 2, 4, 8, 32, 60, 60]);
    }
}
