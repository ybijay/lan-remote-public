//! Fast macOS capture with `CGDisplayStream`: the window server pushes frames
//! (GPU IOSurfaces) along with the rectangles that changed, so we only copy
//! what moved instead of grabbing the whole 4K screen each time.

use crate::{Capturer, Screen};
use block2::RcBlock;
use std::ffi::{c_char, c_void};
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Ref = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGDisplayCopyDisplayMode(display: u32) -> Ref;
    fn CGDisplayModeGetPixelWidth(mode: Ref) -> usize;
    fn CGDisplayModeGetPixelHeight(mode: Ref) -> usize;
    fn CGDisplayModeRelease(mode: Ref);
    fn CGDisplayStreamCreateWithDispatchQueue(
        display: u32,
        width: usize,
        height: usize,
        pixel_format: i32,
        properties: Ref,
        queue: Ref,
        handler: &block2::Block<dyn Fn(i32, u64, Ref, Ref)>,
    ) -> Ref;
    fn CGDisplayStreamStart(stream: Ref) -> i32;
    fn CGDisplayStreamStop(stream: Ref) -> i32;
    fn CGDisplayStreamUpdateGetRects(
        update: Ref,
        rect_type: i32,
        count: *mut usize,
    ) -> *const CGRect;
    static kCGDisplayStreamShowCursor: Ref;
    static kCGDisplayStreamMinimumFrameTime: Ref;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: Ref);
    fn CFDictionaryCreate(
        alloc: Ref,
        keys: *const Ref,
        values: *const Ref,
        n: isize,
        key_cb: *const c_void,
        value_cb: *const c_void,
    ) -> Ref;
    fn CFNumberCreate(alloc: Ref, ty: isize, value: *const c_void) -> Ref;
    static kCFBooleanFalse: Ref;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
}

