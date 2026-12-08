//! Windows backend: GDI screen capture and `SendInput` injection.
//! Runs as a normal user; no admin rights, services or drivers.

use crate::{Capturer, Injector, Screen};
use lanr_proto::clip::ClipSync;
use lanr_proto::keymap::{hid, hid_to_win_scancode};
use lanr_proto::Button;
use lanr_proto::DisplayInfo;
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{BOOL, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MONITORINFOF_PRIMARY, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

/// Call once at startup so capture and mouse coordinates use real pixels,
/// not DPI-scaled ones.
pub fn init_process() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Stay reachable: no system sleep while the server runs (the display
        // may still turn off and the session may lock). Ends with the process.
        use windows_sys::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
        };
        SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
    }
}

unsafe extern "system" fn enum_monitor(m: HMONITOR, _dc: HDC, _r: *mut RECT, out: LPARAM) -> BOOL {
    let out = &mut *(out as *mut Vec<DisplayInfo>);
    let mut mi: MONITORINFO = zeroed();
    mi.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(m, &mut mi) != 0 {
        let r = mi.rcMonitor;
        out.push(DisplayInfo {
            x: r.left,
            y: r.top,
            width: (r.right - r.left).clamp(0, u16::MAX as i32) as u16,
            height: (r.bottom - r.top).clamp(0, u16::MAX as i32) as u16,
            primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    1
}

/// All monitors, in physical pixels (the process is per-monitor DPI aware).
pub fn list_displays() -> Vec<DisplayInfo> {
    let mut v: Vec<DisplayInfo> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            std::ptr::null(),
            Some(enum_monitor),
            &mut v as *mut _ as LPARAM,
        );
    }
    v
}

/// The current rectangle of the monitor whose top-left is (x, y).
fn monitor_rect_at(x: i32, y: i32) -> Option<RECT> {
    unsafe {
        let m = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL);
        if m.is_null() {
            return None;
        }
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(m, &mut mi) != 0).then_some(mi.rcMonitor)
    }
}

/// Captures one monitor with `BitBlt` into a DIB section.
/// Works everywhere, including VMware's display adapter.
pub struct GdiCapturer {
    ox: i32,
    oy: i32,
    screen_dc: HDC,
    mem_dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
    cursor: super::win_cursor::WinCursor,
}

// The GDI handles are only used from the thread that owns the capturer.
unsafe impl Send for GdiCapturer {}

impl GdiCapturer {
    pub fn new(d: &DisplayInfo) -> io::Result<Self> {
        unsafe {
            let screen_dc = GetDC(null_mut());
            if screen_dc.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(null_mut(), screen_dc);
                return Err(io::Error::last_os_error());
            }
            let mut c = GdiCapturer {
                ox: d.x,
                oy: d.y,
                screen_dc,
                mem_dc,
                bmp: null_mut(),
                old: null_mut(),
                bits: null_mut(),
                w: 0,
                h: 0,
                cursor: Default::default(),
            };
            c.alloc(d.width as i32, d.height as i32)?;
            Ok(c)
        }
    }

    unsafe fn free_bitmap(&mut self) {
        if !self.bmp.is_null() {
            SelectObject(self.mem_dc, self.old);
            DeleteObject(self.bmp);
            self.bmp = null_mut();
            self.bits = null_mut();
        }
    }

    fn alloc(&mut self, w: i32, h: i32) -> io::Result<()> {
        if w <= 0 || h <= 0 || w > u16::MAX as i32 || h > u16::MAX as i32 {
            return Err(io::Error::other(format!("unusable screen size {w}x{h}")));
        }
        unsafe {
            self.free_bitmap();
            let mut bi: BITMAPINFO = zeroed();
            bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w;
            bi.bmiHeader.biHeight = -h; // top-down rows
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bits: *mut core::ffi::c_void = null_mut();
            let bmp = CreateDIBSection(self.mem_dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                return Err(io::Error::last_os_error());
            }
            self.old = SelectObject(self.mem_dc, bmp);
            self.bmp = bmp;
            self.bits = bits as *mut u8;
            self.w = w;
            self.h = h;
        }
        Ok(())
    }
}

