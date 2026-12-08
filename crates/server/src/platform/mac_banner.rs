//! A red floating bar at the top of the main screen while a client is
//! connected, with a Disconnect button. AppKit needs the main thread, so
//! `run` takes it over; the server itself runs on another thread.
//! The bar is left out of screen capture (`sharingType = none`).
//!
//! Also puts a "lan-remote" item in the menu bar: click it to see whether the
//! server is waiting or who is connected, end the session, or quit.
//! Started as an app (no Terminal), the PIN is asked in a small window.

use crate::session;
use objc2::encode::{Encode, Encoding};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{class, define_class, msg_send, sel, AllocAnyThread};
use std::cell::RefCell;
use std::ffi::{c_char, CStr, CString};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}
unsafe impl Encode for Rect {
    const ENCODING: Encoding = Encoding::Struct(
        "CGRect",
        &[
            Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]),
            Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]),
        ],
    );
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Size {
    w: f64,
    h: f64,
}
unsafe impl Encode for Size {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

const WIDTH: f64 = 640.0;
const HEIGHT: f64 = 34.0;

struct Ui {
    panel: *mut AnyObject,
    label: *mut AnyObject,
    /// The menu-bar item's button, its status line and Disconnect item.
    status_button: *mut AnyObject,
    status_line: *mut AnyObject,
    /// The menu-bar item's menu (closed before asking "Allow?").
    menu: *mut AnyObject,
    disconnect_item: *mut AnyObject,
    /// Shown while macOS blocks mouse and keyboard control.
    input_item: *mut AnyObject,
    /// Shown while macOS hides other apps' windows from capture.
    screen_item: *mut AnyObject,
    perms_ok: Option<(bool, bool)>,
    /// "Waiting for a connection at ..." text.
    waiting: String,
    /// Since when a session runs without the bar on screen (see `update`).
    bar_missing: Option<std::time::Instant>,
    shown: Option<Option<String>>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; no Drop impl.
    #[unsafe(super(NSObject))]
    #[name = "LanRemoteBannerTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(disconnect:))]
        fn disconnect(&self, _sender: *mut AnyObject) {
            session::disconnect();
        }

        /// Stops sharing and opens the connect window instead.
        #[unsafe(method(connectOther:))]
        fn connect_other(&self, _sender: *mut AnyObject) {
            session::disconnect();
            let _ = relaunch(&["--connect"]);
            std::process::exit(0);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: *mut AnyObject) {
            session::disconnect();
            std::process::exit(0);
        }

