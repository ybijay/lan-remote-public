//! macOS start window: an `NSAlert` with text fields as its accessory view
//! and three buttons (OK, Quit, and the other mode).

use super::{Choice, Form};
use crate::recent::{fill_for, Entry};
use objc2::encode::{Encode, Encoding};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, NSObject};
use objc2::{class, define_class, msg_send, AllocAnyThread};
use std::cell::RefCell;
use std::ffi::{c_char, CStr, CString};

/// The open form's address dropdown state (one form at a time, on the
/// main thread).
struct Dropdown {
    recent: Vec<Entry>,
    name_box: *mut AnyObject,
    pin_box: *mut AnyObject,
    /// The name and PIN last filled in from the dropdown (see `fill_for`).
    auto: Option<(String, String)>,
}

thread_local! {
    static DROPDOWN: RefCell<Option<Dropdown>> = const { RefCell::new(None) };
}

/// The address now shown (picked from the list, or typed): fill in, or
/// clear, the Name and PIN boxes.
unsafe fn address_changed(text: &str) {
    DROPDOWN.with(|d| {
        let mut d = d.borrow_mut();
        let Some(d) = d.as_mut() else { return };
        let (name, pin) = (string_value(d.name_box), string_value(d.pin_box));
        if let Some((name, pin)) = fill_for(&d.recent, text, (&name, &pin), &mut d.auto) {
            let _: () = msg_send![d.name_box, setStringValue: ns(&name)];
            let _: () = msg_send![d.pin_box, setStringValue: ns(&pin)];
        }
    });
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; no Drop impl.
    #[unsafe(super(NSObject))]
    #[name = "LanRemoteConnectDropdown"]
    struct DropdownDelegate;

    impl DropdownDelegate {
        /// An entry was picked from the list (the box's text isn't updated
        /// yet, so go by the index).
        #[unsafe(method(comboBoxSelectionDidChange:))]
        fn selection_changed(&self, note: *mut AnyObject) {
            unsafe {
                let combo: *mut AnyObject = msg_send![note, object];
                let i: isize = msg_send![combo, indexOfSelectedItem];
                let address = DROPDOWN.with(|d| {
                    d.borrow()
                        .as_ref()
                        .and_then(|d| usize::try_from(i).ok().and_then(|i| d.recent.get(i)))
                        .map(Entry::label)
                });
                if let Some(a) = address {
                    address_changed(&a);
                }
            }
        }

        /// Typing in the box.
        #[unsafe(method(controlTextDidChange:))]
        fn text_changed(&self, note: *mut AnyObject) {
            unsafe {
                let combo: *mut AnyObject = msg_send![note, object];
                address_changed(&string_value(combo));
            }
        }
    }
);

