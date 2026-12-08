//! A red always-on-top bar at the top of the primary screen while a client
//! is connected, with a Disconnect button. It is left out of the capture, so
//! the person viewing remotely doesn't see it covering the screen.

use crate::session;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontIndirectW, CreateSolidBrush, SetBkMode, SetTextColor, HBRUSH, HDC, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const RED: u32 = 0x0020_20C8; // BGR
const ID_TEXT: i32 = 10;
const ID_DISCONNECT: i32 = 11;
const TIMER: usize = 1;

static mut BRUSH: HBRUSH = null_mut();

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

#[link(name = "user32")]
extern "system" {
    // Exported by user32 since Windows XP; MessageBoxW with a timeout.
    fn MessageBoxTimeoutW(
        hwnd: HWND,
        text: *const u16,
        caption: *const u16,
        flags: u32,
        language: u16,
        millis: u32,
    ) -> i32;
}

/// "Allow this connection?" on top of everything. False if declined or
/// unanswered within `session::ASK_TIMEOUT_SECS`.
pub fn ask(peer: &str) -> bool {
    let text = wide(&session::ask_text(peer));
    let caption = wide("lan-remote: allow this connection?");
    let flags =
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_TOPMOST | MB_SETFOREGROUND | MB_SYSTEMMODAL;
    let r = unsafe {
        MessageBoxTimeoutW(
            null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            flags,
            0,
            session::ASK_TIMEOUT_SECS * 1000,
        )
    };
    r == IDYES
}

/// Starts the indicator on its own thread (it owns its window and message loop).
pub fn start() {
    std::thread::spawn(|| unsafe { run() });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            update(hwnd);
            0
        }
        WM_COMMAND if (wp & 0xffff) as i32 == ID_DISCONNECT => {
            session::disconnect();
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wp as HDC;
            SetTextColor(hdc, 0x00FF_FFFF);
            SetBkMode(hdc, TRANSPARENT as _);
            BRUSH as LRESULT
        }
        // Never closed by Alt+F4: it goes away when the session ends.
        WM_CLOSE => 0,
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

static mut SHOWN: Option<String> = None;

#[allow(static_mut_refs)]
unsafe fn update(hwnd: HWND) {
    let peer = session::active_peer();
    if peer == SHOWN {
        if peer.is_some() {
            // Stay above windows that became topmost later.
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        return;
    }
    match &peer {
        Some(p) => {
            SetWindowTextW(
                GetDlgItem(hwnd, ID_TEXT),
                wide(&session::banner_text(p)).as_ptr(),
            );
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        None => {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
    SHOWN = peer;
}

unsafe fn run() {
    let dpi = GetDpiForSystem().max(96) as i32;
    let px = |v: i32| v * dpi / 96;
    let inst = GetModuleHandleW(null());
    BRUSH = CreateSolidBrush(RED);
    let class = wide("LanRemoteSessionBanner");
    let wc = WNDCLASSW {
        style: 0,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: inst,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: BRUSH,
        lpszMenuName: null(),
        lpszClassName: class.as_ptr(),
    };
    RegisterClassW(&wc);

    let (w, h) = (px(680), px(40));
    let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
    let hwnd = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        class.as_ptr(),
        wide("lan-remote session").as_ptr(),
        WS_POPUP | WS_BORDER,
        x,
        0,
        w,
        h,
        null_mut(),
        null_mut(),
        inst,
        null(),
    );
    if hwnd.is_null() {
        eprintln!("warning: could not create the session indicator");
        return;
    }
    // Keep the bar out of screen capture (Windows 10 2004 and later).
    const WDA_EXCLUDEFROMCAPTURE: u32 = 0x11;
    SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

    let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
    ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
    let font = if SystemParametersInfoForDpi(
        SPI_GETNONCLIENTMETRICS,
        ncm.cbSize,
        (&mut ncm as *mut NONCLIENTMETRICSW).cast(),
        0,
        dpi as u32,
    ) != 0
    {
        ncm.lfMessageFont.lfWeight = 700;
        CreateFontIndirectW(&ncm.lfMessageFont)
    } else {
        null_mut()
    };
    const SS_CENTERIMAGE: u32 = 0x200;
    let text = CreateWindowExW(
        0,
        wide("STATIC").as_ptr(),
        wide("").as_ptr(),
        WS_CHILD | WS_VISIBLE | SS_CENTERIMAGE,
        px(12),
        0,
        w - px(124),
        h - px(2),
        hwnd,
        ID_TEXT as isize as _,
        inst,
        null(),
    );
    let button = CreateWindowExW(
        0,
        wide("BUTTON").as_ptr(),
        wide("Disconnect").as_ptr(),
        WS_CHILD | WS_VISIBLE,
        w - px(106),
        px(6),
        px(96),
        h - px(14),
        hwnd,
        ID_DISCONNECT as isize as _,
        inst,
        null(),
    );
    if !font.is_null() {
        SendMessageW(text, WM_SETFONT, font as WPARAM, 1);
        SendMessageW(button, WM_SETFONT, font as WPARAM, 1);
    }
    SetTimer(hwnd, TIMER, 250, None);

    let mut msg: MSG = std::mem::zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}
