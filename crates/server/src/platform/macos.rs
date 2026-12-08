//! macOS backend: CoreGraphics screen capture and `CGEventPost` injection.
//!
//! Needs two one-time user permissions (no admin): **Screen Recording** for
//! capture and **Accessibility** for mouse/keyboard. macOS asks on first use;
//! both live in System Settings → Privacy & Security.

use crate::{Capturer, Injector, Screen};
use lanr_proto::clip::ClipSync;
use lanr_proto::keymap::hid_to_mac_keycode;
use lanr_proto::Button;
use std::ffi::c_void;
use std::io;
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

type Ref = *mut c_void;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGMainDisplayID() -> u32;
    fn CGGetActiveDisplayList(max: u32, ids: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGDisplayCreateImage(display: u32) -> Ref;
    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGImageGetBytesPerRow(image: Ref) -> usize;
    fn CGImageGetBitsPerPixel(image: Ref) -> usize;
    fn CGImageGetDataProvider(image: Ref) -> Ref;
    fn CGDataProviderCopyData(provider: Ref) -> Ref;
    fn CGImageRelease(image: Ref);
    fn CGDisplayCopyDisplayMode(display: u32) -> Ref;
    fn CGDisplayModeGetPixelWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: Ref) -> usize;
    fn CGDisplayModeRelease(mode: Ref);
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;

    fn CGEventCreateMouseEvent(source: Ref, ty: u32, pos: CGPoint, button: u32) -> Ref;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Ref;
    fn CGEventCreateScrollWheelEvent2(
        source: Ref,
        units: u32,
        count: u32,
        w1: i32,
        w2: i32,
        w3: i32,
    ) -> Ref;
    fn CGEventSetIntegerValueField(event: Ref, field: u32, value: i64);
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventPost(tap: u32, event: Ref);
    fn CGEventCreate(source: Ref) -> Ref;
    fn CGEventGetLocation(event: Ref) -> CGPoint;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFDataGetLength(data: Ref) -> isize;
    fn CFRelease(cf: Ref);
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Ref) -> bool;
    static kAXTrustedCheckOptionPrompt: Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: Ref;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        n: isize,
        key_cb: *const c_void,
        value_cb: *const c_void,
    ) -> Ref;
}

