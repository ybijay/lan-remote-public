//! Message types and their binary encoding.

use std::io;

pub mod ty {
    pub const HELLO: u8 = 0x01;
    pub const HELLO_ACK: u8 = 0x02;
    pub const PAKE_REPLY: u8 = 0x03;
    pub const KEY_CONFIRM: u8 = 0x04;
    pub const FRAME: u8 = 0x10;
    pub const RESIZE: u8 = 0x11;
    pub const CURSOR: u8 = 0x12;
    pub const FRAME_ACK: u8 = 0x20;
    pub const POINTER_MOVE: u8 = 0x21;
    pub const POINTER_BUTTON: u8 = 0x22;
    pub const WHEEL: u8 = 0x23;
    pub const KEY: u8 = 0x24;
    pub const SELECT_DISPLAY: u8 = 0x25;
    pub const UNLOCK: u8 = 0x26;
    pub const DISPLAYS: u8 = 0x13;
    pub const SCREEN_LOCKED: u8 = 0x14;
    pub const POINTER_POS: u8 = 0x15;
    pub const UNLOCK_RESULT: u8 = 0x16;
    pub const CLIPBOARD: u8 = 0x30;
    pub const PING: u8 = 0x31;
    pub const PONG: u8 = 0x32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HelloStatus {
    Ok = 0,
    BadPassword = 1,
    BadVersion = 2,
    /// Another client is already connected; one at a time.
    Busy = 3,
    /// The person at the server declined (or didn't answer) the
    /// "Allow this connection?" prompt.
    Denied = 4,
    /// The server's screen is locked and can't be shared until someone
    /// unlocks it there (Ubuntu: the desktop allows no remote control of
    /// its lock screen).
    Locked = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PixelFormat {
    Rgb565 = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Encoding {
    Raw = 0,
    Lz4 = 1,
    Solid = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Button {
    Left = 0,
    Right = 1,
    Middle = 2,
    Back = 3,
    Forward = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ClipFormat {
    Text = 1,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileData {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub encoding: Encoding,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Os {
    Unknown = 0,
    Windows = 1,
    MacOs = 2,
    Linux = 3,
}

impl Os {
    pub const fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Unknown
        }
    }
}

/// One monitor, in the server's desktop coordinates (physical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayInfo {
    pub x: i32,
    pub y: i32,
    pub width: u16,
    pub height: u16,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    Hello {
        version: u16,
        /// The client's key-exchange message (see `secure`). The PIN itself
        /// is never sent.
        pake: Vec<u8>,
        /// The client's operating system, so the server can map Ctrl/Cmd.
        os: Os,
    },
    /// Server's key-exchange message, in reply to `Hello`.
    PakeReply {
        pake: Vec<u8>,
    },
    /// First encrypted message from the client: proves it has the key.
    KeyConfirm,
    HelloAck {
        status: HelloStatus,
        width: u16,
        height: u16,
        format: PixelFormat,
    },
    Frame {
        frame_id: u32,
        tiles: Vec<TileData>,
    },
    Resize {
        width: u16,
        height: u16,
    },
    /// The remote mouse pointer's shape. `width == 0` means hidden.
    Cursor {
        hot_x: u16,
        hot_y: u16,
        width: u16,
        height: u16,
        /// RGBA8, `width * height * 4` bytes.
        rgba: Vec<u8>,
    },
    /// Server → client: the pointer moved at the server itself (not by
    /// this client), in pixels of the monitor being shown.
    PointerPos {
        x: u16,
        y: u16,
    },
    FrameAck {
        frame_id: u32,
    },
    PointerMove {
        x: u16,
        y: u16,
    },
    PointerButton {
        button: Button,
        down: bool,
    },
    Wheel {
        dx: i16,
        dy: i16,
    },
    Key {
        hid_usage: u16,
        down: bool,
    },
    /// Server → client: the server's monitors and which one is being shown.
    Displays {
        current: u8,
        list: Vec<DisplayInfo>,
    },
    /// Server → client: the server's screen is locked (or unlocked again).
    /// While locked, the OS ignores injected input. `can_unlock`: the server
    /// can still unlock it with a password from the client (`Unlock`; a Mac
    /// with Screen Sharing on).
    ScreenLocked {
        locked: bool,
        can_unlock: bool,
    },
    /// Client → server: unlock the locked screen with this password. Only
    /// ever sent inside the encrypted session.
    Unlock {
        password: String,
    },
    /// Server → client: how `Unlock` went.
    UnlockResult {
        result: UnlockOutcome,
    },
    /// Client → server: show monitor `index` from the `Displays` list.
    SelectDisplay {
        index: u8,
    },
    Clipboard {
        format: ClipFormat,
        data: Vec<u8>,
    },
    Ping {
        nanos: u64,
    },
    Pong {
        nanos: u64,
    },
}

/// The outcome of an `Unlock` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UnlockOutcome {
    /// The password was typed at the lock screen.
    Done = 0,
    WrongPassword = 1,
    /// Screen Sharing is off (or refused us), so nothing can type there.
    NoScreenSharing = 2,
    Failed = 3,
}

impl UnlockOutcome {
    fn from_u8(v: u8) -> UnlockOutcome {
        match v {
            0 => UnlockOutcome::Done,
            1 => UnlockOutcome::WrongPassword,
            2 => UnlockOutcome::NoScreenSharing,
            _ => UnlockOutcome::Failed,
        }
    }
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Little-endian cursor over a payload.
struct Rd<'a> {
    b: &'a [u8],
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if self.b.len() < n {
            return Err(bad("message truncated"));
        }
        let (a, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(a)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn i16(&mut self) -> io::Result<i16> {
        Ok(i16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.b)
    }
    fn done(&self) -> io::Result<()> {
        if self.b.is_empty() {
            Ok(())
        } else {
            Err(bad("trailing bytes in message"))
        }
    }
}

impl Msg {
    pub fn type_byte(&self) -> u8 {
        use ty::*;
        match self {
            Msg::Hello { .. } => HELLO,
            Msg::HelloAck { .. } => HELLO_ACK,
            Msg::PakeReply { .. } => PAKE_REPLY,
            Msg::KeyConfirm => KEY_CONFIRM,
            Msg::Frame { .. } => FRAME,
            Msg::Resize { .. } => RESIZE,
            Msg::Cursor { .. } => CURSOR,
            Msg::FrameAck { .. } => FRAME_ACK,
            Msg::PointerMove { .. } => POINTER_MOVE,
            Msg::PointerButton { .. } => POINTER_BUTTON,
            Msg::Wheel { .. } => WHEEL,
            Msg::Key { .. } => KEY,
            Msg::Displays { .. } => DISPLAYS,
            Msg::SelectDisplay { .. } => SELECT_DISPLAY,
            Msg::ScreenLocked { .. } => SCREEN_LOCKED,
            Msg::Unlock { .. } => UNLOCK,
            Msg::UnlockResult { .. } => UNLOCK_RESULT,
            Msg::PointerPos { .. } => POINTER_POS,
            Msg::Clipboard { .. } => CLIPBOARD,
            Msg::Ping { .. } => PING,
            Msg::Pong { .. } => PONG,
        }
    }

    /// Appends the payload (without length or type byte) to `out`.
    pub fn encode_payload(&self, out: &mut Vec<u8>) {
        match self {
            Msg::Hello { version, pake, os } => {
                let pw = &pake[..pake.len().min(255)];
                out.extend_from_slice(&crate::MAGIC);
                out.extend_from_slice(&version.to_le_bytes());
                out.push(pw.len() as u8);
                out.extend_from_slice(pw);
                out.push(*os as u8);
            }
            Msg::PakeReply { pake } => out.extend_from_slice(pake),
            Msg::KeyConfirm => {}
            Msg::HelloAck {
                status,
                width,
                height,
                format,
            } => {
                out.push(*status as u8);
                out.extend_from_slice(&width.to_le_bytes());
                out.extend_from_slice(&height.to_le_bytes());
                out.push(*format as u8);
            }
            Msg::Frame { frame_id, tiles } => {
                out.extend_from_slice(&frame_id.to_le_bytes());
                out.extend_from_slice(&(tiles.len() as u16).to_le_bytes());
                for t in tiles {
                    out.extend_from_slice(&t.x.to_le_bytes());
                    out.extend_from_slice(&t.y.to_le_bytes());
                    out.extend_from_slice(&t.w.to_le_bytes());
                    out.extend_from_slice(&t.h.to_le_bytes());
                    out.push(t.encoding as u8);
                    out.extend_from_slice(&(t.data.len() as u32).to_le_bytes());
                    out.extend_from_slice(&t.data);
                }
            }
            Msg::Resize { width, height } => {
                out.extend_from_slice(&width.to_le_bytes());
                out.extend_from_slice(&height.to_le_bytes());
            }
            Msg::Cursor {
                hot_x,
                hot_y,
                width,
                height,
                rgba,
            } => {
                for v in [hot_x, hot_y, width, height] {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                out.extend_from_slice(rgba);
            }
            Msg::FrameAck { frame_id } => out.extend_from_slice(&frame_id.to_le_bytes()),
            Msg::PointerMove { x, y } | Msg::PointerPos { x, y } => {
                out.extend_from_slice(&x.to_le_bytes());
                out.extend_from_slice(&y.to_le_bytes());
            }
            Msg::PointerButton { button, down } => {
                out.push(*button as u8);
                out.push(*down as u8);
            }
            Msg::Wheel { dx, dy } => {
                out.extend_from_slice(&dx.to_le_bytes());
                out.extend_from_slice(&dy.to_le_bytes());
            }
            Msg::Key { hid_usage, down } => {
                out.extend_from_slice(&hid_usage.to_le_bytes());
                out.push(*down as u8);
            }
            Msg::Displays { current, list } => {
                out.push(*current);
                out.push(list.len().min(255) as u8);
                for d in list.iter().take(255) {
                    out.extend_from_slice(&d.x.to_le_bytes());
                    out.extend_from_slice(&d.y.to_le_bytes());
                    out.extend_from_slice(&d.width.to_le_bytes());
                    out.extend_from_slice(&d.height.to_le_bytes());
                    out.push(d.primary as u8);
                }
            }
            Msg::SelectDisplay { index } => out.push(*index),
            Msg::ScreenLocked { locked, can_unlock } => {
                out.push(*locked as u8 | (*can_unlock as u8) << 1)
            }
            Msg::Unlock { password } => out.extend_from_slice(password.as_bytes()),
            Msg::UnlockResult { result } => out.push(*result as u8),
            Msg::Clipboard { format, data } => {
                out.push(*format as u8);
                out.extend_from_slice(data);
            }
            Msg::Ping { nanos } | Msg::Pong { nanos } => {
                out.extend_from_slice(&nanos.to_le_bytes())
            }
        }
    }

    /// Decodes a message from its type byte and payload.
    pub fn decode(ty_byte: u8, payload: &[u8]) -> io::Result<Msg> {
        use ty::*;
        let mut r = Rd { b: payload };
        let m = match ty_byte {
            HELLO => {
                if r.take(4)? != crate::MAGIC {
                    return Err(bad("bad magic"));
                }
                let version = r.u16()?;
                let n = r.u8()? as usize;
                let pake = r.take(n)?.to_vec();
                // Version 1 clients don't send the OS byte.
                let os = match r.rest().first() {
                    Some(1) => Os::Windows,
                    Some(2) => Os::MacOs,
                    Some(3) => Os::Linux,
                    _ => Os::Unknown,
                };
                Msg::Hello { version, pake, os }
            }
            PAKE_REPLY => Msg::PakeReply {
                pake: r.rest().to_vec(),
            },
            KEY_CONFIRM => Msg::KeyConfirm,
            HELLO_ACK => {
                let status = match r.u8()? {
                    0 => HelloStatus::Ok,
                    1 => HelloStatus::BadPassword,
                    2 => HelloStatus::BadVersion,
                    3 => HelloStatus::Busy,
                    4 => HelloStatus::Denied,
                    5 => HelloStatus::Locked,
                    _ => return Err(bad("unknown hello status")),
                };
                let width = r.u16()?;
                let height = r.u16()?;
                let format = match r.u8()? {
                    1 => PixelFormat::Rgb565,
                    _ => return Err(bad("unknown pixel format")),
                };
                Msg::HelloAck {
                    status,
                    width,
                    height,
                    format,
                }
            }
            FRAME => {
                let frame_id = r.u32()?;
                let n = r.u16()? as usize;
                let mut tiles = Vec::with_capacity(n);
                for _ in 0..n {
                    let x = r.u16()?;
                    let y = r.u16()?;
                    let w = r.u16()?;
                    let h = r.u16()?;
                    let encoding = match r.u8()? {
                        0 => Encoding::Raw,
                        1 => Encoding::Lz4,
                        2 => Encoding::Solid,
                        _ => return Err(bad("unknown tile encoding")),
                    };
                    let len = r.u32()? as usize;
                    let data = r.take(len)?.to_vec();
                    tiles.push(TileData {
                        x,
                        y,
                        w,
                        h,
                        encoding,
                        data,
                    });
                }
                Msg::Frame { frame_id, tiles }
            }
            RESIZE => Msg::Resize {
                width: r.u16()?,
                height: r.u16()?,
            },
            CURSOR => {
                let (hot_x, hot_y, width, height) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
                let rgba = r.rest().to_vec();
                if rgba.len() != width as usize * height as usize * 4 {
                    return Err(bad("cursor size mismatch"));
                }
                Msg::Cursor {
                    hot_x,
                    hot_y,
                    width,
                    height,
                    rgba,
                }
            }
            FRAME_ACK => Msg::FrameAck { frame_id: r.u32()? },
            POINTER_MOVE => Msg::PointerMove {
                x: r.u16()?,
                y: r.u16()?,
            },
            POINTER_POS => Msg::PointerPos {
                x: r.u16()?,
                y: r.u16()?,
            },
            POINTER_BUTTON => {
                let button = match r.u8()? {
                    0 => Button::Left,
                    1 => Button::Right,
                    2 => Button::Middle,
                    3 => Button::Back,
                    4 => Button::Forward,
                    _ => return Err(bad("unknown button")),
                };
                Msg::PointerButton {
                    button,
                    down: r.u8()? != 0,
                }
            }
            WHEEL => Msg::Wheel {
                dx: r.i16()?,
                dy: r.i16()?,
            },
            KEY => Msg::Key {
                hid_usage: r.u16()?,
                down: r.u8()? != 0,
            },
            DISPLAYS => {
                let current = r.u8()?;
                let n = r.u8()?;
                let mut list = Vec::with_capacity(n as usize);
                for _ in 0..n {
                    list.push(DisplayInfo {
                        x: r.u32()? as i32,
                        y: r.u32()? as i32,
                        width: r.u16()?,
                        height: r.u16()?,
                        primary: r.u8()? != 0,
                    });
                }
                Msg::Displays { current, list }
            }
            SELECT_DISPLAY => Msg::SelectDisplay { index: r.u8()? },
            SCREEN_LOCKED => {
                let f = r.u8()?;
                Msg::ScreenLocked {
                    locked: f & 1 != 0,
                    can_unlock: f & 2 != 0,
                }
            }
            UNLOCK => Msg::Unlock {
                password: String::from_utf8(r.rest().to_vec())
                    .map_err(|_| bad("password is not UTF-8"))?,
            },
            UNLOCK_RESULT => Msg::UnlockResult {
                result: UnlockOutcome::from_u8(r.u8()?),
            },
            CLIPBOARD => {
                let format = match r.u8()? {
                    1 => ClipFormat::Text,
                    _ => return Err(bad("unknown clipboard format")),
                };
                Msg::Clipboard {
                    format,
                    data: r.rest().to_vec(),
                }
            }
            PING => Msg::Ping { nanos: r.u64()? },
            PONG => Msg::Pong { nanos: r.u64()? },
            _ => return Err(bad("unknown message type")),
        };
        r.done()?;
        Ok(m)
    }
}
