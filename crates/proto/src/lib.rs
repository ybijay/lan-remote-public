//! Shared wire protocol for lan-remote. See `PROTOCOL.md` at the repo root.

#[cfg(feature = "clipboard")]
pub mod clip;
pub mod instance;
pub mod keymap;
pub mod msg;
pub mod pixel;
pub mod secure;
pub mod tile;
pub mod wire;

pub use msg::*;

/// Default TCP port for the server.
pub const DEFAULT_PORT: u16 = 47000;
/// The app's version and the commit it was built from, e.g.
/// "0.2.1 (ac8bf12)", shown in its windows so builds aren't mixed up.
pub fn app_version() -> String {
    match env!("LANR_COMMIT") {
        "" => env!("CARGO_PKG_VERSION").to_string(),
        c => format!("{} ({c})", env!("CARGO_PKG_VERSION")),
    }
}

/// Who made it, shown next to the version.
pub const CREDIT: &str = "by Bijay, built with Claude";

/// The version and credit line, e.g.
/// "lan-remote 0.2.1 (ac8bf12) · by Bijay, built with Claude".
pub fn about_line() -> String {
    format!("lan-remote {} · {CREDIT}", app_version())
}

/// Protocol version sent in `Hello`.
pub const VERSION: u16 = 6;
/// Magic bytes at the start of `Hello`.
pub const MAGIC: [u8; 4] = *b"LANR";
/// Tile edge length in pixels.
pub const TILE: u16 = 64;
/// Largest message accepted from the wire.
pub const MAX_MSG_LEN: u32 = 64 * 1024 * 1024;
/// Frames the server may have in flight before waiting for `FrameAck`.
pub const MAX_FRAMES_IN_FLIGHT: u32 = 2;
