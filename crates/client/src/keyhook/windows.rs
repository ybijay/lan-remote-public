//! Windows: a `WH_KEYBOARD_LL` hook on the UI thread (which runs winit's
//! message loop). Works for a normal user; it can't see Ctrl+Alt+Del.

use super::{focused, on_key};
use lanr_proto::keymap::{hid, win_scancode_to_hid};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_PAUSE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, SetWindowsHookExW, HC_ACTION, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

static HWND: AtomicIsize = AtomicIsize::new(0);

pub fn install(window: &winit::window::Window) -> bool {
    let Ok(h) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(h) = h.as_raw() else {
        return false;
    };
    HWND.store(h.hwnd.get(), Ordering::SeqCst);
    unsafe {
        let hook = SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(hook_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        );
        !hook.is_null()
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lparam as *const KBDLLHOOKSTRUCT);
        let ours = GetForegroundWindow() as isize == HWND.load(Ordering::SeqCst);
        if ours && focused() && k.flags & LLKHF_INJECTED == 0 {
            let down = wparam == WM_KEYDOWN as usize || wparam == WM_SYSKEYDOWN as usize;
            let hid = if k.vkCode == VK_PAUSE as u32 {
                Some(hid::PAUSE)
            } else {
                let ext = if k.flags & LLKHF_EXTENDED != 0 {
                    0xE000
                } else {
                    0
                };
                win_scancode_to_hid((k.scanCode as u16 & 0xFF) | ext)
                    // Some keyboards flag Right Shift / Num Lock oddly; try without the flag.
                    .or_else(|| win_scancode_to_hid(k.scanCode as u16 & 0xFF))
            };
            if let Some(h) = hid {
                if on_key(h, down) {
                    return 1;
                }
            }
        }
    }
    CallNextHookEx(null_mut(), code, wparam, lparam)
}