/// True if macOS lets this app see other apps' windows (Screen Recording).
/// Without it, capture shows only the wallpaper and the menu bar.
pub fn capture_allowed() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// True if macOS lets this app move the mouse and type (Accessibility).
pub fn input_allowed() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Asks macOS to show its "allow Accessibility" prompt for this app.
fn prompt_for_input() {
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let d = CFDictionaryCreate(
            std::ptr::null_mut(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        );
        if !d.is_null() {
            AXIsProcessTrustedWithOptions(d);
            CFRelease(d);
        }
    }
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: *const c_void,
        level: u32,
        name: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
    fn IOPMAssertionDeclareUserActivity(name: *const c_void, kind: u32, id: *mut u32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        s: *const std::ffi::c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFBooleanGetValue(b: *const c_void) -> bool;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFBooleanGetTypeID() -> usize;
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *const c_void;
}

fn cfstr(s: &std::ffi::CStr) -> *const c_void {
    unsafe { CFStringCreateWithCString(std::ptr::null(), s.as_ptr(), 0x0800_0100) }
}

/// Holds a power assertion until dropped.
struct Assertion(u32);

impl Drop for Assertion {
    fn drop(&mut self) {
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

/// True while the login window's lock screen is up.
pub fn screen_locked() -> bool {
    unsafe {
        let d = CGSessionCopyCurrentDictionary();
        if d.is_null() {
            return false; // no GUI session: nothing to show anyway
        }
        let key = cfstr(c"CGSSessionScreenIsLocked");
        let v = CFDictionaryGetValue(d, key);
        let locked = !v.is_null() && CFGetTypeID(v) == CFBooleanGetTypeID() && CFBooleanGetValue(v);
        CFRelease(key as Ref);
        CFRelease(d as Ref);
        locked
    }
}

/// Keeps the display on while a viewer is connected, so the idle timer
/// doesn't lock the screen under them.
fn display_on() -> Option<Assertion> {
    let mut id = 0u32;
    unsafe {
        let kind = cfstr(c"PreventUserIdleDisplaySleep");
        let name = cfstr(c"lan-remote viewer connected");
        let r = IOPMAssertionCreateWithName(kind, 255, name, &mut id);
        CFRelease(kind as Ref);
        CFRelease(name as Ref);
        (r == 0).then_some(Assertion(id))
    }
}

/// Turns a sleeping display back on, as a key press at the Mac would. A
/// sleeping display isn't in CoreGraphics' active list, so there is nothing
/// to capture until it wakes.
fn wake_display() -> Option<Assertion> {
    const USER_ACTIVE_LOCAL: u32 = 0;
    let mut id = 0u32;
    unsafe {
        let name = cfstr(c"lan-remote viewer connecting");
        let r = IOPMAssertionDeclareUserActivity(name, USER_ACTIVE_LOCAL, &mut id);
        CFRelease(name as Ref);
        (r == 0).then_some(Assertion(id))
    }
}

/// Stops idle system sleep while the server runs, like Screen Sharing does,
/// so a locked Mac stays reachable. The display may still sleep. The
/// assertion is released automatically when the process exits.
fn keep_awake() {
    const UTF8: u32 = 0x0800_0100;
    const ON: u32 = 255;
    unsafe {
        let kind = CFStringCreateWithCString(
            std::ptr::null(),
            c"PreventUserIdleSystemSleep".as_ptr(),
            UTF8,
        );
        let name = CFStringCreateWithCString(
            std::ptr::null(),
            c"lan-remote server is sharing this screen".as_ptr(),
            UTF8,
        );
        let mut id = 0u32;
        if IOPMAssertionCreateWithName(kind, ON, name, &mut id) != 0 {
            eprintln!(
                "warning: could not keep this Mac awake; it may sleep and drop off the network"
            );
        }
    }
}

/// Active displays as (CoreGraphics id, info). `x`/`y` are the display's
/// origin in points (the global desktop space); width/height are pixels.
pub fn list_displays() -> Vec<(u32, lanr_proto::DisplayInfo)> {
    let mut ids = [0u32; 16];
    let mut n = 0u32;
    unsafe {
        if CGGetActiveDisplayList(16, ids.as_mut_ptr(), &mut n) != 0 {
            return Vec::new();
        }
        let main = CGMainDisplayID();
        ids[..n as usize]
            .iter()
            .map(|&id| {
                let b = CGDisplayBounds(id);
                let (pw, ph) =
                    pixel_size(id).unwrap_or((b.size.width as usize, b.size.height as usize));
                (
                    id,
                    lanr_proto::DisplayInfo {
                        x: b.origin.x as i32,
                        y: b.origin.y as i32,
                        width: pw.min(u16::MAX as usize) as u16,
                        height: ph.min(u16::MAX as usize) as u16,
                        primary: id == main,
                    },
                )
            })
            .collect()
    }
}

/// The CoreGraphics id of the display described by `d` (main display if gone).
pub fn display_id(d: &lanr_proto::DisplayInfo) -> u32 {
    list_displays()
        .into_iter()
        .find(|(_, i)| i.x == d.x && i.y == d.y)
        .map(|(id, _)| id)
        .unwrap_or_else(|| unsafe { CGMainDisplayID() })
}

fn pixel_size(id: u32) -> Option<(usize, usize)> {
    unsafe {
        let mode = CGDisplayCopyDisplayMode(id);
        if mode.is_null() {
            return None;
        }
        let r = (
            CGDisplayModeGetPixelWidth(mode),
            CGDisplayModeGetPixelHeight(mode),
        );
        CGDisplayModeRelease(mode);
        Some(r)
    }
}

/// Checks the two privacy permissions and asks macOS to prompt for any missing.
pub fn init_process() {
    keep_awake();
    unsafe {
        if !CGPreflightScreenCaptureAccess() {
            eprintln!(
                "Screen Recording permission is needed. Allow this program (or the Terminal \
                 running it) in System Settings → Privacy & Security → Screen Recording, then restart it."
            );
            CGRequestScreenCaptureAccess();
        }
        if !AXIsProcessTrusted() {
            eprintln!(
                "Accessibility permission is needed for mouse and keyboard control. Allow this \
                 program (or the Terminal running it) in System Settings → Privacy & Security → Accessibility."
            );
            prompt_for_input();
        }
    }
}

/// Captures the main display with `CGDisplayCreateImage`, in physical pixels.
pub struct CgCapturer {
    cursor: super::mac_cursor::MacCursor,
    display: u32,
    buf: Vec<u8>,
    w: usize,
    h: usize,
}

impl CgCapturer {
    pub fn new(display: u32) -> io::Result<Self> {
        let mut c = CgCapturer {
            cursor: Default::default(),
            display,
            buf: Vec::new(),
            w: 0,
            h: 0,
        };
        if !c.grab() {
            return Err(io::Error::other(
                "could not capture the screen; check the Screen Recording permission",
            ));
        }
        Ok(c)
    }

    /// Copies the current screen into `buf`. Returns false if capture failed.
    fn grab(&mut self) -> bool {
        unsafe {
            let img = CGDisplayCreateImage(self.display);
            if img.is_null() {
                return false;
            }
            let ok = (|| {
                if CGImageGetBitsPerPixel(img) != 32 {
                    return false;
                }
                let (w, h, bpr) = (
                    CGImageGetWidth(img),
                    CGImageGetHeight(img),
                    CGImageGetBytesPerRow(img),
                );
                let data = CGDataProviderCopyData(CGImageGetDataProvider(img));
                if data.is_null() {
                    return false;
                }
                let len = CFDataGetLength(data) as usize;
                if w == 0
                    || h == 0
                    || w > u16::MAX as usize
                    || h > u16::MAX as usize
                    || len < bpr * (h - 1) + w * 4
                {
                    CFRelease(data);
                    return false;
                }
                let src = std::slice::from_raw_parts(CFDataGetBytePtr(data), len);
                // Screen images are 32-bit little-endian, alpha first: bytes are B, G, R, A.
                self.buf.resize(w * h * 4, 0);
                for y in 0..h {
                    self.buf[y * w * 4..][..w * 4].copy_from_slice(&src[y * bpr..][..w * 4]);
                }
                self.w = w;
                self.h = h;
                CFRelease(data);
                true
            })();
            CGImageRelease(img);
            ok
        }
    }
}

impl Capturer for CgCapturer {
    fn cursor(&mut self) -> Option<crate::CursorImage> {
        self.cursor.poll()
    }

    fn capture(&mut self) -> io::Result<Screen<'_>> {
        // On failure (e.g. display asleep) keep the last image.
        let changed = self.grab();
        Ok(Screen {
            width: self.w as u16,
            height: self.h as u16,
            stride: self.w * 4,
            bgra: &self.buf,
            changed,
        })
    }
}

// CGEvent constants.
const TAP_HID: u32 = 0;
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const MOVED: u32 = 5;
const LEFT_DRAGGED: u32 = 6;
const RIGHT_DRAGGED: u32 = 7;
const OTHER_DOWN: u32 = 25;
const OTHER_UP: u32 = 26;
const OTHER_DRAGGED: u32 = 27;
const FIELD_CLICK_STATE: u32 = 1;
const SCROLL_UNIT_PIXEL: u32 = 0;

const FLAG_CAPS: u64 = 0x0001_0000;
const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CTRL: u64 = 0x0004_0000;
const FLAG_ALT: u64 = 0x0008_0000;
const FLAG_CMD: u64 = 0x0010_0000;

/// Injects input with `CGEventPost` and syncs the clipboard.
pub struct MacInjector {
    /// Used on the session thread, which has no autorelease pool of its
    /// own: every call (and the drop) runs inside one, so AppKit objects
    /// the clipboard autoreleases are freed right away, not when the thread
    /// exits at session end (a test Mac crashed then).
    clip: std::mem::ManuallyDrop<ClipSync>,
    pos: CGPoint,
    /// Buttons currently held, as CG button numbers.
    held: Vec<u32>,
    /// Modifier keys currently held (HID usages), to set event flags.
    mods: Vec<u16>,
    caps: bool,
    last_click: Option<(Instant, u32, CGPoint)>,
    clicks: i64,
    /// (x scale, y scale, display origin), refreshed every 2 s.
    scale: Option<(Instant, f64, f64, CGPoint)>,
    display: u32,
    /// Whether `pos` was set by the viewer (else it is just the default).
    placed: bool,
}

impl MacInjector {
    pub fn new() -> Self {
        MacInjector {
            clip: std::mem::ManuallyDrop::new(objc2::rc::autoreleasepool(|_| ClipSync::new())),
            pos: CGPoint::default(),
            held: Vec::new(),
            mods: Vec::new(),
            caps: false,
            last_click: None,
            clicks: 1,
            scale: None,
            display: unsafe { CGMainDisplayID() },
            placed: false,
        }
    }

    fn points_per_pixel(&mut self) -> (f64, f64, CGPoint) {
        if let Some((t, sx, sy, o)) = self.scale {
            if t.elapsed() < Duration::from_secs(2) {
                return (sx, sy, o);
            }
        }
        let (sx, sy, o) = unsafe {
            let d = self.display;
            let b = CGDisplayBounds(d);
            let mode = CGDisplayCopyDisplayMode(d);
            let (pw, ph) = if mode.is_null() {
                (b.size.width, b.size.height)
            } else {
                let r = (
                    CGDisplayModeGetPixelWidth(mode) as f64,
                    CGDisplayModeGetPixelHeight(mode) as f64,
                );
                CGDisplayModeRelease(mode);
                r
            };
            let sx = if pw > 0.0 { b.size.width / pw } else { 1.0 };
            let sy = if ph > 0.0 { b.size.height / ph } else { 1.0 };
            (sx, sy, b.origin)
        };
        self.scale = Some((Instant::now(), sx, sy, o));
        (sx, sy, o)
    }

    fn flags(&self) -> u64 {
        let mut f = if self.caps { FLAG_CAPS } else { 0 };
        for &m in &self.mods {
            f |= match m {
                0xE0 | 0xE4 => FLAG_CTRL,
                0xE1 | 0xE5 => FLAG_SHIFT,
                0xE2 | 0xE6 => FLAG_ALT,
                0xE3 | 0xE7 => FLAG_CMD,
                _ => 0,
            };
        }
        f
    }

    fn post(&self, ev: Ref) {
        if ev.is_null() {
            return;
        }
        unsafe {
            CGEventSetFlags(ev, self.flags());
            CGEventPost(TAP_HID, ev);
            CFRelease(ev);
        }
    }

    fn mouse(&self, ty: u32, button: u32, clicks: Option<i64>) {
        unsafe {
            let ev = CGEventCreateMouseEvent(std::ptr::null_mut(), ty, self.pos, button);
            if let (false, Some(n)) = (ev.is_null(), clicks) {
                CGEventSetIntegerValueField(ev, FIELD_CLICK_STATE, n);
            }
            self.post(ev);
        }
    }
}

impl Default for MacInjector {
    fn default() -> Self {
        Self::new()
    }
}

impl Injector for MacInjector {
    fn pointer_move(&mut self, x: u16, y: u16) {
        // The wire uses physical pixels; CGEvents use points (half on Retina).
        let (sx, sy, origin) = self.points_per_pixel();
        self.pos = CGPoint {
            x: origin.x + x as f64 * sx,
            y: origin.y + y as f64 * sy,
        };
        self.placed = true;
        let ty = match self.held.first() {
            Some(0) => LEFT_DRAGGED,
            Some(1) => RIGHT_DRAGGED,
            Some(_) => OTHER_DRAGGED,
            None => MOVED,
        };
        let button = self.held.first().copied().unwrap_or(0);
        self.mouse(ty, button, None);
    }

    fn pointer_button(&mut self, button: Button, down: bool) {
        let b = match button {
            Button::Left => 0,
            Button::Right => 1,
            Button::Middle => 2,
            Button::Back => 3,
            Button::Forward => 4,
        };
        let ty = match (b, down) {
            (0, true) => LEFT_DOWN,
            (0, false) => LEFT_UP,
            (1, true) => RIGHT_DOWN,
            (1, false) => RIGHT_UP,
            (_, true) => OTHER_DOWN,
            (_, false) => OTHER_UP,
        };
        if down {
            // macOS only sees a double-click if we count clicks ourselves.
            let now = Instant::now();
            self.clicks = match self.last_click {
                Some((t, lb, p))
                    if lb == b
                        && now - t < Duration::from_millis(500)
                        && (p.x - self.pos.x).abs() < 5.0
                        && (p.y - self.pos.y).abs() < 5.0 =>
                {
                    self.clicks + 1
                }
                _ => 1,
            };
            self.last_click = Some((now, b, self.pos));
            if !self.held.contains(&b) {
                self.held.push(b);
            }
        } else {
            self.held.retain(|&h| h != b);
        }
        self.mouse(ty, b, Some(self.clicks));
    }

    fn wheel(&mut self, dx: i16, dy: i16) {
        // 120 units = one notch ≈ 40 pixels, a typical line scroll.
        let px = |v: i16| (v as i32 * 40) / 120;
        unsafe {
            let ev = CGEventCreateScrollWheelEvent2(
                std::ptr::null_mut(),
                SCROLL_UNIT_PIXEL,
                2,
                px(dy),
                px(dx),
                0,
            );
            self.post(ev);
        }
    }

    fn key(&mut self, hid_usage: u16, down: bool) {
        let Some(code) = hid_to_mac_keycode(hid_usage) else {
            return;
        };
        if (0xE0..=0xE7).contains(&hid_usage) {
            if down {
                if !self.mods.contains(&hid_usage) {
                    self.mods.push(hid_usage);
                }
            } else {
                self.mods.retain(|&m| m != hid_usage);
            }
        }
        if hid_usage == 0x39 && down {
            self.caps = !self.caps;
        }
        unsafe {
            let ev = CGEventCreateKeyboardEvent(std::ptr::null_mut(), code, down);
            self.post(ev);
        }
    }

    fn set_clipboard_text(&mut self, text: &str) {
        objc2::rc::autoreleasepool(|_| self.clip.set(text));
    }

    fn set_display(&mut self, d: lanr_proto::DisplayInfo) {
        self.display = display_id(&d);
        self.scale = None;
    }

    fn pointer_position(&mut self) -> Option<(u16, u16)> {
        let p = unsafe {
            let e = CGEventCreate(std::ptr::null_mut());
            if e.is_null() {
                return None;
            }
            let p = CGEventGetLocation(e);
            CFRelease(e);
            p
        };
        // Where the viewer put it: not moved here.
        if self.placed && (p.x - self.pos.x).abs() < 1.0 && (p.y - self.pos.y).abs() < 1.0 {
            return None;
        }
        let b = unsafe { CGDisplayBounds(self.display) };
        if p.x < b.origin.x
            || p.y < b.origin.y
            || p.x >= b.origin.x + b.size.width
            || p.y >= b.origin.y + b.size.height
        {
            return None;
        }
        let (sx, sy, o) = self.points_per_pixel();
        let x = ((p.x - o.x) / sx).clamp(0.0, u16::MAX as f64) as u16;
        let y = ((p.y - o.y) / sy).clamp(0.0, u16::MAX as f64) as u16;
        Some((x, y))
    }

    fn poll_clipboard_text(&mut self) -> Option<String> {
        objc2::rc::autoreleasepool(|_| self.clip.poll())
    }
}

impl Drop for MacInjector {
    fn drop(&mut self) {
        // SAFETY: `clip` is never used again after this.
        objc2::rc::autoreleasepool(|_| unsafe { std::mem::ManuallyDrop::drop(&mut self.clip) });
    }
}

/// macOS screens and input. `kind` is "image" to force CGDisplayCreateImage.
pub struct MacPlatform {
    pub kind: String,
}

impl crate::Platform for MacPlatform {
    fn displays(&self) -> Vec<lanr_proto::DisplayInfo> {
        list_displays().into_iter().map(|(_, d)| d).collect()
    }

    fn capturer(&self, d: &lanr_proto::DisplayInfo) -> io::Result<Box<dyn Capturer>> {
        let id = display_id(d);
        if self.kind != "image" {
            match super::macos_stream::StreamCapturer::new(id, 60) {
                Ok(c) => return Ok(Box::new(c)),
                Err(e) => eprintln!("fast capture unavailable ({e}); using CGDisplayCreateImage"),
            }
        }
        Ok(Box::new(CgCapturer::new(id)?))
    }

    fn injector(&self) -> Box<dyn Injector> {
        Box::new(MacInjector::new())
    }

    fn screen_locked(&self) -> bool {
        screen_locked()
    }

    fn keep_display_on(&self) -> Option<Box<dyn std::any::Any>> {
        display_on().map(|a| Box::new(a) as Box<dyn std::any::Any>)
    }

    fn wake_display(&self) -> Option<Box<dyn std::any::Any>> {
        wake_display().map(|a| Box::new(a) as Box<dyn std::any::Any>)
    }
}
