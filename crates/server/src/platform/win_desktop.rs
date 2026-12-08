//! Following the input desktop. When the unattended service runs us as
//! SYSTEM, the lock and sign-in screens live on a separate "Winlogon"
//! desktop; capture and input only reach it if the calling thread switches
//! to it. For a normal user this is a no-op: Windows won't let a user's
//! program open that desktop, so we stay on the normal one.

use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, SetThreadDesktop, HDESK, UOI_NAME,
};

const GENERIC_ALL: u32 = 0x1000_0000;
const CHECK_EVERY: Duration = Duration::from_millis(250);

thread_local! {
    /// (desktop this thread is on, its name hash, last check)
    static CURRENT: Cell<(HDESK, u64, Option<Instant>)> = const { Cell::new((null_mut(), 0, None)) };
}

/// Set whenever the lock or sign-in screen (the Winlogon desktop) was seen
/// receiving input; cleared by `relock_after_session`.
static SAW_LOCK_SCREEN: AtomicBool = AtomicBool::new(false);

fn fingerprint(chars: impl Iterator<Item = u16>) -> u64 {
    chars.fold(1469598103934665603u64, |h, c| {
        let c = if (b'A' as u16..=b'Z' as u16).contains(&c) {
            c + 32
        } else {
            c
        };
        (h ^ c as u64).wrapping_mul(1099511628211)
    })
}

fn is_winlogon(name: u64) -> bool {
    name == fingerprint("Winlogon".encode_utf16())
}

/// Starts watching for the lock screen afresh (a new viewer).
pub fn session_started() {
    SAW_LOCK_SCREEN.store(false, Ordering::SeqCst);
}

/// When the viewer saw the lock or sign-in screen during its session (so it
/// probably unlocked this PC), locks the PC again now that it has gone,
/// the way the Mac relocks. Harmless when it is already locked.
pub fn relock_after_session() {
    if !SAW_LOCK_SCREEN.swap(false, Ordering::SeqCst) {
        return;
    }
    if unsafe { windows_sys::Win32::System::Shutdown::LockWorkStation() } == 0 {
        eprintln!(
            "could not lock this PC after the session: {}",
            std::io::Error::last_os_error()
        );
    } else {
        eprintln!("locked this PC again: the viewer had unlocked it");
    }
}

fn name_of(h: HDESK) -> u64 {
    let mut name = [0u16; 64];
    let mut needed = 0u32;
    unsafe {
        GetUserObjectInformationW(
            h,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            (name.len() * 2) as u32,
            &mut needed,
        );
    }
    // A cheap fingerprint of the name is enough to notice a switch.
    fingerprint(name.iter().copied().take_while(|&c| c != 0))
}

/// Moves this thread to the desktop currently receiving input, if it
/// changed. Returns true when it switched (capture must then restart).
pub fn follow() -> bool {
    CURRENT.with(|cur| {
        let (old, old_name, last) = cur.get();
        if last.is_some_and(|t| t.elapsed() < CHECK_EVERY) {
            return false;
        }
        let h = unsafe { OpenInputDesktop(0, 0, GENERIC_ALL) };
        if h.is_null() {
            cur.set((old, old_name, Some(Instant::now())));
            return false; // not allowed (normal user) or in transition
        }
        let name = name_of(h);
        if is_winlogon(name) {
            SAW_LOCK_SCREEN.store(true, Ordering::SeqCst);
        }
        if name == old_name {
            unsafe { CloseDesktop(h) };
            cur.set((old, old_name, Some(Instant::now())));
            return false;
        }
        if unsafe { SetThreadDesktop(h) } == 0 {
            unsafe { CloseDesktop(h) };
            cur.set((old, old_name, Some(Instant::now())));
            return false;
        }
        if !old.is_null() {
            unsafe { CloseDesktop(old) };
        }
        let first = old_name == 0;
        cur.set((h, name, Some(Instant::now())));
        !first
    })
}