        #[unsafe(method(openAccessibility:))]
        fn open_accessibility(&self, _sender: *mut AnyObject) {
            unsafe {
                let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: ns(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")];
                let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
                let _: bool = msg_send![ws, openURL: url];
            }
        }

        #[unsafe(method(openScreenRecording:))]
        fn open_screen_recording(&self, _sender: *mut AnyObject) {
            unsafe {
                let url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: ns(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")];
                let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
                let _: bool = msg_send![ws, openURL: url];
            }
        }

        #[unsafe(method(abortAsk:))]
        fn abort_ask(&self, _timer: *mut AnyObject) {
            unsafe {
                let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
                let _: () = msg_send![app, abortModal];
            }
        }

        /// While "Allow?" is up: keep it above every window. `runModal`
        /// resets the level, so this runs from a timer during the modal.
        #[unsafe(method(raiseAlert:))]
        fn raise_alert(&self, timer: *mut AnyObject) {
            unsafe {
                let window: *mut AnyObject = msg_send![timer, userInfo];
                if !window.is_null() {
                    let _: () = msg_send![window, setLevel: 25isize]; // status-bar level
                    let _: () = msg_send![window, orderFrontRegardless];
                }
            }
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _timer: *mut AnyObject) {
            unsafe {
                answer_ask(self);
                update();
            }
        }
    }
);

impl Target {
    fn new() -> Retained<Self> {
        unsafe { msg_send![Self::alloc(), init] }
    }
}

unsafe fn ns(s: &str) -> *mut AnyObject {
    let c = CString::new(s.replace('\0', "")).unwrap_or_default();
    msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()]
}

/// Top centre of the screen with the menu bar.
unsafe fn place(panel: *mut AnyObject) {
    let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
    let screen: *mut AnyObject = msg_send![screens, firstObject];
    if screen.is_null() {
        return;
    }
    let vf: Rect = msg_send![screen, visibleFrame];
    let r = Rect {
        x: vf.x + (vf.w - WIDTH) / 2.0,
        y: vf.y + vf.h - HEIGHT - 6.0,
        w: WIDTH,
        h: HEIGHT,
    };
    let _: () = msg_send![panel, setFrame: r, display: true];
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(option: u32, window: u32) -> *mut AnyObject;
}

/// Whether the window server really shows `window` (AppKit's `isVisible`
/// can say yes while it doesn't).
unsafe fn on_screen(window: *mut AnyObject) -> bool {
    const INCLUDING_WINDOW: u32 = 1 << 3;
    let number: isize = msg_send![window, windowNumber];
    if number <= 0 {
        return false;
    }
    let list = CGWindowListCopyWindowInfo(INCLUDING_WINDOW, number as u32);
    if list.is_null() {
        return false;
    }
    let count: usize = msg_send![list, count];
    let mut shown = false;
    if count > 0 {
        let info: *mut AnyObject = msg_send![list, objectAtIndex: 0usize];
        let v: *mut AnyObject = msg_send![info, objectForKey: ns("kCGWindowIsOnscreen")];
        shown = !v.is_null() && msg_send![v, boolValue];
    }
    let _: () = msg_send![list, release];
    shown
}

unsafe fn update() {
    UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        let Some(ui) = ui.as_mut() else { return };
        let input = super::macos::input_allowed();
        let screen = super::macos::capture_allowed();
        let ok = input && screen;
        if ui.perms_ok != Some((input, screen)) {
            let _: () = msg_send![ui.input_item, setHidden: input];
            let _: () = msg_send![ui.screen_item, setHidden: screen];
            ui.perms_ok = Some((input, screen));
            ui.shown = None; // refresh the menu-bar title too
        }
        let peer = session::active_peer();
        // Fail closed: nobody may view this Mac without the red bar showing.
        // If macOS keeps it off the screen, try again; after 2 s, end it.
        if peer.is_some() && ui.shown.as_ref() == Some(&peer) {
            let visible = on_screen(ui.panel);
            if visible {
                ui.bar_missing = None;
            } else {
                let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
                let _: () = msg_send![app, unhide: std::ptr::null_mut::<AnyObject>()];
                let _: () = msg_send![ui.panel, orderFrontRegardless];
                let since = *ui.bar_missing.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() > std::time::Duration::from_secs(2) {
                    eprintln!("the session bar could not be shown: ending the session");
                    session::disconnect();
                    ui.bar_missing = None;
                }
            }
        }
        if ui.shown.as_ref() == Some(&peer) {
            return;
        }
        match &peer {
            Some(p) => {
                let _: () = msg_send![ui.label, setStringValue: ns(&session::banner_text(p))];
                place(ui.panel);
                let _: () = msg_send![ui.panel, orderFrontRegardless];
                let t = if ok {
                    "lan-remote \u{25CF}"
                } else {
                    "lan-remote \u{25CF} \u{26A0}"
                };
                let _: () = msg_send![ui.status_button, setTitle: ns(t)];
                let _: () = msg_send![ui.status_line, setTitle: ns(&format!("Connected to {p}"))];
                let _: () = msg_send![ui.disconnect_item, setEnabled: true];
            }
            None => {
                let _: () = msg_send![ui.panel, orderOut: std::ptr::null_mut::<AnyObject>()];
                let t = if ok {
                    "lan-remote"
                } else {
                    "lan-remote \u{26A0}"
                };
                let _: () = msg_send![ui.status_button, setTitle: ns(t)];
                let _: () = msg_send![ui.status_line, setTitle: ns(&ui.waiting)];
                let _: () = msg_send![ui.disconnect_item, setEnabled: false];
            }
        }
        ui.shown = Some(peer);
    });
}

unsafe fn menu_item(
    title: &str,
    action: Option<objc2::runtime::Sel>,
    target: &Target,
) -> *mut AnyObject {
    let item: *mut AnyObject = msg_send![class!(NSMenuItem), alloc];
    let item: *mut AnyObject = match action {
        Some(a) => msg_send![item, initWithTitle: ns(title), action: a, keyEquivalent: ns("")],
        None => msg_send![item, initWithTitle: ns(title),
            action: None::<objc2::runtime::Sel>, keyEquivalent: ns("")],
    };
    if action.is_some() {
        let _: () = msg_send![item, setTarget: target];
    } else {
        let _: () = msg_send![item, setEnabled: false];
    }
    item
}

