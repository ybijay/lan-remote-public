//! Length-prefixed framing over any `Read`/`Write` (normally a `TcpStream`).

use crate::{Msg, MAX_MSG_LEN};
use std::io::{self, Read, Write};

/// Encodes `msg` with its length prefix and writes it in one call.
pub fn write_msg<W: Write>(w: &mut W, msg: &Msg) -> io::Result<()> {
    let mut buf = Vec::with_capacity(64);
    buf.extend_from_slice(&[0; 4]);
    buf.push(msg.type_byte());
    msg.encode_payload(&mut buf);
    let len = (buf.len() - 4) as u32;
    buf[..4].copy_from_slice(&len.to_le_bytes());
    w.write_all(&buf)
}

/// Reads one message. Returns `UnexpectedEof` when the peer closes cleanly.
pub fn read_msg<R: Read>(r: &mut R) -> io::Result<Msg> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len == 0 || len > MAX_MSG_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "bad message length",
        ));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Msg::decode(buf[0], &buf[1..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    fn roundtrip(m: Msg) {
        let mut buf = Vec::new();
        write_msg(&mut buf, &m).unwrap();
        let back = read_msg(&mut buf.as_slice()).unwrap();
        assert_eq!(m, back);
    }

    #[test]
    fn all_messages_roundtrip() {
        roundtrip(Msg::Hello {
            version: VERSION,
            pake: vec![1, 2, 3],
            os: Os::MacOs,
        });
        roundtrip(Msg::PakeReply { pake: vec![9; 33] });
        roundtrip(Msg::KeyConfirm);
        roundtrip(Msg::HelloAck {
            status: HelloStatus::Denied,
            width: 0,
            height: 0,
            format: PixelFormat::Rgb565,
        });
        roundtrip(Msg::HelloAck {
            status: HelloStatus::Ok,
            width: 1920,
            height: 1080,
            format: PixelFormat::Rgb565,
        });
        roundtrip(Msg::Frame {
            frame_id: 7,
            tiles: vec![
                TileData {
                    x: 0,
                    y: 0,
                    w: 64,
                    h: 64,
                    encoding: Encoding::Solid,
                    data: vec![0x1f, 0x00],
                },
                TileData {
                    x: 64,
                    y: 0,
                    w: 2,
                    h: 1,
                    encoding: Encoding::Raw,
                    data: vec![1, 2, 3, 4],
                },
            ],
        });
        roundtrip(Msg::Resize {
            width: 2560,
            height: 1440,
        });
        roundtrip(Msg::Cursor {
            hot_x: 1,
            hot_y: 2,
            width: 2,
            height: 1,
            rgba: vec![1, 2, 3, 4, 5, 6, 7, 8],
        });
        roundtrip(Msg::Displays {
            current: 1,
            list: vec![
                DisplayInfo {
                    x: 0,
                    y: 0,
                    width: 3840,
                    height: 2160,
                    primary: true,
                },
                DisplayInfo {
                    x: -1280,
                    y: 100,
                    width: 1280,
                    height: 720,
                    primary: false,
                },
            ],
        });
        roundtrip(Msg::SelectDisplay { index: 1 });
        roundtrip(Msg::ScreenLocked {
            locked: true,
            can_unlock: true,
        });
        roundtrip(Msg::ScreenLocked {
            locked: true,
            can_unlock: false,
        });
        roundtrip(Msg::Unlock {
            password: "pässword 1".into(),
        });
        roundtrip(Msg::UnlockResult {
            result: crate::msg::UnlockOutcome::WrongPassword,
        });
        roundtrip(Msg::PointerPos { x: 1919, y: 7 });
        roundtrip(Msg::FrameAck { frame_id: 9 });
        roundtrip(Msg::PointerMove { x: 100, y: 200 });
        roundtrip(Msg::PointerButton {
            button: Button::Right,
            down: true,
        });
        roundtrip(Msg::Wheel { dx: 0, dy: -120 });
        roundtrip(Msg::Key {
            hid_usage: 0x04,
            down: false,
        });
        roundtrip(Msg::Clipboard {
            format: ClipFormat::Text,
            data: "héllo".as_bytes().to_vec(),
        });
        roundtrip(Msg::Ping { nanos: u64::MAX });
        roundtrip(Msg::Pong { nanos: 1 });
    }

    #[test]
    fn rejects_garbage() {
        assert!(read_msg(&mut [0u8, 0, 0, 0].as_slice()).is_err());
        assert!(read_msg(&mut [2u8, 0, 0, 0, 0x99, 0].as_slice()).is_err());
        // FrameAck with a missing byte.
        assert!(read_msg(&mut [4u8, 0, 0, 0, 0x20, 1, 2, 3].as_slice()).is_err());
    }
}
