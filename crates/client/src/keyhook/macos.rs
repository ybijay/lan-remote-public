//! macOS: a session-level `CGEventTap` on the main run loop. Needs the
//! Accessibility permission for the app running the client (e.g. Terminal).

use super::{focused, is_pressed, on_key};
use lanr_proto::keymap::{hid, mac_keycode_to_hid};
use std::ffi::c_void;

type Ref = *mut c_void;
type TapCallback = extern "C" fn(proxy: Ref, ty: u32, event: Ref, user: *mut c_void) -> Ref;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: u64,
        callback: TapCallback,
        user: *mut c_void,
    ) -> Ref;
    fn CGEventTapEnable(tap: Ref, enable: bool);
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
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
    fn CFRelease(cf: Ref);
}

/// Call at start-up, before connecting: if Accessibility isn't allowed yet,
/// has macOS show its prompt now rather than in the middle of a session.
/// Without it the viewer still works; only Cmd+Tab-style shortcuts stay on
/// this Mac.
pub fn request_permission() {
    unsafe {
        if AXIsProcessTrusted() {
            return;
        }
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

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFMachPortCreateRunLoopSource(alloc: Ref, port: Ref, order: isize) -> Ref;
    fn CFRunLoopGetMain() -> Ref;
    fn CFRunLoopAddSource(rl: Ref, source: Ref, mode: Ref);
    static kCFRunLoopCommonModes: Ref;
}

const SESSION_TAP: u32 = 1;
const HEAD_INSERT: u32 = 0;
const DEFAULT_TAP: u32 = 0;
const KEY_DOWN: u32 = 10;
const KEY_UP: u32 = 11;
const FLAGS_CHANGED: u32 = 12;
const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const TAP_DISABLED_BY_USER: u32 = 0xFFFF_FFFF;
const FIELD_KEYCODE: u32 = 9;

static mut TAP: Ref = std::ptr::null_mut();

pub fn install(_window: &winit::window::Window) -> bool {
    unsafe {
        // Asking happens at start-up (`request_permission`); creating the
        // tap without permission would bring the prompt up mid-session.
        if !AXIsProcessTrusted() {
            return false;
        }
        let mask = (1u64 << KEY_DOWN) | (1u64 << KEY_UP) | (1u64 << FLAGS_CHANGED);
        let tap = CGEventTapCreate(
            SESSION_TAP,
            HEAD_INSERT,
            DEFAULT_TAP,
            mask,
            callback,
            std::ptr::null_mut(),
        );
        if tap.is_null() {
            return false; // no Accessibility permission
        }
        let src = CFMachPortCreateRunLoopSource(std::ptr::null_mut(), tap, 0);
        if src.is_null() {
            return false;
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), src, kCFRunLoopCommonModes);
        CGEventTapEnable(tap, true);
        TAP = tap;
        true
    }
}

extern "C" fn callback(_proxy: Ref, ty: u32, event: Ref, _user: *mut c_void) -> Ref {
    unsafe {
        if ty == TAP_DISABLED_BY_TIMEOUT || ty == TAP_DISABLED_BY_USER {
            // macOS switches slow taps off; switch it back on.
            if !TAP.is_null() {
                CGEventTapEnable(TAP, true);
            }
            return event;
        }
        if !focused() {
            return event;
        }
        let code = CGEventGetIntegerValueField(event, FIELD_KEYCODE) as u16;
        let Some(h) = mac_keycode_to_hid(code) else {
            return event;
        };
        let consumed = match ty {
            KEY_DOWN => on_key(h, true),
            KEY_UP => on_key(h, false),
            FLAGS_CHANGED if h == hid::CAPS_LOCK => {
                // Caps Lock reports toggles, not press/release: send a tap.
                on_key(h, true) && on_key(h, false)
            }
            // A modifier changed: it's a release if we have it down already.
            FLAGS_CHANGED => on_key(h, !is_pressed(h)),
            _ => false,
        };
        if consumed {
            std::ptr::null_mut()
        } else {
            event
        }
    }
}