/// Opened from Finder, a fresh app can start behind Finder's window:
/// finish launching first, then take the focus.
/// Stays a menu-bar (accessory) app throughout: switching from a regular
/// app to accessory while running makes macOS 27 announce "running in the
/// background".
unsafe fn bring_to_front(app: *mut AnyObject) {
    let _: bool = msg_send![app, setActivationPolicy: 1isize];
    let _: () = msg_send![app, finishLaunching];
    let _: () = msg_send![app, activateIgnoringOtherApps: true];
}

/// Keeps an alert above other apps' windows.
unsafe fn float(alert: *mut AnyObject) {
    let window: *mut AnyObject = msg_send![alert, window];
    let _: () = msg_send![window, setLevel: 3isize]; // NSFloatingWindowLevel
}

/// A pending "Allow this connection?" question from a session thread.
static ASK_REQ: std::sync::Mutex<Option<(String, std::sync::mpsc::Sender<bool>)>> =
    std::sync::Mutex::new(None);

/// Asks the person at this Mac whether `peer` may connect (called from a
/// session thread; the alert itself runs on the main thread).
pub fn ask(peer: &str) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    *ASK_REQ.lock().unwrap() = Some((peer.to_string(), tx));
    let wait = std::time::Duration::from_secs(session::ASK_TIMEOUT_SECS as u64 + 5);
    rx.recv_timeout(wait).unwrap_or(false)
}

/// On the main thread: shows a pending question, if any, and answers it.
unsafe fn answer_ask(target: &Target) {
    let Some((peer, tx)) = ASK_REQ.lock().unwrap().take() else {
        return;
    };
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            let _: () = msg_send![ui.menu, cancelTracking];
        }
    });
    let allowed = autoreleasepool(|_| {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, unhide: std::ptr::null_mut::<AnyObject>()];
        let _: () = msg_send![app, activateIgnoringOtherApps: true];
        let alert: *mut AnyObject = msg_send![class!(NSAlert), new];
        let _: () = msg_send![alert, setMessageText: ns("Allow this connection?")];
        let _: () = msg_send![alert, setInformativeText: ns(&session::ask_text(&peer))];
        let _: *mut AnyObject = msg_send![alert, addButtonWithTitle: ns("Allow")];
        let _: *mut AnyObject = msg_send![alert, addButtonWithTitle: ns("Deny")];
        // Above every other window, even if macOS won't bring this app
        // forward: the person here must see the question.
        let window: *mut AnyObject = msg_send![alert, window];
        let _: () = msg_send![window, setCollectionBehavior: (1usize | 16 | 256)];
        let raise: *mut AnyObject = msg_send![class!(NSTimer),
            timerWithTimeInterval: 0.2f64,
            target: target,
            selector: sel!(raiseAlert:),
            userInfo: window,
            repeats: true];
        // Unanswered: give up after the timeout (counts as Deny).
        let timer: *mut AnyObject = msg_send![class!(NSTimer),
            timerWithTimeInterval: session::ASK_TIMEOUT_SECS as f64,
            target: target,
            selector: sel!(abortAsk:),
            userInfo: std::ptr::null_mut::<AnyObject>(),
            repeats: false];
        let run_loop: *mut AnyObject = msg_send![class!(NSRunLoop), currentRunLoop];
        let _: () = msg_send![run_loop, addTimer: timer, forMode: ns("kCFRunLoopCommonModes")];
        let _: () = msg_send![run_loop, addTimer: raise, forMode: ns("kCFRunLoopCommonModes")];
        let resp: isize = msg_send![alert, runModal];
        let _: () = msg_send![timer, invalidate];
        let _: () = msg_send![raise, invalidate];
        let _: () = msg_send![alert, release];
        resp == 1000
    });
    let _ = tx.send(allowed);
}

unsafe fn is_main_thread() -> bool {
    msg_send![class!(NSThread), isMainThread]
}

/// Shows a message in a window (for errors when there is no Terminal).
pub fn alert(msg: &str) {
    if !unsafe { is_main_thread() } {
        return;
    }
    autoreleasepool(|_| unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        bring_to_front(app);
        let alert: *mut AnyObject = msg_send![class!(NSAlert), new];
        let _: () = msg_send![alert, setMessageText: ns("lan-remote")];
        let _: () = msg_send![alert, setInformativeText: ns(msg)];
        float(alert);
        let _: isize = msg_send![alert, runModal];
        let _: () = msg_send![alert, release];
    })
}

