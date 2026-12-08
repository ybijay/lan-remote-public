//! Reads the macOS pointer's current shape via `NSCursor.currentSystemCursor`.
//!
//! AppKit isn't thread-safe: called from a session thread, this crashed
//! (SIGSEGV inside `currentSystemCursor`) when a session started over the
//! lock screen. So the read runs on the main thread, which runs the app.

use crate::CursorImage;
use objc2::encode::{Encode, Encoding, RefEncode};
use objc2::rc::autoreleasepool;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use std::ffi::c_void;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const POLL_EVERY: Duration = Duration::from_millis(50);
/// How long to wait for the main thread; after a miss, wait this long before trying again.
const MAIN_WAIT: Duration = Duration::from_millis(100);
const AFTER_MISS: Duration = Duration::from_secs(2);

extern "C" {
    static _dispatch_main_q: c_void; // dispatch_get_main_queue()
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
    fn pthread_main_np() -> i32;
}

type Job = Box<dyn FnOnce() + Send>;

extern "C" fn run_job(ctx: *mut c_void) {
    let job = unsafe { Box::from_raw(ctx as *mut Job) };
    // Never unwind into the dispatch queue.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
}

/// Runs `f` on the main thread and waits up to `wait` for its result.
/// `None` if the main thread didn't get to it in time (it still runs later).
fn on_main<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, wait: Duration) -> Option<T> {
    if unsafe { pthread_main_np() } != 0 {
        return Some(f());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let job: Box<Job> = Box::new(Box::new(move || {
        let _ = tx.send(f());
    }));
    unsafe {
        dispatch_async_f(
            std::ptr::addr_of!(_dispatch_main_q),
            Box::into_raw(job).cast(),
            run_job,
        );
    }
    rx.recv_timeout(wait).ok()
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pt {
    x: f64,
    y: f64,
}
unsafe impl Encode for Pt {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Sz {
    w: f64,
    h: f64,
}
unsafe impl Encode for Sz {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    origin: Pt,
    size: Sz,
}
unsafe impl Encode for Rect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[Pt::ENCODING, Sz::ENCODING]);
}
unsafe impl RefEncode for Rect {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
}

#[repr(C)]
struct CGImage {
    _p: [u8; 0],
}
unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGImageGetWidth(image: *mut c_void) -> usize;
    fn CGImageGetHeight(image: *mut c_void) -> usize;
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGColorSpaceRelease(cs: *mut c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        bitmap_info: u32,
    ) -> *mut c_void;
    fn CGContextDrawImage(ctx: *mut c_void, rect: Rect, image: *const CGImage);
    fn CGContextRelease(ctx: *mut c_void);
}

const ALPHA_PREMULTIPLIED_LAST: u32 = 1;
const BYTE_ORDER_32_BIG: u32 = 4 << 12;

#[derive(Default)]
pub struct MacCursor {
    last: Option<CursorImage>,
    next: Option<Instant>,
}

impl MacCursor {
    pub fn poll(&mut self) -> Option<CursorImage> {
        let now = Instant::now();
        if self.next.is_some_and(|n| now < n) {
            return None;
        }
        self.next = Some(now + POLL_EVERY);
        let Some(img) = on_main(|| autoreleasepool(|_| unsafe { read_cursor() }), MAIN_WAIT) else {
            // The main thread is busy (or not running AppKit): back off.
            self.next = Some(Instant::now() + AFTER_MISS);
            return None;
        };
        let img = img?;
        if self.last.as_ref() == Some(&img) {
            return None;
        }
        self.last = Some(img.clone());
        Some(img)
    }
}

unsafe fn read_cursor() -> Option<CursorImage> {
    let cursor: *mut AnyObject = msg_send![class!(NSCursor), currentSystemCursor];
    if cursor.is_null() {
        return None;
    }
    let image: *mut AnyObject = msg_send![cursor, image];
    if image.is_null() {
        return None;
    }
    let hot: Pt = msg_send![cursor, hotSpot];
    let size: Sz = msg_send![image, size];
    let cg: *const CGImage = msg_send![
        image,
        CGImageForProposedRect: std::ptr::null_mut::<Rect>(),
        context: std::ptr::null_mut::<AnyObject>(),
        hints: std::ptr::null_mut::<AnyObject>()
    ];
    if cg.is_null() {
        return None;
    }
    let (w, h) = (
        CGImageGetWidth(cg as *mut c_void),
        CGImageGetHeight(cg as *mut c_void),
    );
    if w == 0 || h == 0 || w > 256 || h > 256 {
        return None;
    }
    let mut rgba = vec![0u8; w * h * 4];
    let cs = CGColorSpaceCreateDeviceRGB();
    let ctx = CGBitmapContextCreate(
        rgba.as_mut_ptr().cast(),
        w,
        h,
        8,
        w * 4,
        cs,
        ALPHA_PREMULTIPLIED_LAST | BYTE_ORDER_32_BIG,
    );
    CGColorSpaceRelease(cs);
    if ctx.is_null() {
        return None;
    }
    let r = Rect {
        origin: Pt::default(),
        size: Sz {
            w: w as f64,
            h: h as f64,
        },
    };
    CGContextDrawImage(ctx, r, cg);
    CGContextRelease(ctx);
    // Un-premultiply: cursors elsewhere expect straight alpha.
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    // Hot spot is in points; the image may be 2x on Retina.
    let scale = if size.w > 0.0 { w as f64 / size.w } else { 1.0 };
    Some(CursorImage {
        hot_x: ((hot.x * scale) as usize).min(w - 1) as u16,
        hot_y: ((hot.y * scale) as usize).min(h - 1) as u16,
        width: w as u16,
        height: h as u16,
        rgba,
    })
}
