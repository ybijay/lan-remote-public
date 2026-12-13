# lan-remote: building and developing

This is the developer guide. For what the app does and the downloads, see
[README.md](README.md); for how it keeps sessions private, see
[SECURITY.md](SECURITY.md).

Fast, LAN-only remote desktop for Windows and macOS, in any direction:
Windows → Windows, Mac → Mac, Windows → Mac and Mac → Windows.

- Connect by IP address. No internet, accounts or relay servers.
- 16-bit colour, changed 64×64 tiles only, LZ4-compressed, over one TCP connection.
- Mouse, keyboard and two-way text clipboard.
- A PIN on the server, never sent over the network: both sides turn it into
  a session key (SPAKE2), and the whole session is encrypted
  (ChaCha20-Poly1305), so others on the network can't watch, type or guess
  the PIN from what they capture.
- The person at the server is asked **"Allow this connection?"** before
  anyone can view it (not for the unattended service, where nobody may be
  there; `--no-prompt` turns it off).

## Layout

| Crate | What it is |
|-------|-----------|
| `crates/proto` | Wire protocol, tile encoder/decoder, pixel conversion. Shared by everything. |
| `crates/server` | The sharing side (library): captures the screen, injects input. OS backends in `src/platform/`, command line in `src/cli.rs`. |
| `crates/client` | The `lan-remote` app: its start window, the viewer (connects, draws the remote screen, sends input), and `lan-remote share`. |
| `assets` | The app icon and the script that draws it. |

The protocol is documented in [PROTOCOL.md](PROTOCOL.md).

## Privacy: you always see a session

While someone is connected, the server machine shows a red bar at the top
of its main screen naming the computer that is viewing and controlling it,
with a **Disconnect** button. The bar can't be turned off, and it is kept out
of the picture sent to the viewer.

## Staying reachable

While the server runs, its computer does not go to sleep on its own (the
display can still turn off and the screen can lock), so it stays reachable.
Close the server to let it sleep normally. A locked Mac can be unlocked from
the viewer (see below); a locked PC only with the optional service.

## Unattended access (optional, Windows)

Lets a viewer reach this PC at any time, including at the lock and sign-in
screens, and type the Windows password there. Windows only allows that for a
system service, so this one part needs an administrator **once**:

```
lan-remote.exe install-service        (Run as administrator; asks for a long PIN)
lan-remote.exe uninstall-service      (Run as administrator)
```

Let it ask for the PIN rather than passing `--password <PIN>`: on the command
line, the PIN would be visible to other programs and kept in the shell's history.

It copies the app to `C:\Program Files\lan-remote` (as `lan-remote-service.exe` and `lan-remote-agent.exe`, the service and the part that shows your screen; `lanr-server.exe` before 0.2.1), stores only a hash of
the PIN in `C:\ProgramData\lan-remote` (readable only by administrators), opens the port in the firewall for
private networks, and starts with Windows. The red session bar still shows
whenever someone is connected, and if the viewer saw the lock or sign-in
screen during the session, the PC locks again when the viewer leaves.
Logs: `C:\ProgramData\lan-remote\*.log`.
While someone is viewing this PC, its own client won't start, and while its
client is open, viewers are refused, so loops still can't form.

## Safety rules

- **One viewer at a time.** While one computer is connected, others are told
  the server is busy.
- **Never server and client on the same computer.** Viewing your own screen,
  directly or through a chain that leads back, nests the picture endlessly.
  The app can share or view, never both, and refuses to start one while the
  other is running on that computer (only the headless `--bench` test mode
  and `--test-pattern` are exempt).

## One app

There is one app, **lan-remote** (`lan-remote.exe` on Windows,
`lan-remote.app` on a Mac). Started without arguments it opens a small start
window on **Connect to another computer** (address and PIN). The address is a
dropdown of the last 8 computers connected to, each with its PIN remembered
and an optional name typed in the **Name** box (e.g. "office Mac"): the list
shows "office Mac (192.168.1.20)", the viewer's title shows the name, and
picking one (or typing its name) fills in its name and PIN. A wrong PIN is
forgotten. Its **Share this
computer…** button switches to sharing: choose a PIN and click **Start
sharing**. That PIN is remembered too, and next time the window shows it
masked (`••••ab`): leave the box empty to keep it or type a new one. The
window opens on whichever was used last. Every window shows the version and
the commit it was built from (e.g. `0.2.1 (ac8bf12)`): in the title bar on
Windows, under the text on a Mac, and at the top of the Mac's menu-bar item;
`lan-remote --version` prints it too. Both computers need the same version.