/// What the person chose in the "Share this Mac" window.
pub enum PinChoice {
    Pin(String),
    /// "Connect to another computer..." instead.
    Connect,
    Quit,
}

/// The Share this Mac windows' buttons, shown left to right as Start
/// sharing, Connect to another computer..., Quit. An alert lays its buttons
/// out right to left in the order they're added, and makes the first one
/// the Return button; so they're added in reverse, and Return and Escape
/// are moved to Start sharing and Quit.
unsafe fn share_buttons(alert: *mut AnyObject) {
    let quit: *mut AnyObject = msg_send![alert, addButtonWithTitle: ns("Quit")];
    let _: *mut AnyObject =
        msg_send![alert, addButtonWithTitle: ns("Connect to another computer\u{2026}")];
    let start: *mut AnyObject = msg_send![alert, addButtonWithTitle: ns("Start sharing")];
    let _: () = msg_send![quit, setKeyEquivalent: ns("\u{1b}")];
    let _: () = msg_send![start, setKeyEquivalent: ns("\r")];
}

/// `runModal` results for `share_buttons` (Quit is 1000).
const CONNECT: isize = 1001;
const START: isize = 1002;

/// Asks for the session PIN in a small window. With a PIN remembered from
/// before (`saved`), it shows that one masked: an empty box keeps it
/// (`Pin` comes back empty), anything typed replaces it.
pub fn ask_pin(error: Option<&str>, saved: Option<&str>) -> PinChoice {
    autoreleasepool(|_| unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        bring_to_front(app);
        let alert: *mut AnyObject = msg_send![class!(NSAlert), new];
        let _: () = msg_send![alert, setMessageText: ns("Share this Mac")];
        let menu_note = "After you click Start sharing, lan-remote runs from its item in the \
            menu bar (top right): click it to see who is connected, disconnect, or quit.";
        let intro = match saved {
            Some(pin) => format!(
                "PIN: {}  (the one you chose before)\n\n\
                 Click Start sharing to keep it, or type a new PIN below to change it. \
                 The person connecting types it, and you'll be asked before anyone \
                 connects.\n\n{menu_note}",
                crate::secrets::masked(pin)
            ),
            None => format!(
                "Choose a password (PIN) for sharing; 6 or more characters is safer. \
                 lan-remote remembers it in your Keychain for next time. The person \
                 connecting types it, and you'll be asked before anyone connects.\n\n\
                 {menu_note}"
            ),
        };
        let text = match error {
            Some(e) => format!("{e}\n\n{intro}"),
            None => intro,
        };
        let text = format!("{text}\n\n{}", lanr_proto::about_line());
        let _: () = msg_send![alert, setInformativeText: ns(&text)];
        share_buttons(alert);
        let field: *mut AnyObject = msg_send![class!(NSSecureTextField), alloc];
        let field: *mut AnyObject =
            msg_send![field, initWithFrame: Rect { x: 0.0, y: 0.0, w: 240.0, h: 24.0 }];
        if saved.is_some() {
            let _: () = msg_send![field, setPlaceholderString: ns("New PIN (optional)")];
        }
        let _: () = msg_send![alert, setAccessoryView: field];
        let window: *mut AnyObject = msg_send![alert, window];
        let _: () = msg_send![window, setInitialFirstResponder: field];
        float(alert);
        let resp: isize = msg_send![alert, runModal];
        let choice = match resp {
            START => {
                let s: *mut AnyObject = msg_send![field, stringValue];
                let p: *const c_char = if s.is_null() {
                    std::ptr::null()
                } else {
                    msg_send![s, UTF8String]
                };
                PinChoice::Pin(if p.is_null() {
                    String::new()
                } else {
                    CStr::from_ptr(p).to_string_lossy().trim().to_string()
                })
            }
            CONNECT => PinChoice::Connect,
            _ => PinChoice::Quit,
        };
        let _: () = msg_send![field, release];
        let _: () = msg_send![alert, release];
        choice
    })
}

