//! Win32 start window: a heading, text boxes, an error line, and three
//! buttons (OK, then the other mode, then Cancel on the right).

use super::{Choice, Form};
use crate::recent::{fill_for, Entry};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetSysColorBrush, SetBkMode, SetTextColor, COLOR_WINDOW,
    HDC, HFONT, TRANSPARENT,
};
use windows_sys::Win32::System::Console::{
    FreeConsole, GetConsoleProcessList, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, SystemParametersInfoForDpi,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ID_OK: i32 = 1; // IDOK: Enter
const ID_CANCEL: i32 = 2; // IDCANCEL: Esc
const ID_ERROR: i32 = 99;
const ID_FOOTER: i32 = 98;
const ID_SWITCH: i32 = 98;
const ID_FIRST_FIELD: i32 = 100;

thread_local! {
    static RESULT: RefCell<Option<Choice<Vec<String>>>> = const { RefCell::new(None) };
    static FIELDS: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    /// The dropdown's computers, each with its name and remembered PIN.
    static RECENT: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    /// The name and PIN last filled in from the dropdown (see `fill_for`).
    static AUTO: RefCell<Option<(String, String)>> = const { RefCell::new(None) };
}

// Combo box messages and notifications.
const CB_SETEDITSEL: u32 = 0x0142;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETMINVISIBLE: u32 = 0x1701;
const CBN_SELCHANGE: u32 = 1;
const CBN_EDITCHANGE: u32 = 5;
const CBS_DROPDOWN: u32 = 0x0002;
const CBS_AUTOHSCROLL: u32 = 0x0040;

/// The Connect form's boxes: address (the dropdown), name, PIN.
const ID_NAME: i32 = ID_FIRST_FIELD + 1;
const ID_PIN: i32 = ID_FIRST_FIELD + 2;

/// The dropdown's address changed (picked or typed): fill in, or clear,
/// the Name and PIN boxes below it.
unsafe fn address_changed(hwnd: HWND, picked: Option<usize>) {
    let text = match picked {
        // The box's text isn't updated yet when this comes: go by index.
        Some(i) => RECENT.with(|r| r.borrow().get(i).map(Entry::label)),
        None => Some(text_of(hwnd, ID_FIRST_FIELD)),
    };
    let Some(text) = text else { return };
    let (name, pin) = (text_of(hwnd, ID_NAME), text_of(hwnd, ID_PIN));
    let new = RECENT
        .with(|r| AUTO.with(|a| fill_for(&r.borrow(), &text, (&name, &pin), &mut a.borrow_mut())));
    if let Some((name, pin)) = new {
        SetWindowTextW(GetDlgItem(hwnd, ID_NAME), wide(&name).as_ptr());
        SetWindowTextW(GetDlgItem(hwnd, ID_PIN), wide(&pin).as_ptr());
    }
}

/// Encrypts `secret` for this Windows user (DPAPI); hex of the result.
pub fn protect(secret: &str) -> Option<String> {
    crypt(secret.as_bytes(), true).map(|b| b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Decrypts what `protect` returned.
pub fn unprotect(hex: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok())
        .collect();
    String::from_utf8(crypt(&bytes?, false)?).ok()
}

fn crypt(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                wide("lan-remote").as_ptr(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return None;
    }
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Some(v)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn hide_own_console() {
    unsafe {
        let mut ids = [0u32; 2];
        // Only us attached: Explorer opened this console for the double-click.
        if GetConsoleProcessList(ids.as_mut_ptr(), 2) == 1 {
            FreeConsole();
            // The old handles now point at nothing; with none set, printing
            // is silently skipped instead of failing (which would panic).
            for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                SetStdHandle(h, null_mut());
            }
        }
    }
}

pub fn show_error(msg: &str) {
    message(msg, MB_ICONERROR);
}

pub fn show_info(msg: &str) {
    message(msg, MB_ICONINFORMATION);
}

fn message(msg: &str, icon: MESSAGEBOX_STYLE) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(msg).as_ptr(),
            wide("lan-remote").as_ptr(),
            MB_OK | icon,
        );
    }
}

