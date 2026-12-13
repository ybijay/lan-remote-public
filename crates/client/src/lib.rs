//! lan-remote client connection: handshake, framebuffer updates, and input sending.
//! The window (`main.rs`) runs on top of this.

use lanr_proto::secure::{is_decrypt_error, pin_secret, OpenReader, Pake, SealWriter};
use lanr_proto::tile::Framebuffer;
use lanr_proto::wire::{read_msg, write_msg};
use lanr_proto::*;
use std::io::{self, BufReader, BufWriter, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub mod keys;

/// Sends messages to the server. Cheap to clone and share with the UI thread.
#[derive(Clone)]
pub struct Sender {
    w: Arc<Mutex<BufWriter<SealWriter<TcpStream>>>>,
}

impl Sender {
    pub fn send(&self, m: &Msg) -> io::Result<()> {
        let mut w = self.w.lock().unwrap();
        write_msg(&mut *w, m)?;
        w.flush()
    }
}

fn version_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "that computer runs a different version of lan-remote (this one is {}): \
             install the same version on both",
            lanr_proto::app_version()
        ),
    )
}

/// What happened after reading one message.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The framebuffer changed (a frame was applied, or the screen was resized).
    Redraw,
    /// The server's clipboard changed.
    Clipboard(String),
    Pong(u64),
    /// The remote pointer changed shape. `width == 0` means hidden.
    Cursor {
        hot_x: u16,
        hot_y: u16,
        width: u16,
        height: u16,
        rgba: Vec<u8>,
    },
    /// The server's screen was locked or unlocked. `can_unlock`: the server
    /// takes a password to unlock it (`Msg::Unlock`).
    ScreenLocked {
        locked: bool,
        can_unlock: bool,
    },
    /// How an `Msg::Unlock` request went.
    UnlockResult(lanr_proto::UnlockOutcome),
    /// Someone at the server moved its pointer here (remote pixels).
    PointerPos(u16, u16),
    /// The server's monitors and which one is being shown.
    Displays {
        current: u8,
        list: Vec<DisplayInfo>,
    },
}

pub struct Connection {
    reader: BufReader<OpenReader<TcpStream>>,
    pub sender: Sender,
    /// Shared with the UI thread, which draws it.
    pub fb: Arc<Mutex<Framebuffer>>,
}

/// Parses `host`, `host:port`, or `ip:port`, defaulting to port 47000.
pub fn resolve(target: &str) -> io::Result<SocketAddr> {
    let with_port = if target.parse::<SocketAddr>().is_ok()
        || target
            .rsplit_once(':')
            .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        target.to_string()
    } else {
        format!("{target}:{DEFAULT_PORT}")
    };
    with_port
        .to_socket_addrs()?
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "address did not resolve"))
}

impl Connection {
    pub fn connect(addr: SocketAddr, password: &str) -> io::Result<Connection> {
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))?;
        stream.set_nodelay(true)?;
        // Key exchange from the PIN (the PIN itself is never sent).
        let (pake, mine) = Pake::start(&pin_secret(password));
        write_msg(
            &mut &stream,
            &Msg::Hello {
                version: VERSION,
                pake: mine,
                os: Os::current(),
            },
        )?;
        let theirs = match read_msg(&mut &stream) {
            Ok(Msg::PakeReply { pake }) => pake,
            Ok(Msg::HelloAck {
                status: HelloStatus::BadVersion,
                ..
            }) => return Err(version_error()),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected reply to Hello",
                ))
            }
            // Older servers can't read this Hello and just hang up.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(version_error()),
            Err(e) => return Err(e),
        };
        let keys = pake.finish(&theirs)?;
        let mut reader = BufReader::with_capacity(
            256 * 1024,
            OpenReader::new(stream.try_clone()?, &keys.server_to_client),
        );
        let sender = Sender {
            w: Arc::new(Mutex::new(BufWriter::with_capacity(
                16 * 1024,
                SealWriter::new(stream, &keys.client_to_server),
            ))),
        };
        sender.send(&Msg::KeyConfirm)?;
        let wrong_pin = || io::Error::new(io::ErrorKind::PermissionDenied, "wrong password");
        // The server may wait for the person there to click Allow.
        let reply = match read_msg(&mut reader) {
            Err(e) if is_decrypt_error(&e) => return Err(wrong_pin()),
            r => r?,
        };
        match reply {
            Msg::HelloAck {
                status: HelloStatus::Ok,
                width,
                height,
                ..
            } => Ok(Connection {
                reader,
                sender,
                fb: Arc::new(Mutex::new(Framebuffer::new(width, height))),
            }),
            Msg::HelloAck {
                status: HelloStatus::BadPassword,
                ..
            } => Err(wrong_pin()),
            Msg::HelloAck {
                status: HelloStatus::Busy,
                ..
            } => Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                "that computer is busy: someone is already viewing it, or lan-remote is open \
                 there to view another computer (one direction at a time)",
            )),
            Msg::HelloAck {
                status: HelloStatus::Denied,
                ..
            } => Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "the person at that computer declined (or didn't answer) the connection",
            )),
            Msg::HelloAck {
                status: HelloStatus::Locked,
                ..
            } => Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "that computer's screen is locked, and it can't be controlled remotely until \
                 someone unlocks it there (Ubuntu doesn't allow it). Unlock it, then connect again",
            )),
            Msg::HelloAck { status, .. } => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("server refused: {status:?}"),
            )),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected HelloAck",
            )),
        }
    }

    /// Blocks for the next server message and applies it.
    pub fn next_event(&mut self) -> io::Result<Event> {
        loop {
            match read_msg(&mut self.reader)? {
                Msg::Frame { frame_id, tiles } => {
                    {
                        let mut fb = self.fb.lock().unwrap();
                        for t in &tiles {
                            fb.apply(t)?;
                        }
                    }
                    self.sender.send(&Msg::FrameAck { frame_id })?;
                    return Ok(Event::Redraw);
                }
                Msg::Resize { width, height } => {
                    *self.fb.lock().unwrap() = Framebuffer::new(width, height);
                    return Ok(Event::Redraw);
                }
                Msg::Clipboard {
                    format: ClipFormat::Text,
                    data,
                } => {
                    if let Ok(s) = String::from_utf8(data) {
                        return Ok(Event::Clipboard(s));
                    }
                }
                Msg::Cursor {
                    hot_x,
                    hot_y,
                    width,
                    height,
                    rgba,
                } => {
                    return Ok(Event::Cursor {
                        hot_x,
                        hot_y,
                        width,
                        height,
                        rgba,
                    })
                }
                Msg::Displays { current, list } => return Ok(Event::Displays { current, list }),
                Msg::ScreenLocked { locked, can_unlock } => {
                    return Ok(Event::ScreenLocked { locked, can_unlock })
                }
                Msg::UnlockResult { result } => return Ok(Event::UnlockResult(result)),
                Msg::PointerPos { x, y } => return Ok(Event::PointerPos(x, y)),
                Msg::Ping { nanos } => self.sender.send(&Msg::Pong { nanos })?,
                Msg::Pong { nanos } => return Ok(Event::Pong(nanos)),
                other => eprintln!(
                    "ignoring unexpected message type 0x{:02x}",
                    other.type_byte()
                ),
            }
        }
    }
}
