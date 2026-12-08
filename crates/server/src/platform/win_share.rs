//! Windows: the small "Sharing this computer" window shown while sharing
//! from the app's start window (there is no console then). It shows the
//! address to connect to and who is connected, with Disconnect and
//! Stop sharing. Closing it stops sharing.

use crate::session;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontIndirectW, GetSysColorBrush, SetBkMode, SetTextColor, COLOR_WINDOW, HDC, HFONT,
    TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ID_STATUS: i32 = 10;
const ID_DISCONNECT: i32 = 11;
const ID_STOP: i32 = 12;
const ID_FOOTER: i32 = 13;
const TIMER: usize = 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// The app's icon (resource 1, embedded by the build), if there is one.
pub fn app_icon() -> HICON {
    unsafe { LoadIconW(GetModuleHandleW(null()), 1 as _) }
}

/// Shows an error and waits for OK.
pub fn show_error(msg: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(msg).as_ptr(),
            wide("lan-remote").as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

static mut WAITING: String = String::new();
static mut SHOWN: Option<Option<String>> = None;

#[allow(static_mut_refs)]
unsafe fn update(hwnd: HWND) {
    let peer = session::active_peer();
    if SHOWN.as_ref() == Some(&peer) {
        return;
    }
    let text = match &peer {
        Some(p) => format!("Connected to {p}"),
        None => WAITING.clone(),
    };
    SetWindowTextW(GetDlgItem(hwnd, ID_STATUS), wide(&text).as_ptr());
    EnableWindow(GetDlgItem(hwnd, ID_DISCONNECT), peer.is_some() as i32);
    SHOWN = Some(peer);
}

fn stop() -> ! {
    session::disconnect();
    std::process::exit(0)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            update(hwnd);
            0
        }
        WM_COMMAND => {
            match (wp & 0xffff) as i32 {
                ID_DISCONNECT => session::disconnect(),
                ID_STOP => stop(),
                _ => {}
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            SetBkMode(wp as HDC, TRANSPARENT as _);
            if lp as HWND == GetDlgItem(hwnd, ID_FOOTER) {
                SetTextColor(wp as HDC, 0x0080_8080); // grey
            }
            GetSysColorBrush(COLOR_WINDOW) as LRESULT
        }
        WM_CLOSE => stop(),
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Shows the window on this thread until the person stops sharing.
/// `waiting` is the status shown while nobody is connected.
#[allow(static_mut_refs)]
pub fn run(waiting: String) -> ! {
    unsafe {
        WAITING = waiting;
        let dpi = GetDpiForSystem().max(96);
        let px = |v: i32| v * dpi as i32 / 96;
        let inst = GetModuleHandleW(null());
        let class = wide("LanRemoteSharing");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: app_icon(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);

        let (cw, ch) = (px(400), px(188));
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut r = RECT {
            left: 0,
            top: 0,
            right: cw,
            bottom: ch,
        };
        AdjustWindowRectEx(&mut r, style, 0, 0);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 3;
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide(&format!(
                "lan-remote {}: sharing this computer",
                lanr_proto::app_version()
            ))
            .as_ptr(),
            style,
            x,
            y,
            w,
            h,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        if hwnd.is_null() {
            // No window: keep sharing; the red bar still shows sessions.
            loop {
                std::thread::park();
            }
        }

        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        ncm.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        let ok = SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            (&mut ncm as *mut NONCLIENTMETRICSW).cast(),
            0,
            dpi,
        ) != 0;
        let font = if ok {
            CreateFontIndirectW(&ncm.lfMessageFont)
        } else {
            null_mut()
        };
        let bold = if ok {
            let mut lf = ncm.lfMessageFont;
            lf.lfWeight = 700;
            lf.lfHeight = lf.lfHeight * 5 / 4;
            CreateFontIndirectW(&lf)
        } else {
            null_mut()
        };
        let child = |class: &str, text: &str, style: u32, id: i32, rect: [i32; 4], f: HFONT| {
            let c = CreateWindowExW(
                0,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                px(rect[0]),
                px(rect[1]),
                px(rect[2]),
                px(rect[3]),
                hwnd,
                id as isize as _,
                inst,
                null(),
            );
            if !f.is_null() {
                SendMessageW(c, WM_SETFONT, f as WPARAM, 1);
            }
            c
        };
        child(
            "STATIC",
            "Sharing this computer",
            0,
            -1,
            [16, 14, 368, 24],
            bold,
        );
        child("STATIC", "", 0, ID_STATUS, [16, 44, 368, 20], font);
        child(
            "STATIC",
            "Others connect with this address and your PIN. You'll be asked \
             before anyone connects. Closing this window stops sharing.",
            0,
            -1,
            [16, 70, 368, 40],
            font,
        );
        const BS_PUSHBUTTON: u32 = 0;
        child(
            "BUTTON",
            "Disconnect",
            WS_TABSTOP | BS_PUSHBUTTON,
            ID_DISCONNECT,
            [176, 124, 96, 28],
            font,
        );
        child(
            "BUTTON",
            "Stop sharing",
            WS_TABSTOP | BS_PUSHBUTTON,
            ID_STOP,
            [280, 124, 104, 28],
            font,
        );
        child(
            "STATIC",
            &lanr_proto::about_line(),
            0,
            ID_FOOTER,
            [16, 162, 368, 18],
            font,
        );
        update(hwnd);
        SetTimer(hwnd, TIMER, 250, None);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    stop()
}