fn text_of(hwnd: HWND, id: i32) -> String {
    unsafe {
        let h = GetDlgItem(hwnd, id);
        let mut buf = vec![0u16; 512];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
            .trim()
            .to_string()
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wp & 0xffff) as i32;
            let code = ((wp >> 16) & 0xffff) as u32;
            if id == ID_FIRST_FIELD && RECENT.with(|r| !r.borrow().is_empty()) {
                match code {
                    CBN_SELCHANGE => {
                        let i = SendMessageW(lp as HWND, CB_GETCURSEL, 0, 0);
                        if i >= 0 {
                            address_changed(hwnd, Some(i as usize));
                        }
                    }
                    CBN_EDITCHANGE => address_changed(hwnd, None),
                    _ => {}
                }
                return 0;
            }
            let choice = match id {
                ID_OK => {
                    let n = FIELDS.with(|f| f.get());
                    let v = (0..n).map(|i| text_of(hwnd, ID_FIRST_FIELD + i)).collect();
                    Some(Choice::Go(v))
                }
                ID_SWITCH => Some(Choice::Switch),
                ID_CANCEL => Some(Choice::Quit),
                _ => None,
            };
            if let Some(c) = choice {
                RESULT.with(|r| *r.borrow_mut() = Some(c));
                DestroyWindow(hwnd);
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            let hdc = wp as HDC;
            SetBkMode(hdc, TRANSPARENT as _);
            if lp as HWND == GetDlgItem(hwnd, ID_ERROR) {
                SetTextColor(hdc, 0x0000_20C0); // dark red (BGR)
            } else if lp as HWND == GetDlgItem(hwnd, ID_FOOTER) {
                SetTextColor(hdc, 0x0080_8080); // grey
            }
            GetSysColorBrush(COLOR_WINDOW) as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn form(form: &Form) -> Choice<Vec<String>> {
    RESULT.with(|c| *c.borrow_mut() = None);
    FIELDS.with(|f| f.set(form.fields.len() as i32));
    RECENT.with(|r| *r.borrow_mut() = form.recent.to_vec());
    AUTO.with(|a| {
        *a.borrow_mut() = None;
        if let [address, name, pin] = form.fields {
            fill_for(
                form.recent,
                address.value,
                (name.value, pin.value),
                &mut a.borrow_mut(),
            );
        }
    });
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let dpi = GetDpiForSystem().max(96);
        let px = |v: i32| v * dpi as i32 / 96;
        let inst = GetModuleHandleW(null());
        let class = wide("LanRemoteConnect");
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
        RegisterClassW(&wc); // fails harmlessly if already registered

        // Layout, in 96-dpi units: heading, intro, fields, error, buttons.
        const W: i32 = 440;
        const INNER: i32 = W - 32;
        let fields_top = 84;
        let error_top = fields_top + 56 * form.fields.len() as i32;
        let buttons_top = error_top + 44;
        let footer_top = buttons_top + 28 + 12;
        let (cw, ch) = (px(W), px(footer_top + 18 + 8));
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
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
            wide(form.window_title).as_ptr(),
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
            return Choice::Quit;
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
        let font: HFONT = if ok {
            CreateFontIndirectW(&ncm.lfMessageFont)
        } else {
            null_mut()
        };
        let bold: HFONT = if ok {
            let mut lf = ncm.lfMessageFont;
            lf.lfWeight = 700;
            lf.lfHeight = lf.lfHeight * 5 / 4;
            CreateFontIndirectW(&lf)
        } else {
            null_mut()
        };

        let child =
            |class: &str, text: &str, style: u32, ex: u32, id: i32, rect: [i32; 4], f: HFONT| {
                let c = CreateWindowExW(
                    ex,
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
        const ES_AUTOHSCROLL: u32 = 0x80;
        const ES_PASSWORD: u32 = 0x20;
        const BS_PUSHBUTTON: u32 = 0;
        const BS_DEFPUSHBUTTON: u32 = 1;
        child("STATIC", form.heading, 0, 0, -1, [16, 12, INNER, 24], bold);
        child("STATIC", form.intro, 0, 0, -1, [16, 40, INNER, 36], font);
        let mut boxes = Vec::new();
        for (i, f) in form.fields.iter().enumerate() {
            let top = fields_top + 56 * i as i32;
            child("STATIC", f.label, 0, 0, -1, [16, top, INNER, 18], font);
            if i == 0 && !form.recent.is_empty() {
                // A dropdown of the computers connected to before, which
                // can also be typed in. Its height includes the list.
                let c = child(
                    "COMBOBOX",
                    "",
                    WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWN | CBS_AUTOHSCROLL,
                    0,
                    ID_FIRST_FIELD,
                    [16, top + 20, INNER, 24 + 24 * 8],
                    font,
                );
                for e in form.recent {
                    SendMessageW(c, CB_ADDSTRING, 0, wide(&e.label()).as_ptr() as LPARAM);
                }
                SendMessageW(c, CB_SETMINVISIBLE, 8, 0);
                SetWindowTextW(c, wide(f.value).as_ptr());
                boxes.push(c);
                continue;
            }
            let secret = if f.secret { ES_PASSWORD } else { 0 };
            boxes.push(child(
                "EDIT",
                f.value,
                WS_TABSTOP | ES_AUTOHSCROLL | secret,
                WS_EX_CLIENTEDGE,
                ID_FIRST_FIELD + i as i32,
                [16, top + 20, INNER, 24],
                font,
            ));
        }
        child(
            "STATIC",
            form.error.unwrap_or(""),
            0,
            0,
            ID_ERROR,
            [16, error_top, INNER, 36],
            font,
        );
        child(
            "STATIC",
            &lanr_proto::about_line(),
            0,
            0,
            ID_FOOTER,
            [16, footer_top, INNER, 18],
            font,
        );
        // Left to right: OK (Connect / Start sharing), the other mode,
        // Cancel. Created in that order, which is also the Tab order.
        child(
            "BUTTON",
            form.ok,
            WS_TABSTOP | BS_DEFPUSHBUTTON,
            0,
            ID_OK,
            [16, buttons_top, 104, 28],
            font,
        );
        child(
            "BUTTON",
            form.switch,
            WS_TABSTOP | BS_PUSHBUTTON,
            0,
            ID_SWITCH,
            [16 + 104 + 8, buttons_top, 196, 28],
            font,
        );
        child(
            "BUTTON",
            "Cancel",
            WS_TABSTOP | BS_PUSHBUTTON,
            0,
            ID_CANCEL,
            [W - 16 - 84, buttons_top, 84, 28],
            font,
        );

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        let focus = boxes[form.focus.min(boxes.len() - 1)];
        SetFocus(focus);
        const EM_SETSEL: u32 = 0x00B1;
        if form.focus == 0 && !form.recent.is_empty() {
            SendMessageW(focus, CB_SETEDITSEL, 0, 0xFFFF_0000); // all of it
        } else {
            SendMessageW(focus, EM_SETSEL, 0, -1);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        for f in [font, bold] {
            if !f.is_null() {
                DeleteObject(f);
            }
        }
    }
    RESULT
        .with(|c| c.borrow_mut().take())
        .unwrap_or(Choice::Quit)
}

/// The app's icon (resource 1, embedded by build.rs).
fn app_icon() -> HICON {
    unsafe { LoadIconW(GetModuleHandleW(null()), 1 as _) }
}