/// Starts a fresh copy of this app with `args` (it must run as a .app).
/// Switching between viewing and sharing goes through a new process: once
/// one mode's windows have run, macOS won't reliably show the other's.
/// Returns false if it could not be started.
pub fn relaunch(args: &[&str]) -> bool {
    relaunch_with(args, &[])
}

/// Like `relaunch`, also handing the new copy environment variables (used
/// for the PIN, which must not show on a command line).
pub fn relaunch_with(args: &[&str], env: &[(&str, &str)]) -> bool {
    autoreleasepool(|_| unsafe {
        let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
        let path: *mut AnyObject = msg_send![bundle, bundlePath];
        let url: *mut AnyObject = msg_send![bundle, bundleURL];
        if path.is_null() || url.is_null() {
            return false;
        }
        let is_app: bool = msg_send![path, hasSuffix: ns(".app")];
        if !is_app {
            return false;
        }
        let items: Vec<*mut AnyObject> = args.iter().map(|a| ns(a)).collect();
        let array: *mut AnyObject =
            msg_send![class!(NSArray), arrayWithObjects: items.as_ptr(), count: items.len()];
        let config: *mut AnyObject = msg_send![class!(NSWorkspaceOpenConfiguration), configuration];
        let _: () = msg_send![config, setCreatesNewApplicationInstance: true];
        let _: () = msg_send![config, setArguments: array];
        let _: () = msg_send![config, setActivates: true];
        if !env.is_empty() {
            let keys: Vec<*mut AnyObject> = env.iter().map(|(k, _)| ns(k)).collect();
            let values: Vec<*mut AnyObject> = env.iter().map(|(_, v)| ns(v)).collect();
            let dict: *mut AnyObject = msg_send![class!(NSDictionary),
                dictionaryWithObjects: values.as_ptr(),
                forKeys: keys.as_ptr(),
                count: env.len()];
            let _: () = msg_send![config, setEnvironment: dict];
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let done = block2::RcBlock::new(move |_app: *mut AnyObject, err: *mut AnyObject| {
            let _ = tx.send(err.is_null());
        });
        let ws: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        let _: () = msg_send![ws, openApplicationAtURL: url,
            configuration: config,
            completionHandler: &*done];
        rx.recv_timeout(std::time::Duration::from_secs(15))
            .unwrap_or(false)
    })
}

/// Runs the indicator and menu-bar item on the main thread; never returns.
/// `waiting` is the status shown while nobody is connected.
pub fn run(waiting: String) -> ! {
    autoreleasepool(|_| unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        // Finish launching before switching to a menu-bar app and adding the
        // status item: started from the app's start window, launching isn't
        // finished yet, and the item's menu would open invisibly.
        let _: () = msg_send![app, finishLaunching];
        let _: bool = msg_send![app, setActivationPolicy: 1isize]; // accessory: no Dock icon
                                                                   // Never left hidden by the start window: a hidden app's menus and
                                                                   // session bar would not show.
        let _: () = msg_send![app, unhide: std::ptr::null_mut::<AnyObject>()];

        let frame = Rect {
            x: 0.0,
            y: 0.0,
            w: WIDTH,
            h: HEIGHT,
        };
        let panel: *mut AnyObject = msg_send![class!(NSPanel), alloc];
        let style: usize = 1 << 7; // borderless + non-activating
        let panel: *mut AnyObject = msg_send![panel,
            initWithContentRect: frame,
            styleMask: style,
            backing: 2usize,
            defer: false];
        let _: () = msg_send![panel, setFloatingPanel: true]; // sets level 3: first
        let _: () = msg_send![panel, setLevel: 25isize]; // status-bar level
        let _: () = msg_send![panel, setCanHide: false];
        let _: () = msg_send![panel, setCollectionBehavior: (1usize | 16 | 256)];
        let _: () = msg_send![panel, setHidesOnDeactivate: false];
        let _: () = msg_send![panel, setSharingType: 0usize];
        let red: *mut AnyObject = msg_send![class!(NSColor),
            colorWithSRGBRed: 0.78f64, green: 0.13f64, blue: 0.13f64, alpha: 1.0f64];
        let _: () = msg_send![panel, setBackgroundColor: red];

        let target = Target::new();
        let content: *mut AnyObject = msg_send![panel, contentView];
        let label: *mut AnyObject = msg_send![class!(NSTextField), labelWithString: ns("")];
        let white: *mut AnyObject = msg_send![class!(NSColor), whiteColor];
        let _: () = msg_send![label, setTextColor: white];
        let font: *mut AnyObject = msg_send![class!(NSFont), boldSystemFontOfSize: 13.0f64];
        let _: () = msg_send![label, setFont: font];
        let _: () = msg_send![label, setFrame: Rect { x: 12.0, y: 8.0, w: WIDTH - 120.0, h: 18.0 }];
        let _: () = msg_send![content, addSubview: label];
        let button: *mut AnyObject = msg_send![class!(NSButton),
            buttonWithTitle: ns("Disconnect"),
            target: &*target,
            action: sel!(disconnect:)];
        let _: () =
            msg_send![button, setFrame: Rect { x: WIDTH - 104.0, y: 3.0, w: 96.0, h: 28.0 }];
        let _: () = msg_send![content, addSubview: button];

        // Menu-bar item.
        let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
        let item: *mut AnyObject = msg_send![bar, statusItemWithLength: -1.0f64];
        let _: *mut AnyObject = msg_send![item, retain];
        let status_button: *mut AnyObject = msg_send![item, button];
        // A fixed width, as wide as the widest title: a title change (as a
        // session ends) then doesn't resize and move the menu-bar item's
        // window. a test Mac crashed in AppKit handling exactly that move while
        // the screen was locking or unlocking.
        let _: () = msg_send![status_button, setTitle: ns("lan-remote \u{25CF} \u{26A0}")];
        let fit: Size = msg_send![status_button, fittingSize];
        if fit.w > 0.0 {
            let _: () = msg_send![item, setLength: fit.w + 4.0];
        }
        let _: () = msg_send![status_button, setTitle: ns("lan-remote")];
        let menu: *mut AnyObject = msg_send![class!(NSMenu), new];
        let _: () = msg_send![menu, setAutoenablesItems: false];
        let status_line = menu_item(&waiting, None, &target);
        let disconnect_item = menu_item("Disconnect session", Some(sel!(disconnect:)), &target);
        let input_item = menu_item(
            "\u{26A0} Mouse and keyboard blocked: allow Accessibility, then reopen",
            Some(sel!(openAccessibility:)),
            &target,
        );
        let screen_item = menu_item(
            "\u{26A0} Other windows hidden: allow Screen Recording, then reopen",
            Some(sel!(openScreenRecording:)),
            &target,
        );
        let connect_item = menu_item(
            "Stop sharing and connect to another computer\u{2026}",
            Some(sel!(connectOther:)),
            &target,
        );
        let quit_item = menu_item("Quit lan-remote", Some(sel!(quit:)), &target);
        let sep: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
        let version_item = menu_item(&lanr_proto::about_line(), None, &target);
        let _: () = msg_send![menu, addItem: version_item];
        let top_sep: *mut AnyObject = msg_send![class!(NSMenuItem), separatorItem];
        let _: () = msg_send![menu, addItem: top_sep];
        let _: () = msg_send![menu, addItem: status_line];
        let _: () = msg_send![menu, addItem: screen_item];
        let _: () = msg_send![menu, addItem: input_item];
        let _: () = msg_send![menu, addItem: disconnect_item];
        let _: () = msg_send![menu, addItem: sep];
        let _: () = msg_send![menu, addItem: connect_item];
        let _: () = msg_send![menu, addItem: quit_item];
        let _: () = msg_send![item, setMenu: menu];

        UI.with(|ui| {
            *ui.borrow_mut() = Some(Ui {
                panel,
                label,
                status_button,
                status_line,
                menu,
                disconnect_item,
                input_item,
                screen_item,
                perms_ok: None,
                waiting,
                shown: None,
                bar_missing: None,
            })
        });
        update();
        // Common modes: keeps ticking while the menu is open, so a pending
        // "Allow?" question is never held up by it.
        let timer: *mut AnyObject = msg_send![class!(NSTimer),
            timerWithTimeInterval: 0.25f64,
            target: &*target,
            selector: sel!(tick:),
            userInfo: std::ptr::null_mut::<AnyObject>(),
            repeats: true];
        let run_loop: *mut AnyObject = msg_send![class!(NSRunLoop), currentRunLoop];
        let _: () = msg_send![run_loop, addTimer: timer, forMode: ns("kCFRunLoopCommonModes")];
        std::mem::forget(target); // lives for the whole process
        let _: () = msg_send![app, run];
    });
    std::process::exit(0)
}
