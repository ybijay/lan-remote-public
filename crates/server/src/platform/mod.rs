//! Per-OS screen capture and input injection.
//!
//! `test` works everywhere and is used by tests and `--test-pattern`.

pub mod test;

#[cfg(windows)]
pub mod dxgi;
#[cfg(windows)]
pub mod win_banner;
#[cfg(windows)]
pub mod win_cursor;
#[cfg(windows)]
pub mod win_desktop;
#[cfg(windows)]
pub mod win_service;
#[cfg(windows)]
pub mod win_share;
#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod mac_banner;
#[cfg(target_os = "macos")]
pub mod mac_cursor;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub mod macos_stream;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod linux_portal;
#[cfg(target_os = "linux")]
pub mod linux_pw;
#[cfg(target_os = "linux")]
pub mod linux_share;
