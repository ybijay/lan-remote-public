//! Runs a real server and client over localhost TCP.

use lanr_client::{Connection, Event};
use lanr_proto::{Button, ClipFormat, Msg};
use lanr_server::platform::test::{Recorder, TestPlatform};
use lanr_server::{serve, Config};
use std::net::TcpListener;
use std::time::{Duration, Instant};

/// The server allows one session per process, so tests take turns.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn start_server(rec: Recorder) -> std::net::SocketAddr {
    start_server_with(TestPlatform::new(rec))
}

fn start_server_with(platform: TestPlatform) -> std::net::SocketAddr {
    start_server_cfg(platform, false)
}

fn start_server_cfg(platform: TestPlatform, ask_allow: bool) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let cfg = Config {
            password: "1234".into(),
            pin_sha256: None,
            unattended: false,
            max_fps: 200,
            stats: false,
            swap_cmd_ctrl: true,
            ask_allow,
        };
        let _ = serve(listener, &cfg, &platform);
    });
    addr
}

/// Connects, waiting out the previous test's session if it is still closing
/// (the server allows one session per process).
fn connect(addr: std::net::SocketAddr) -> Connection {
    try_connect(addr).unwrap_or_else(|e| panic!("{e}"))
}

/// Like `connect`, returning any error other than "busy".
fn try_connect(addr: std::net::SocketAddr) -> std::io::Result<Connection> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match Connection::connect(addr, "1234") {
            Err(e) if e.kind() == std::io::ErrorKind::ResourceBusy && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            r => return r,
        }
    }
}

fn wait_for(rec: &Recorder, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if rec.events.lock().unwrap().iter().any(|e| e == needle) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "server never saw {needle:?}; saw {:?}",
        rec.events.lock().unwrap()
    );
}

#[test]
fn wrong_password_is_refused() {
    let _turn = serial();
    let addr = start_server(Recorder::default());
    let err = Connection::connect(addr, "nope").err().unwrap();
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
}

/// What the test "person at the server" answers.
static ALLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn answer(_peer: &str) -> bool {
    ALLOW.load(std::sync::atomic::Ordering::SeqCst)
}

#[test]
fn asks_the_person_at_the_server_first() {
    let _turn = serial();
    lanr_server::session::set_ask(answer);
    let addr = start_server_cfg(TestPlatform::new(Recorder::default()), true);
    ALLOW.store(false, std::sync::atomic::Ordering::SeqCst);
    let err = try_connect(addr).err().unwrap();
    assert_eq!(err.kind(), std::io::ErrorKind::ConnectionRefused, "{err}");
    ALLOW.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut c = connect(addr);
    assert!(matches!(c.next_event().unwrap(), Event::Displays { .. }));
}

#[test]
fn streams_frames_and_carries_input_and_clipboard() {
    let _turn = serial();
    let rec = Recorder::default();
    let addr = start_server(rec.clone());
    let mut conn = connect(addr);
    assert_eq!(
        {
            let fb = conn.fb.lock().unwrap();
            (fb.width, fb.height)
        },
        (1280, 720)
    );

    // Several frames arrive, which proves acks keep the flow going.
    let mut frames = 0;
    while frames < 10 {
        match conn.next_event().unwrap() {
            Event::Redraw => frames += 1,
            Event::Displays { .. } => {}
            e => panic!("unexpected {e:?}"),
        }
    }
    assert!(conn.fb.lock().unwrap().pixels.iter().any(|&p| p != 0));

    let s = conn.sender.clone();
    s.send(&Msg::PointerMove { x: 10, y: 20 }).unwrap();
    s.send(&Msg::PointerButton {
        button: Button::Left,
        down: true,
    })
    .unwrap();
    s.send(&Msg::Key {
        hid_usage: 0x04,
        down: true,
    })
    .unwrap();
    s.send(&Msg::Clipboard {
        format: ClipFormat::Text,
        data: b"from client".to_vec(),
    })
    .unwrap();
    wait_for(&rec, "move 10,20");
    wait_for(&rec, "button Left down");
    wait_for(&rec, "key 0x04 down");
    wait_for(&rec, "clipboard from client");

    rec.local_copy("from server");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "server clipboard never arrived");
        if let Event::Clipboard(t) = conn.next_event().unwrap() {
            assert_eq!(t, "from server");
            break;
        }
    }
}

#[test]
fn lists_and_switches_monitors() {
    let _turn = serial();
    let rec = Recorder::default();
    let addr = start_server(rec.clone());
    let mut conn = connect(addr);
    let mut seen_list = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !seen_list && Instant::now() < deadline {
        if let Event::Displays { current, list } = conn.next_event().unwrap() {
            assert_eq!(current, 0);
            assert_eq!(list.len(), 2);
            assert_eq!((list[1].x, list[1].width), (1280, 640));
            seen_list = true;
        }
    }
    assert!(seen_list, "no display list");

    conn.sender.send(&Msg::SelectDisplay { index: 1 }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < deadline, "never switched");
        if let Event::Displays { current: 1, .. } = conn.next_event().unwrap() {
            break;
        }
    }
    let fb = conn.fb.lock().unwrap();
    assert_eq!((fb.width, fb.height), (640, 480));
    drop(fb);
    wait_for(&rec, "display 1280,0 640x480");
}

#[test]
fn second_client_is_refused_while_one_is_connected() {
    let _turn = serial();
    let rec = Recorder::default();
    let addr = start_server(rec.clone());
    let mut first = connect(addr);
    first.next_event().unwrap();
    let err = Connection::connect(addr, "1234").err().unwrap();
    assert_eq!(err.kind(), std::io::ErrorKind::ResourceBusy);
    drop(first);
    // Once the first leaves, a new client gets in.
    connect(addr);
}

#[test]
fn tells_the_client_when_the_screen_locks() {
    let _turn = serial();
    let platform = TestPlatform::new(Recorder::default());
    let locked = platform.locked.clone();
    let addr = start_server_with(platform);
    let mut conn = connect(addr);
    locked.store(true, std::sync::atomic::Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = Vec::new();
    while seen.len() < 2 {
        assert!(Instant::now() < deadline, "saw {seen:?}");
        if let Event::ScreenLocked {
            locked: l,
            can_unlock,
        } = conn.next_event().unwrap()
        {
            assert!(!can_unlock, "nothing to unlock with in this test");
            seen.push(l);
            locked.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    assert_eq!(seen, vec![true, false]);
}