Remembered PINs are never written in plain text: a Mac keeps them in the
login Keychain (written and read through `/usr/bin/security`, so macOS
doesn't ask, even at the lock screen; the sharing PIN is `lan-remote-vnc`,
the viewer's are `lan-remote-viewer` with the address as the account), and
Windows encrypts them for the Windows user with DPAPI
(`%APPDATA%\lan-remote\saved-pins.txt`; addresses in
`recent-servers.txt`).

While sharing, Windows shows a small window with the address to connect to,
who is connected, **Disconnect** and **Stop sharing**; a Mac shows a
**lan-remote** item at the right of the menu bar instead (**●** while someone
is connected, **⚠** if macOS blocks Screen Recording or Accessibility).

It also takes arguments:

```
lan-remote share [--port 47000] [--fps 60]     (asks for the PIN)
lan-remote 192.168.1.50                        (asks for the PIN)
```

The PIN is typed at a hidden prompt. `--password <pin>` still works for
quick tests, but anything on a command line can be seen by other programs on
that computer, so don't use it for a real PIN.

- **Ctrl+Alt+Enter** in the viewer toggles full screen.
- **Ctrl+Alt+Right / Ctrl+Alt+Left** switch between the remote computer's monitors (when it has more than one). The title bar shows which one you are on.
- Copy on one side, paste on the other (text).
- The remote screen is shown 1:1, or scaled down to fit when the window is smaller.

## Use it (Windows)

Download the latest build from the **Actions** tab (artifact
`lan-remote-windows`) and unzip it on both machines. No install and no admin
rights are needed. Double-click `lan-remote.exe`. When you share for the
first time, Windows Firewall asks: allow it on **Private networks**.

## Use it (Ubuntu / Linux)

Ubuntu views and controls a Windows PC, a Mac or another Ubuntu, and can
share itself.
`sh linux/make-package.sh` builds `target/linux/lan-remote-linux.tar.gz`
(needs Rust, a C compiler and clang, plus `libpipewire-0.3-dev`); unpack it and run
`lan-remote-linux/install.sh`, which puts the app in `~/.local/bin` and an
entry in the app list, with no admin. The viewer window works on Wayland and
X11 (the window libraries are loaded at run time, so building needs no
desktop packages). The start window uses zenity (part of the Ubuntu
desktop); saved PINs go to the desktop keyring (Secret Service) and are
not remembered at all without one. Wayland keeps system shortcuts (Super,
Alt+Tab) for the desktop, so on Linux they stay local. Sharing goes through the
desktop's RemoteDesktop + ScreenCast portals (`platform/linux_portal.rs`,
D-Bus via zbus): the picture arrives as a PipeWire stream
(`platform/linux_pw.rs`, needs `libpipewire-0.3-dev` and clang to build,
only libpipewire at run time, which every Ubuntu desktop has), input goes
back as portal Notify calls with evdev codes. The first session shows
Ubuntu's own permission dialog; its restore token is kept in
`~/.config/lan-remote/remote-desktop-token` (mode 600) so later sessions
start without it, and lan-remote's own Allow question is asked instead.
Not yet: clipboard (Wayland keeps it per app; the portal's Clipboard
interface is the route), the lock and login screens (not possible through
the portal).

## Use it (Mac)

`sh macos/make-app.sh` builds `target/mac/lan-remote.app` (add `--universal`
for Intel + Apple Silicon) plus `lan-remote-mac.zip` with a first-run guide.
The first time, allow **lan-remote** under System Settings → Privacy &
Security → **Accessibility** (viewing and sharing) and **Screen Recording**
(sharing), then reopen it. No admin account is needed. With a "Developer ID
Application" certificate in the keychain the app is signed with it, and
`LANR_NOTARY_PROFILE=<notarytool profile>` also notarizes it, so it opens on
any Mac without warnings and keeps its permissions across updates. Create
that profile once, in the Mac's own Terminal (not over ssh, where the
keychain is locked), with an app-specific password from appleid.apple.com:
`xcrun notarytool store-credentials lanr-notary --apple-id <Apple ID>
--team-id <team id>` (it asks for the password). A build that is only signed
opens on the Mac that built it but is blocked on other Macs. Without
one it is signed ad-hoc and macOS asks for the permissions again after each
rebuild. From Terminal, `target/release/lan-remote share` and
`target/release/lan-remote <ip>` work too (then Terminal needs the
permissions).

