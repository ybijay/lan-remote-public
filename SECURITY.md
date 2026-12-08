# Security

lan-remote lets one computer see and control another, so this page explains
how it protects that, and where its limits are. The code is open so that you
can check all of this yourself; the key exchange and encryption are in
`crates/proto/src/secure.rs`, and the wire format is in
[PROTOCOL.md](PROTOCOL.md).

## What protects a session

- **The PIN is never sent.** Both computers turn the PIN into a shared
  session key with SPAKE2, a password-authenticated key exchange. Someone
  watching the network sees nothing they could use to work out the PIN or the
  key, even after the session.
- **Everything after the key exchange is encrypted and authenticated**
  (ChaCha20-Poly1305): the screen, keyboard, mouse, clipboard, and a Mac
  password typed to unlock a Mac.
- **Guessing is slowed down.** PIN checks take turns, machine-wide. Each wrong
  PIN in a row holds up the next check: 1 second for the first two, then 2,
  4, 8 and so on, up to a minute. A right PIN resets this. From the third
  wrong PIN in a row, the sharing computer's log names the address it came
  from.
- **The person at the computer decides.** When sharing from the app, the
  shared computer asks "Allow this connection?" after the PIN checks out, and
  shows a red bar naming the viewer, with a Disconnect button, for the whole
  session. The bar can't be turned off.
- **One viewer at a time.** Others are told the computer is busy.

## Locked computers

- **Mac:** nobody can click Allow on a locked Mac, so a viewer with the right
  PIN gets in without that question, but sees only the lock screen: no mouse,
  keyboard or clipboard until it unlocks the Mac with the Mac's own password.
  lan-remote passes that password to the Mac's own Screen Sharing over the
  Mac's internal loopback connection, never over the network in the clear.
  If someone unlocks the Mac in person instead, the viewer is disconnected.
  When the session ends, the Mac locks again.
- **Windows:** only the optional unattended service (installed by an
  administrator) can reach the lock screen. If the viewer saw the lock or
  sign-in screen during a session, the PC locks again when the viewer leaves.
  The service doesn't ask "Allow?", because nobody may be there; it still
  shows the red bar.

## What is stored, and where

- **Remembered PINs are never stored in plain text.** A Mac keeps them in the
  user's login Keychain. Windows encrypts them for the Windows user with DPAPI
  (`%APPDATA%\lan-remote\saved-pins.txt`).
- **The Windows service** stores a SHA-256 hash of its PIN in
  `C:\ProgramData\lan-remote\service.conf`, readable only by SYSTEM and
  administrators. That hash is enough to connect, so treat the file like the
  PIN itself.
- **Logs** record connections, addresses and outcomes ("ok", "wrong
  password"), never PINs or passwords, and never their length.

## Limits, and how to use it safely

- **It is made for your own network.** Don't forward its port (47000) from
  your router to the internet. Use it on networks you trust, such as your
  home network.
- **Pick a longer PIN for anything left running.** Guessing is slowed down,
  but a 4-digit PIN still has only 10,000 possibilities. For the unattended
  Windows service, or a Mac that can be unlocked remotely, use 8 or more
  characters.
- **macOS 27 unlock** uses Screen Sharing's older VNC password, which is
  weak (at most 8 characters, DES). It is only used over the Mac's own
  loopback connection, but Screen Sharing also accepts it from the network,
  so it stays opt-in and the docs explain the trade-off.
- **Don't type a PIN on a command line** (`--password`). Other programs on
  that computer can see command lines. Let the app ask for it instead.
- lan-remote hasn't had an independent security audit.

## Reporting a problem

If you find a security problem, please report it privately. On GitHub, use
**Security → Report a vulnerability** on this repository. Please don't open a
public issue for it. You'll get a reply as soon as possible.