impl DropdownDelegate {
    fn new() -> Retained<Self> {
        unsafe { msg_send![Self::alloc(), init] }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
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

const FIRST_BUTTON: isize = 1000;
/// Like the app's LSUIElement setting: windows and focus, but no Dock
/// icon. Never "regular": a regular copy that hands off to the viewer and
/// quits leaves a stale "running" entry in the Dock on macOS 27.
const ACTIVATION_ACCESSORY: isize = 1;

unsafe fn ns(s: &str) -> *mut AnyObject {
    let c = CString::new(s.replace('\0', "")).unwrap_or_default();
    msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()]
}

unsafe fn string_value(field: *mut AnyObject) -> String {
    let s: *mut AnyObject = msg_send![field, stringValue];
    if s.is_null() {
        return String::new();
    }
    let p: *const c_char = msg_send![s, UTF8String];
    if p.is_null() {
        return String::new();
    }
    CStr::from_ptr(p).to_string_lossy().trim().to_string()
}

/// Brings the app forward for a form. Never calls `finishLaunching` here:
/// winit creates the viewer window when AppKit reports the launch finished,
/// so finishing it early would leave the viewer with no window at all.
/// The forms float above other windows instead (see `form`).
unsafe fn bring_to_front() {
    let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
    let _: bool = msg_send![app, setActivationPolicy: ACTIVATION_ACCESSORY];
    let _: () = msg_send![app, activateIgnoringOtherApps: true];
}

unsafe fn new_alert(title: &str, info: &str) -> *mut AnyObject {
    let alert: *mut AnyObject = msg_send![class!(NSAlert), new];
    let _: () = msg_send![alert, setMessageText: ns(title)];
    let _: () = msg_send![alert, setInformativeText: ns(info)];
    alert
}

pub fn show_error(msg: &str) {
    autoreleasepool(|_| unsafe {
        bring_to_front();
        let alert = new_alert("lan-remote", msg);
        let _: isize = msg_send![alert, runModal];
        let _: () = msg_send![alert, release];
    })
}

unsafe fn field(class: &objc2::runtime::AnyClass, r: Rect) -> *mut AnyObject {
    let f: *mut AnyObject = msg_send![class, alloc];
    msg_send![f, initWithFrame: r]
}

pub fn form(form: &Form) -> Choice<Vec<String>> {
    let _ = form.window_title; // an alert has no title bar
    autoreleasepool(|_| unsafe {
        bring_to_front();
        // An alert has no title bar, so the version goes under the text.
        let info = format!(
            "{}\n\n{}",
            form.error.unwrap_or(form.intro),
            lanr_proto::about_line()
        );
        let alert = new_alert(form.heading, &info);
        let _: *mut AnyObject = msg_send![alert, addButtonWithTitle: ns(form.ok)];
        let _: *mut AnyObject = msg_send![alert, addButtonWithTitle: ns("Quit")];
        let _: *mut AnyObject = msg_send![alert, addButtonWithTitle: ns(form.switch)];

        let w = 300.0;
        let h = 56.0 * form.fields.len() as f64;
        let view = field(
            class!(NSView),
            Rect {
                x: 0.0,
                y: 0.0,
                w,
                h,
            },
        );
        let delegate = DropdownDelegate::new();
        let mut boxes = Vec::new();
        for (i, f) in form.fields.iter().enumerate() {
            // AppKit counts y from the bottom.
            let top = h - 56.0 * i as f64;
            let l: *mut AnyObject = msg_send![class!(NSTextField), labelWithString: ns(f.label)];
            let _: () = msg_send![l, setFrame: Rect { x: 0.0, y: top - 20.0, w, h: 18.0 }];
            let _: () = msg_send![view, addSubview: l];
            let dropdown = i == 0 && !form.recent.is_empty();
            let cls = if dropdown {
                class!(NSComboBox)
            } else if f.secret {
                class!(NSSecureTextField)
            } else {
                class!(NSTextField)
            };
            let b = field(
                cls,
                Rect {
                    x: 0.0,
                    y: top - 48.0,
                    w,
                    h: 24.0,
                },
            );
            if dropdown {
                for e in form.recent {
                    let _: () = msg_send![b, addItemWithObjectValue: ns(&e.label())];
                }
                let _: () = msg_send![b, setNumberOfVisibleItems: 8isize];
                let _: () = msg_send![b, setDelegate: &*delegate];
            }
            let _: () = msg_send![b, setStringValue: ns(f.value)];
            let _: () = msg_send![view, addSubview: b];
            boxes.push(b);
        }
        if let ([address, name, pin], false) = (form.fields, form.recent.is_empty()) {
            let mut auto = None;
            fill_for(
                form.recent,
                address.value,
                (name.value, pin.value),
                &mut auto,
            );
            DROPDOWN.with(|d| {
                *d.borrow_mut() = Some(Dropdown {
                    recent: form.recent.to_vec(),
                    name_box: boxes[1],
                    pin_box: boxes[2],
                    auto,
                })
            });
        }
        for (i, b) in boxes.iter().enumerate() {
            let next = boxes[(i + 1) % boxes.len()];
            let _: () = msg_send![*b, setNextKeyView: next];
        }
        let _: () = msg_send![alert, setAccessoryView: view];

        let window: *mut AnyObject = msg_send![alert, window];
        let first = boxes[form.focus.min(boxes.len() - 1)];
        let _: () = msg_send![window, setInitialFirstResponder: first];
        let _: () = msg_send![window, setLevel: 3isize]; // above other apps' windows

        let resp: isize = msg_send![alert, runModal];
        let out = match resp {
            FIRST_BUTTON => Choice::Go(boxes.iter().map(|b| string_value(*b)).collect()),
            r if r == FIRST_BUTTON + 2 => Choice::Switch,
            _ => Choice::Quit,
        };
        DROPDOWN.with(|d| *d.borrow_mut() = None);
        for b in boxes {
            let _: () = msg_send![b, setDelegate: std::ptr::null_mut::<AnyObject>()];
            let _: () = msg_send![b, release];
        }
        drop(delegate);
        let _: () = msg_send![view, release];
        let _: () = msg_send![alert, release];
        out
    })
}