**Unlocking a locked Mac:** macOS blocks typed keys at its lock screen for
every app except its own Screen Sharing, so turn on System Settings →
General → Sharing → **Screen Sharing** once on the Mac. Then, while viewing
that Mac and it is locked, type its password in the viewer and press Return:
lan-remote on the Mac signs in to its own Screen Sharing over loopback as the
logged-in user and types the password at the lock screen (protocol v6). The
password crosses the network only inside lan-remote's encrypted session.
Nobody can answer "Allow this connection?" on a locked Mac, so while it is
locked a viewer with the PIN gets in without that question, but only as far
as the lock screen: no mouse, keyboard or clipboard until it unlocks the Mac
with the Mac's password. If someone unlocks it at the Mac instead, that
viewer is disconnected. When the session ends, the Mac locks again.
On macOS 27, Screen Sharing ignores keys from a viewer signed in with a
Mac account while the screen is locked. Opt in to the older VNC password
instead: turn on "VNC viewers may control screen with password" (Screen
Sharing's or Remote Management's ⓘ) and set that password to the same as the
lan-remote sharing PIN (Screen Sharing uses at most its first 8 characters).
The unlock signs in with the remembered sharing PIN as the VNC password,
which gets Screen Sharing's own login window; it types the Mac password
there, and once more at the real lock screen (only if it is still locked).
If Screen Sharing turns that password down, it signs in with the account as
before. The VNC password is weak (8 characters, DES) and reachable from the
network, so it stays opt-in.
If Remote Management is on instead of Screen Sharing, the user must be
allowed there too (its ⓘ: All users, or the user with Observe and Control);
otherwise Screen Sharing refuses the sign-in and the viewer says "wrong
password" even for the right one (the log gives Screen Sharing's reason).
This needs someone logged in on the Mac with lan-remote sharing (locked or
not). At the login window, after a restart or a log out, lan-remote isn't
running, so nothing can connect.

Between a Mac and a PC, Ctrl and Cmd are swapped automatically so Ctrl+C on
Windows is Cmd+C on the Mac and the other way round (`--no-swap` on the
server turns this off).

Tip: don't view a machine that is itself showing the client (for example
through VNC). The screens nest forever and the load can stall a slower Mac.

### Known limits for now

- Primary monitor only.
- Because nothing runs as admin, the server cannot control windows that run as
  admin (including UAC prompts), and it can't see the lock screen.
- Windows shortcuts like Alt+Tab, Alt+F4 and the Windows key act on the client
  machine, not the remote one. Capturing them is planned for step 4.
- Ctrl+Alt+Del cannot be sent.

## Releases

Push a tag like `v0.1.0` and the build workflow attaches
`lan-remote-windows.zip` (one exe, nothing to install) and
`lan-remote-mac.zip` (universal app, ad-hoc signed) to a GitHub release,
each with a `FIRST-RUN.txt`. For a Mac zip that opens without warnings,
build it on a Mac with the Developer ID certificate (see above). Unsigned
Windows exes show "Windows protected your PC" once (More info, Run anyway).

## Develop

You need [Rust](https://rustup.rs) (stable). On Windows, the MSVC
toolchain (Visual Studio Build Tools with "Desktop development with C++");
on a Mac, the Xcode command line tools (`xcode-select --install`).

```
cargo test --workspace
cargo build --release
```

That gives `target/release/lan-remote` (`lan-remote.exe` on Windows), the
same program as the downloads. On a Mac, `sh macos/make-app.sh` wraps it
into `lan-remote.app` (see "Use it (Mac)").

`lan-remote share --test-pattern` streams a synthetic
screen on any OS, and `lan-remote <ip> --bench 5` measures
frame rate without a window. Both are handy for checking the network path.

`python3 assets/make-icons.py` redraws the icon files (needs Pillow).