impl Capturer for GdiCapturer {
    fn cursor(&mut self) -> Option<crate::CursorImage> {
        self.cursor.poll()
    }

    fn capture(&mut self) -> io::Result<Screen<'_>> {
        super::win_desktop::follow();
        if let Some(r) = monitor_rect_at(self.ox, self.oy) {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            if (w, h) != (self.w, self.h) && w > 0 && h > 0 {
                self.alloc(w, h)?;
            }
        }
        unsafe {
            // Fails while the secure desktop (UAC prompt, lock screen) is showing;
            // keep showing the last good image instead of dropping the session.
            BitBlt(
                self.mem_dc,
                0,
                0,
                self.w,
                self.h,
                self.screen_dc,
                self.ox,
                self.oy,
                SRCCOPY,
            );
            GdiFlush();
            let len = self.w as usize * self.h as usize * 4;
            Ok(Screen {
                width: self.w as u16,
                height: self.h as u16,
                stride: self.w as usize * 4,
                bgra: std::slice::from_raw_parts(self.bits, len),
                changed: true,
            })
        }
    }
}

impl Drop for GdiCapturer {
    fn drop(&mut self) {
        unsafe {
            self.free_bitmap();
            DeleteDC(self.mem_dc);
            ReleaseDC(null_mut(), self.screen_dc);
        }
    }
}

/// Injects mouse and keyboard with `SendInput` and syncs the clipboard.
pub struct WinInjector {
    clip: ClipSync,
    /// Top-left of the monitor being shown, in desktop pixels.
    origin: (i32, i32),
    /// Its size (0 until known).
    size: (i32, i32),
    /// Where the viewer last put the pointer.
    last: Option<(u16, u16)>,
}

impl WinInjector {
    pub fn new() -> Self {
        WinInjector {
            clip: ClipSync::new(),
            origin: (0, 0),
            size: (0, 0),
            last: None,
        }
    }
}

impl Default for WinInjector {
    fn default() -> Self {
        Self::new()
    }
}

fn send(inputs: &[INPUT]) {
    super::win_desktop::follow();
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        );
    }
}

fn mouse(flags: u32, data: i32, dx: i32, dy: i32) -> INPUT {
    let mut i: INPUT = unsafe { zeroed() };
    i.r#type = INPUT_MOUSE;
    i.Anonymous.mi = MOUSEINPUT {
        dx,
        dy,
        mouseData: data as _,
        dwFlags: flags,
        time: 0,
        dwExtraInfo: 0,
    };
    i
}

fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    let mut i: INPUT = unsafe { zeroed() };
    i.r#type = INPUT_KEYBOARD;
    i.Anonymous.ki = KEYBDINPUT {
        wVk: vk,
        wScan: scan,
        dwFlags: flags,
        time: 0,
        dwExtraInfo: 0,
    };
    i
}

impl Injector for WinInjector {
    fn pointer_move(&mut self, x: u16, y: u16) {
        // Absolute coordinates are 0..=65535 across the whole virtual desktop.
        let (vx, vy, vw, vh) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        self.last = Some((x, y));
        let px = (self.origin.0 + x as i32 - vx) as i64;
        let py = (self.origin.1 + y as i32 - vy) as i64;
        let nx = (px * 65535 / (vw as i64 - 1).max(1)) as i32;
        let ny = (py * 65535 / (vh as i64 - 1).max(1)) as i32;
        send(&[mouse(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            0,
            nx,
            ny,
        )]);
    }

    fn set_display(&mut self, d: DisplayInfo) {
        self.origin = (d.x, d.y);
        self.size = (d.width as i32, d.height as i32);
    }

