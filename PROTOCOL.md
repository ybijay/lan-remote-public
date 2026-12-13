# lan-remote wire protocol (version 6)

LAN-only remote desktop. One TCP connection per session. The PIN is never
sent: both sides derive a session key from it with SPAKE2, and everything
after the key exchange is encrypted and authenticated (ChaCha20-Poly1305).

## Transport

- TCP, default port **47000**. Both sides set `TCP_NODELAY`.
- Every message is framed as:

  ```
  u32  length   (little-endian; counts the type byte + payload)
  u8   type
  ...  payload
  ```

- All integers are little-endian. Coordinates are in pixels of the server monitor being shown.
- Maximum message length is 64 MiB; anything larger closes the connection.

## Handshake

1. Client sends `Hello` (plain), carrying its SPAKE2 message.
2. Server replies `PakeReply` (plain) with its SPAKE2 message, or
   `HelloAck` status 2 if the versions differ.
3. Both finish SPAKE2 (Ed25519 group, symmetric mode, identity
   `"lan-remote v4"`, password = SHA-256 of the PIN). HKDF-SHA256 of the
   shared secret with info `"lan-remote c2s"` / `"lan-remote s2c"` gives
   one 32-byte key per direction.
4. From here on each direction is a stream of records:
   `u32 length` (LE, ciphertext incl. 16-byte tag, at most 256 KiB + 16)
   `+ ChaCha20-Poly1305(ciphertext)`, nonce = record counter (u64 LE, then
   4 zero bytes), no associated data. The decrypted records form a byte
   stream carrying the usual framed messages.
5. Client sends `KeyConfirm`. If the server can't decrypt it (wrong PIN),
   it waits 1 s and sends `HelloAck` status 1 with its key; the client can't
   decrypt that either, and reports a wrong PIN.
6. The server may ask the person there "Allow this connection?" (up to
   30 s), then sends `HelloAck`. If `status != 0` it closes the connection.
7. Server sends `Displays` and a full `Frame` (every tile), then only
   changed tiles.

| 0x01 | Hello | C → S | `magic[4]="LANR"`, `u16 version=6`, `u8 pake_len`, `pake[pake_len]` (SPAKE2 message), `u8 os` (0 unknown, 1 Windows, 2 macOS, 3 Linux) |
| 0x03 | PakeReply | S → C | SPAKE2 message (rest of payload) |
| 0x04 | KeyConfirm | C → S | empty; first encrypted message |
| 0x02 | HelloAck | S → C | `u8 status` (0 ok, 1 bad password, 2 bad version, 3 busy: another client is connected, 4 declined at the server, 5 the server's screen is locked and it can't be controlled until someone unlocks it there: an Ubuntu server, new in 0.2.2), `u16 width`, `u16 height`, `u8 pixel_format` (1 = RGB565) |

## Screen updates (server → client)

| Type | Name | Payload |
|-----:|------|---------|
| 0x10 | Frame | `u32 frame_id`, `u16 tile_count`, then `tile_count` tiles |
| 0x11 | Resize | `u16 width`, `u16 height` (client reallocates; a full Frame follows) |
| 0x14 | ScreenLocked | `u8 flags`: bit 0 = the server's screen is locked (injected input is ignored until it is unlocked); bit 1 = it can be unlocked from the client with `Unlock` (a Mac with Screen Sharing on). Bit 1 is new in version 6 |
| 0x16 | UnlockResult | `u8 result` (0 the password was typed at the lock screen, 1 wrong password, 2 Screen Sharing is off, 3 failed), in reply to `Unlock`. New in version 6 |
| 0x15 | PointerPos | `u16 x`, `u16 y`: the pointer was moved at the server itself (by its mouse, not by this client), in pixels of the monitor being shown. The client shows it there until its own mouse moves. New in version 5 |
| 0x13 | Displays | `u8 current`, `u8 count`, then per monitor `i32 x`, `i32 y`, `u16 width`, `u16 height`, `u8 primary`; sent after HelloAck and after each switch |
| 0x12 | Cursor | `u16 hot_x`, `u16 hot_y`, `u16 width`, `u16 height`, `rgba[width*height*4]`; sent when the pointer shape changes, `width = 0` means hidden |

Each tile:

```
u16 x, u16 y, u16 w, u16 h
u8  encoding      0 = raw RGB565, 1 = LZ4-compressed RGB565, 2 = solid colour
u32 data_len
u8  data[data_len]
```

- Tiles are 64×64 pixels, smaller at the right and bottom edges.
- RGB565 pixels are `u16` little-endian: `rrrrrggg gggbbbbb`.
- `solid` data is a single `u16` colour.
- LZ4 data is in `lz4_flex` block format with the uncompressed size prepended
  (`compress_prepend_size`).

### Flow control

The server keeps at most **2** frames in flight. The client sends `FrameAck`
after drawing each frame. This keeps latency low: when the network or client
is slow, the server skips intermediate screens instead of queueing them.

## Input (client → server)

| Type | Name | Payload |
|-----:|------|---------|
| 0x20 | FrameAck | `u32 frame_id` |
| 0x21 | PointerMove | `u16 x`, `u16 y` (absolute) |
| 0x22 | PointerButton | `u8 button` (0 left, 1 right, 2 middle, 3 back, 4 forward), `u8 down` |
| 0x23 | Wheel | `i16 dx`, `i16 dy` (120 = one notch; positive dy = scroll up) |
| 0x24 | Key | `u16 hid_usage`, `u8 down` |
| 0x25 | SelectDisplay | `u8 index` into the last `Displays` list; the server replies with Resize, a full Frame and Displays |
| 0x26 | Unlock | UTF-8 password (the rest of the payload). Only valid while `ScreenLocked` says the screen can be unlocked. A Mac server signs in to its own Screen Sharing over loopback as the logged-in user (RFB security type 30) and types the password at the lock screen, so the password only crosses the network inside this encrypted session. New in version 6 |

Keys use **USB HID usage IDs** (keyboard page 0x07) so the same code means the
same physical key on Windows and macOS. Each server maps them to its native
codes (Windows virtual-key / scan code, macOS `CGKeyCode`). When exactly one side is a
Mac (known from `Hello.os`), the server swaps Ctrl ↔ Cmd/Win so each person
keeps their usual shortcuts (`lan-remote share --no-swap` turns this off).

## Shared messages (either direction)

| Type | Name | Payload |
|-----:|------|---------|
| 0x30 | Clipboard | `u8 format` (1 = UTF-8 text), `data` (rest of message) |
| 0x31 | Ping | `u64 nanos` (sender's clock) |
| 0x32 | Pong | `u64 nanos` (echoed) |

Each side watches its local clipboard and sends `Clipboard` when it changes.
On receive it sets the local clipboard and remembers the value so it does not
echo it back.