#[link(name = "IOSurface", kind = "framework")]
extern "C" {
    fn IOSurfaceLock(surface: Ref, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceUnlock(surface: Ref, options: u32, seed: *mut u32) -> i32;
    fn IOSurfaceGetBaseAddress(surface: Ref) -> *const u8;
    fn IOSurfaceGetBytesPerRow(surface: Ref) -> usize;
    fn IOSurfaceGetWidth(surface: Ref) -> usize;
    fn IOSurfaceGetHeight(surface: Ref) -> usize;
}

extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: Ref) -> Ref;
    fn dispatch_release(obj: Ref);
    fn dispatch_sync_f(queue: Ref, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

extern "C" fn nothing(_: *mut c_void) {}

const PIXEL_BGRA: i32 = i32::from_be_bytes(*b"BGRA");
const STATUS_COMPLETE: i32 = 0;
/// The last call after `CGDisplayStreamStop`: only then may the stream, its
/// queue and its handler go.
const STATUS_STOPPED: i32 = 3;
const RECTS_DIRTY: i32 = 2;
const LOCK_READ_ONLY: u32 = 1;
const CF_NUMBER_F64: isize = 13;

/// The stream's callback: status, time, IOSurface, update.
type Handler = RcBlock<dyn Fn(i32, u64, Ref, Ref)>;

/// A dirty region in pixels: x, y, w, h.
type Region = (usize, usize, usize, usize);

/// What the stream callback has written and the capturer has not yet taken.
struct Shared {
    buf: Vec<u8>,
    w: usize,
    h: usize,
    dirty: Vec<Region>,
    frames: u64,
    /// The stream reported it has stopped (see `Drop`).
    stopped: bool,
}

pub struct StreamCapturer {
    cursor: super::mac_cursor::MacCursor,
    stream: Ref,
    queue: Ref,
    /// Kept (leaked, if need be) until the stream has stopped calling it.
    handler: std::mem::ManuallyDrop<Handler>,
    shared: Arc<Mutex<Shared>>,
    buf: Vec<u8>,
    w: usize,
    h: usize,
}

// The stream and queue are only touched on create/drop; frame data crosses
// threads through the mutex.
unsafe impl Send for StreamCapturer {}

fn pixel_size(display: u32) -> (usize, usize) {
    unsafe {
        let mode = CGDisplayCopyDisplayMode(display);
        if mode.is_null() {
            return (0, 0);
        }
        let r = (
            CGDisplayModeGetPixelWidth(mode),
            CGDisplayModeGetPixelHeight(mode),
        );
        CGDisplayModeRelease(mode);
        r
    }
}

impl StreamCapturer {
    pub fn new(display: u32, max_fps: u32) -> io::Result<Self> {
        let (w, h) = pixel_size(display);
        if w == 0 || h == 0 || w > u16::MAX as usize || h > u16::MAX as usize {
            return Err(io::Error::other("cannot read the display size"));
        }
        let shared = Arc::new(Mutex::new(Shared {
            buf: vec![0; w * h * 4],
            w,
            h,
            dirty: Vec::new(),
            frames: 0,
            stopped: false,
        }));

        let sh = shared.clone();
        let handler = RcBlock::new(move |status: i32, _time: u64, surface: Ref, update: Ref| {
            if status == STATUS_STOPPED {
                sh.lock().unwrap().stopped = true;
                return;
            }
            if status != STATUS_COMPLETE || surface.is_null() {
                return;
            }
            unsafe { on_frame(&sh, surface, update) };
        });

        unsafe {
            let min_frame = 1.0f64 / max_fps.max(1) as f64;
            let num = CFNumberCreate(
                std::ptr::null_mut(),
                CF_NUMBER_F64,
                &min_frame as *const f64 as *const c_void,
            );
            let keys = [kCGDisplayStreamShowCursor, kCGDisplayStreamMinimumFrameTime];
            let vals = [kCFBooleanFalse, num];
            let props = CFDictionaryCreate(
                std::ptr::null_mut(),
                keys.as_ptr(),
                vals.as_ptr(),
                2,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            );
            CFRelease(num);
            let queue = dispatch_queue_create(c"lan-remote.capture".as_ptr(), std::ptr::null_mut());
            let stream = CGDisplayStreamCreateWithDispatchQueue(
                display, w, h, PIXEL_BGRA, props, queue, &handler,
            );
            CFRelease(props);
            if stream.is_null() {
                dispatch_release(queue);
                return Err(io::Error::other("display stream unavailable"));
            }
            if CGDisplayStreamStart(stream) != 0 {
                CFRelease(stream);
                dispatch_release(queue);
                return Err(io::Error::other("display stream did not start"));
            }
            let c = StreamCapturer {
                cursor: Default::default(),
                stream,
                queue,
                handler: std::mem::ManuallyDrop::new(handler),
                shared,
                buf: vec![0; w * h * 4],
                w,
                h,
            };
            // The first frame arrives almost at once; without Screen Recording
            // permission it never does.
            let deadline = Instant::now() + Duration::from_secs(2);
            while c.shared.lock().unwrap().frames == 0 {
                if Instant::now() > deadline {
                    return Err(io::Error::other("no frames from the display stream"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(c)
        }
    }
}

/// Runs on the capture queue: copies the changed parts of the new frame.
unsafe fn on_frame(shared: &Mutex<Shared>, surface: Ref, update: Ref) {
    if IOSurfaceLock(surface, LOCK_READ_ONLY, std::ptr::null_mut()) != 0 {
        return;
    }
    let (sw, sh) = (IOSurfaceGetWidth(surface), IOSurfaceGetHeight(surface));
    let bpr = IOSurfaceGetBytesPerRow(surface);
    let base = IOSurfaceGetBaseAddress(surface);
    let mut s = shared.lock().unwrap();
    if (sw, sh) != (s.w, s.h) {
        s.w = sw;
        s.h = sh;
        s.buf = vec![0; sw * sh * 4];
        s.dirty.clear();
        s.frames = 0;
    }
    // First frame, or no rects reported: take everything.
    let mut regions: Vec<Region> = Vec::new();
    if s.frames > 0 && !update.is_null() {
        let mut n = 0usize;
        let rects = CGDisplayStreamUpdateGetRects(update, RECTS_DIRTY, &mut n);
        if !rects.is_null() {
            for r in std::slice::from_raw_parts(rects, n) {
                let x0 = (r.x.max(0.0) as usize).min(sw);
                let y0 = (r.y.max(0.0) as usize).min(sh);
                let x1 = ((r.x + r.w).ceil().max(0.0) as usize).min(sw);
                let y1 = ((r.y + r.h).ceil().max(0.0) as usize).min(sh);
                if x1 > x0 && y1 > y0 {
                    regions.push((x0, y0, x1 - x0, y1 - y0));
                }
            }
        }
    }
    if s.frames == 0 || (regions.is_empty() && update.is_null()) {
        regions = vec![(0, 0, sw, sh)];
    }
    let w = s.w;
    for &(x, y, rw, rh) in &regions {
        for row in y..y + rh {
            let src = std::slice::from_raw_parts(base.add(row * bpr + x * 4), rw * 4);
            s.buf[(row * w + x) * 4..][..rw * 4].copy_from_slice(src);
        }
    }
    s.dirty.extend(regions);
    s.frames += 1;
    drop(s);
    IOSurfaceUnlock(surface, LOCK_READ_ONLY, std::ptr::null_mut());
}

impl Capturer for StreamCapturer {
    fn cursor(&mut self) -> Option<crate::CursorImage> {
        self.cursor.poll()
    }

    fn capture(&mut self) -> io::Result<Screen<'_>> {
        let mut s = self.shared.lock().unwrap();
        if (s.w, s.h) != (self.w, self.h) {
            self.w = s.w;
            self.h = s.h;
            self.buf = s.buf.clone();
            s.dirty.clear();
            drop(s);
            return Ok(self.screen(true));
        }
        let changed = !s.dirty.is_empty();
        for (x, y, rw, rh) in s.dirty.drain(..).collect::<Vec<_>>() {
            for row in y..y + rh {
                let o = (row * self.w + x) * 4;
                self.buf[o..o + rw * 4].copy_from_slice(&s.buf[o..o + rw * 4]);
            }
        }
        drop(s);
        Ok(self.screen(changed))
    }
}

impl StreamCapturer {
    fn screen(&self, changed: bool) -> Screen<'_> {
        Screen {
            width: self.w as u16,
            height: self.h as u16,
            stride: self.w * 4,
            bgra: &self.buf,
            changed,
        }
    }
}

impl Drop for StreamCapturer {
    /// Stops the stream, and frees it only once it says it has stopped and
    /// its queue has finished any call under way. Freeing it at once (as
    /// before) let a late callback use freed memory on macOS 15, where the
    /// stream runs through ScreenCaptureKit: a test Mac crashed in unrelated
    /// Apple code a second after sessions ended. If it never confirms,
    /// everything is leaked instead: a little memory per session, no crash.
    fn drop(&mut self) {
        unsafe {
            CGDisplayStreamStop(self.stream);
            let deadline = Instant::now() + Duration::from_secs(2);
            let stopped = loop {
                if self.shared.lock().map(|s| s.stopped).unwrap_or(false) {
                    break true;
                }
                if Instant::now() > deadline {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            if !stopped {
                crate::mac_unlock::note(
                    "display stream did not confirm it stopped; leaving it allocated",
                );
                return;
            }
            // Waits for the queue to finish whatever it was running.
            dispatch_sync_f(self.queue, std::ptr::null_mut(), nothing);
            CFRelease(self.stream);
            dispatch_release(self.queue);
            std::mem::ManuallyDrop::drop(&mut self.handler);
        }
    }
}