    fn pointer_position(&mut self) -> Option<(u16, u16)> {
        let mut pt = POINT { x: 0, y: 0 };
        // Fails on a desktop we can't read (e.g. the secure lock screen).
        if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) } == 0 {
            return None;
        }
        let (x, y) = (pt.x - self.origin.0, pt.y - self.origin.1);
        let (w, h) = self.size;
        if x < 0 || y < 0 || (w > 0 && x >= w) || (h > 0 && y >= h) {
            return None;
        }
        let (x, y) = (x.min(u16::MAX as i32) as u16, y.min(u16::MAX as i32) as u16);
        // Where the viewer put it, give or take rounding: not moved here.
        if self
            .last
            .is_some_and(|(lx, ly)| x.abs_diff(lx) <= 2 && y.abs_diff(ly) <= 2)
        {
            return None;
        }
        Some((x, y))
    }

    fn pointer_button(&mut self, button: Button, down: bool) {
        let (flags, data) = match (button, down) {
            (Button::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
            (Button::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
            (Button::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
            (Button::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
            (Button::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
            (Button::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
            (Button::Back, true) => (MOUSEEVENTF_XDOWN, 1), // XBUTTON1
            (Button::Back, false) => (MOUSEEVENTF_XUP, 1),
            (Button::Forward, true) => (MOUSEEVENTF_XDOWN, 2), // XBUTTON2
            (Button::Forward, false) => (MOUSEEVENTF_XUP, 2),
        };
        send(&[mouse(flags, data, 0, 0)]);
    }

    fn wheel(&mut self, dx: i16, dy: i16) {
        if dy != 0 {
            send(&[mouse(MOUSEEVENTF_WHEEL, dy as i32, 0, 0)]);
        }
        if dx != 0 {
            send(&[mouse(MOUSEEVENTF_HWHEEL, dx as i32, 0, 0)]);
        }
    }

    fn key(&mut self, hid_usage: u16, down: bool) {
        let up = if down { 0 } else { KEYEVENTF_KEYUP };
        if hid_usage == hid::PAUSE {
            send(&[key_input(VK_PAUSE, 0, up)]);
            return;
        }
        let Some(sc) = hid_to_win_scancode(hid_usage) else {
            return;
        };
        let ext = if sc & 0xFF00 == 0xE000 {
            KEYEVENTF_EXTENDEDKEY
        } else {
            0
        };
        send(&[key_input(0, sc & 0xFF, KEYEVENTF_SCANCODE | ext | up)]);
    }

    fn set_clipboard_text(&mut self, text: &str) {
        self.clip.set(text);
    }

    fn poll_clipboard_text(&mut self) -> Option<String> {
        self.clip.poll()
    }
}

/// Windows screens and input. `kind` is "gdi" to force GDI capture.
pub struct WinPlatform {
    pub kind: String,
}

impl crate::Platform for WinPlatform {
    fn displays(&self) -> Vec<DisplayInfo> {
        list_displays()
    }

    fn capturer(&self, d: &DisplayInfo) -> io::Result<Box<dyn Capturer>> {
        if self.kind != "gdi" {
            match super::dxgi::DxgiCapturer::new(d.x, d.y) {
                Ok(c) => return Ok(Box::new(c)),
                Err(e) => eprintln!("fast capture unavailable ({e}); using GDI"),
            }
        }
        Ok(Box::new(GdiCapturer::new(d)?))
    }

    fn injector(&self) -> Box<dyn Injector> {
        Box::new(WinInjector::new())
    }

    fn screen_locked(&self) -> bool {
        use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop};
        const DESKTOP_READOBJECTS: u32 = 0x0001;
        unsafe {
            // While locked (or at a UAC prompt) the input desktop is the
            // secure "Winlogon" one. A normal program can't open it, so the
            // viewer can't type there; the unattended service (SYSTEM) can,
            // and follows it, so for it nothing is "locked".
            let h = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
            if h.is_null() {
                return true;
            }
            CloseDesktop(h);
            false
        }
    }

    fn keep_display_on(&self) -> Option<Box<dyn std::any::Any>> {
        use windows_sys::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        };
        struct DisplayOn;
        impl Drop for DisplayOn {
            fn drop(&mut self) {
                // Clears this thread's request; the server's own "no sleep"
                // (set on the main thread) stays.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            }
        }
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        }
        Some(Box::new(DisplayOn))
    }
}
