<p align="center">
  <img src="docs/icon.png" width="128" height="128" alt="lan-remote icon">
</p>

<h1 align="center">lan-remote</h1>

<p align="center">
  <b>See and control your other computer at home: Mac, Windows or Ubuntu, in any direction.</b><br>
  No accounts, no cloud, no subscription. Your screen never leaves your home network.<br>
  <i>Completely free, and made with ♥ for developers and anyone with more than one computer at home.</i>
</p>

<p align="center">
  <a href="https://github.com/ybijay/lan-remote-public/raw/main/downloads/lan-remote-mac.zip"><b>Download for Mac</b></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/ybijay/lan-remote-public/raw/main/downloads/lan-remote-windows.zip"><b>Download for Windows</b></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/ybijay/lan-remote-public/raw/main/downloads/lan-remote-linux.tar.gz"><b>Download for Ubuntu</b></a>
  &nbsp;·&nbsp;
  <a href="https://ybijay.github.io/lan-remote-public/">Website</a>
  &nbsp;·&nbsp;
  <a href="#source-code">Source code</a>
</p>

---

## The problem

Most homes have a mix of computers: a Windows PC in the study, a MacBook on
the couch, maybe an old laptop running Ubuntu in the corner. Reaching one
from the other should be simple, but the usual options don't fit:

- **Cloud remote-desktop tools** need an account, often a subscription, and
  send your connection through someone else's servers, even when both
  computers sit three metres apart.
- **Windows Remote Desktop** can't be hosted on Windows Home, and can't show a Mac.
- **macOS Screen Sharing** is built for Mac to Mac.
- **VNC** works everywhere, but is usually slow, and often unencrypted
  unless you set it up carefully.

## What lan-remote does

lan-remote is one small app for Mac, Windows and Ubuntu. Run it on two computers on
the same home network, type the other computer's address and a PIN, and you
see its screen and use its mouse and keyboard. That's it.

- **Any direction:** between any two of Windows, Mac and Ubuntu, either way.
- **Local only:** computers talk directly over your Wi-Fi or cable. No internet,
  accounts, relay servers or sign-ups.
- **Private and encrypted:** the PIN is never sent over the network. Both sides
  turn it into a session key, and everything after that is encrypted.
- **You stay in control:** the shared computer asks **"Allow this connection?"**
  first, and shows a red bar for the whole session with a **Disconnect** button.
- **Unlocks a locked Mac:** type the Mac's password in the viewer and it unlocks,
  then locks again when you disconnect. A Mac whose screen has gone dark wakes up
  when you connect.
- **Remembers your computers:** pick one from a list, by a name you give it
  ("study PC"), with its PIN remembered and stored encrypted.
- **Fast:** only the parts of the screen that change are sent, compressed.
- **Feels local:** keyboard shortcuts (Alt+Tab, Cmd+Tab, the Windows key) go to
  the other computer. Ctrl and Cmd are swapped automatically between Mac and Windows,
  so copy and paste work as you'd expect. The text clipboard is shared both ways.
- **Nothing to install:** a single app per computer, with no admin rights needed.
- **Open source:** every line is here to read and build yourself. MIT license.

## Download

| | File | Requirements |
|---|---|---|
| **Mac** | [lan-remote-mac.zip](https://github.com/ybijay/lan-remote-public/raw/main/downloads/lan-remote-mac.zip) | macOS 11 or later, Intel or Apple silicon. Signed and notarized by Apple. |
| **Windows** | [lan-remote-windows.zip](https://github.com/ybijay/lan-remote-public/raw/main/downloads/lan-remote-windows.zip) | Windows 10 or 11, 64-bit. |
| **Ubuntu** | [lan-remote-linux.tar.gz](https://github.com/ybijay/lan-remote-public/raw/main/downloads/lan-remote-linux.tar.gz) | Ubuntu with its standard desktop (GNOME), 64-bit Intel/AMD. Tested on Ubuntu 26.04. New in 0.2.2. |

Version 0.2.2. **Both computers need the same version.** The version is shown
in every lan-remote window's title (and at the top of the Mac's menu-bar item).

**New in 0.2.2:** Ubuntu, both viewing and sharing. And a fix for everyone: a
key or mouse button still held down when a session ends (Ctrl, say) is now
released on the shared computer, instead of staying stuck there.

## Install and first run

### Mac

1. Open the downloaded zip, then drag **lan-remote** into your **Applications** folder.
   On a standard (non-administrator) account, use the Applications folder inside
   your home folder instead: see [Standard account or administrator?](#standard-account-or-administrator).
2. Open **lan-remote** from Applications. A small window opens on
   **Connect to another computer**.
3. On recent macOS, the first connection asks whether lan-remote may
   **find devices on your local network**. Click **Allow**, or it can't reach
   the other computer.
4. The first time, macOS asks you to allow lan-remote under **Accessibility**.
   Allow it in **System Settings → Privacy & Security → Accessibility**. It's needed
   so that shortcuts like Cmd+Tab reach the other computer, and so a viewer can
   use this Mac's mouse and keyboard when you share it.

To **share this Mac**, also turn on lan-remote under
**System Settings → Privacy & Security → Screen & System Audio Recording**.
Then quit lan-remote from its menu-bar item and open it again.

To be able to **unlock this Mac from the other computer**, also turn on
**System Settings → General → Sharing → Screen Sharing** once (this needs an
administrator). Click **ⓘ** next to it and check that your user is allowed under
**Allow access for**. See [Unlock a locked Mac](#unlock-a-locked-mac).

### Windows

1. Unzip the download anywhere, for example on your Desktop. There's nothing to install.
2. Double-click **lan-remote.exe**.
3. If Windows shows **"Windows protected your PC"**, click **More info**, then
   **Run anyway**. This appears because the app isn't signed with a paid Windows
   certificate. It appears once.
4. The first time you **share** this PC, Windows Firewall asks about network
   access. Click **Allow**. Without it, nobody can connect.

### Ubuntu

1. Open a terminal in the folder with the download and run:
   ```
   tar xzf lan-remote-linux.tar.gz && lan-remote-linux/install.sh
   ```
   It installs for your user only (into `~/.local`), with no `sudo`. Remove it
   again with `lan-remote-linux/install.sh --uninstall`.
2. Open **lan-remote** from your app list (press the Super key, type lan-remote).
3. The first time someone connects to this computer, Ubuntu itself asks
   **"Allow remote interaction?"**. Click **Share**, with "remember" left on.
   After that, lan-remote asks its own **"Allow this connection?"** instead.
4. **If Ubuntu's firewall is on** (it is on some installs), the other computer
   only sees "timed out". Allow lan-remote once in a terminal, ideally only
   for your home network, for example:
   ```
   sudo ufw allow from 192.168.1.0/24 to any port 47000 proto tcp
   ```
   lan-remote's sharing window says when the firewall is on.

## How to use it

lan-remote opens on **Connect to another computer**. Its
**Share this computer…** button (**Share this Mac…** on a Mac) switches to
sharing, and back. Next time it opens on whichever you used last.

### Share a computer (let someone see and control it)

1. Click **Share this computer…**, choose a PIN (8 or more characters is safer)
   and click **Start sharing**. lan-remote remembers it, stored encrypted. Next
   time it shows the PIN masked, like `••••ab`: leave the box empty to keep it,
   or type a new one.
2. lan-remote shows this computer's address, such as `192.168.1.23`.
   - **Windows:** in a small "Sharing this computer" window.
   - **Mac:** click **lan-remote** at the right end of the menu bar, near the clock.
   - **Ubuntu:** click the small monitor icon in the top bar, next to Wi-Fi and
     power. (Without Ubuntu's AppIndicators extension, a small window shows it instead.)
3. Give the other person that address and your PIN.
4. When they connect, you're asked **"Allow this connection?"**. Allow it only if
   you expect them. No answer within 30 seconds counts as no.
5. A red bar shows at the top of the screen for as long as someone is connected.
   Click **Disconnect** on it to end the session. On Ubuntu, the top-bar icon
   turns red instead (and Ubuntu shows its own sharing indicator); **Disconnect**
   is in its menu.

To switch to viewing another computer from a Mac that's sharing, choose
**Stop sharing and connect to another computer…** in its menu-bar item.

To stop sharing: **Stop sharing** in the small window (Windows), **Quit** in
the menu-bar item (Mac), or **Stop sharing** in the top-bar icon's menu (Ubuntu).

### View and control another computer

1. On the start window, type the other computer's address and its PIN. You can
   also give it a name, such as "study PC".
2. Click **Connect**. A window opens with the other computer's screen.
3. Close the window to disconnect.

Next time, pick the computer from the address list (the last 8 are kept). Its
name and PIN fill in by themselves. PINs are stored encrypted: in your Keychain
on a Mac, encrypted for your Windows user on Windows, and in your keyring on
Ubuntu. A PIN that turns out to be wrong is forgotten.

| Shortcut in the viewer | What it does |
|---|---|
| **Ctrl+Alt+Enter** | Full screen on and off |
| **Ctrl+Alt+← / →** | Switch between the other computer's monitors |

On Ubuntu, the desktop keeps a few system shortcuts (the Super key, Alt+Tab) for
itself, so from an Ubuntu viewer they act on Ubuntu, not the other computer.

### Unlock a locked Mac

When the Mac you're viewing is locked, type its password in the viewer and press
**Return**. A panel at the bottom of the window shows a dot for each character,
says **"Unlocking the Mac..."**, and turns red if the password was wrong. If the
lock screen shows a list of users, click yours first.

- It needs **Screen Sharing** turned on once on that Mac (see [Install](#mac)).
  macOS lets only its own Screen Sharing type at the lock screen, so lan-remote
  on the Mac hands the password to it, on the Mac itself.
- Nobody is at a locked Mac to click **Allow**, so the viewer gets in with the PIN
  but can only see the lock screen: no mouse, keyboard or clipboard until it
  unlocks the Mac with the Mac's password. If someone unlocks it at the Mac
  instead, the viewer is disconnected.
- When you disconnect, the Mac locks again.
- Someone must be **signed in** on the Mac with lan-remote sharing, locked or not.
  At the login window, after a restart or a log out, lan-remote isn't running,
  so nothing can connect.
- **macOS 27 needs one more step,** because there Screen Sharing ignores typing
  at the lock screen unless it signs in with its VNC password. On that Mac:
  In **System Settings → General → Sharing**, click **ⓘ** next to Screen
  Sharing (or Remote Management), turn on **VNC viewers may control screen
  with password**, and set that password to **the same as your lan-remote
  sharing PIN**. That's all: lan-remote uses its remembered sharing PIN to sign
  in. Unlocking then takes about 8 to 9 seconds, and the viewer shows
  "Unlocking the Mac..." meanwhile. That VNC password is an older, weaker kind
  (only its first 8 characters count), so use a PIN you use nowhere else.
  Without this step, unlock that Mac at the Mac itself. macOS 15 and earlier
  don't need it. (If you saved a VNC password in Terminal for 0.2.0, lan-remote
  now uses it as its sharing PIN.)
- **Remote Management instead of Screen Sharing?** Then your user must be allowed
  there too: click its **ⓘ** and allow all users, or your user with
  **Observe** and **Control**. Otherwise the viewer says the password is wrong,
  even when it's right.

## Security and privacy

- **The PIN never travels over the network.** Both computers turn it into a
  shared session key with a password-authenticated key exchange (SPAKE2). Someone
  watching the network can't learn the PIN or test guesses offline.
- **Everything is encrypted** with ChaCha20-Poly1305 after that.
- **Nothing leaves your network.** lan-remote connects directly from one computer
  to the other, on TCP port 47000. There are no servers, accounts or telemetry.
- **The person at the shared computer decides:** they're asked before anyone
  connects, they see a red bar during the whole session, and they can end it with
  one click. A locked Mac has nobody to ask, so there the viewer needs the PIN
  *and* the Mac's password before it can do anything.
- **Guessing is slowed down.** After a couple of wrong PINs, each further wrong
  PIN makes the next try wait longer, up to a minute, however many connections
  someone uses.
- **Remembered PINs are stored encrypted,** never as plain text.
- **The Mac password** (for unlocking) travels only inside the encrypted session
  and is never stored.
- **One viewer at a time**, and a computer either shares or views, never both,
  so screens can't loop inside each other.

The details, including what is stored where and the limits, are in
[SECURITY.md](SECURITY.md).

## Standard account or administrator?

A standard (non-administrator) account, such as many work computers have, can
view another computer without any help. Sharing may need an
administrator once, the first time. Here is what changes, and what can be reached when nobody is
signed in.

**Windows**

| | Standard account | Administrator account |
|---|---|---|
| View another computer | ✅ Yes | ✅ Yes |
| Share this PC while you're signed in | ✅ Yes, but the first time, Windows Firewall needs an administrator to click **Allow** (or IT to allow it). Until then nobody can connect. | ✅ Yes. Click **Allow** in the firewall prompt once. |
| Control windows that run as administrator, and admin prompts (UAC) | ❌ No | ❌ Not with the normal app |
| Reach the PC at its lock or sign-in screen | ❌ No | ✅ With the optional service below (one-time setup) |

**Mac**

| | Standard account | Administrator account |
|---|---|---|
| Install | Into the **Applications** folder inside your home folder (press Shift+Cmd+H in Finder; make the folder if it isn't there). The main Applications folder needs an administrator. | Into **Applications** |
| View another computer | ✅ Yes, no administrator needed. Cmd+Tab and similar shortcuts stay on your Mac unless **Accessibility** is allowed, which may ask for an administrator. | ✅ Yes |
| Share this Mac | ✅ Yes. The first time, macOS asks once for an administrator's name and password; after that, the remaining permission prompts (**Screen & System Audio Recording**, **Accessibility**) just need **Allow**. | ✅ Yes. Turn both on once. |
| Unlock the Mac at its lock screen | ✅ Yes, once an administrator turns on **Screen Sharing** (and on macOS 27 its VNC password) | ✅ Yes. Turn on **Screen Sharing** once (macOS 27: also its VNC password). |
| Reach the Mac at the login window, after a restart | ❌ No: someone has to be signed in | ❌ No |

There's no service on a Mac. Tested with a standard account on macOS 27, with a
fresh install. On a company-managed Mac, IT can turn these permissions off for
everyone.

**Ubuntu**

| | Standard account | Administrator account |
|---|---|---|
| Install | ✅ Yes. `install.sh` installs into your home folder, no `sudo`. | ✅ Yes, the same way |
| View another computer | ✅ Yes. The Super key and Alt+Tab stay on your Ubuntu computer. | ✅ Yes |
| Share this computer | ✅ Yes. The first time someone connects, Ubuntu asks once to allow remote interaction. If Ubuntu's firewall (ufw) is on, an administrator has to allow port 47000 once (see [Install on Ubuntu](#ubuntu)). | ✅ Yes. If the firewall is on, run the `sudo ufw allow …` command once. |
| Reach it at its lock screen or login screen | ❌ No: Ubuntu lets no app control them | ❌ Not with lan-remote. Ubuntu's own **Remote Login** can (an administrator turns it on): see [Locked or signed-out Ubuntu](#locked-or-signed-out-ubuntu). |

**Using it on a work computer?** Check your company's rules first. Company-managed
computers can block apps that aren't on an approved list, keep these permissions
turned off, block incoming connections, or simply not allow remote-control
software. If lan-remote won't start or nobody can connect, ask your IT team.

## Optional: unattended access to a Windows PC

Normally someone at the shared PC has to start sharing and click Allow. If you
want to reach your own PC at any time, including at its lock screen and sign-in
screen, you can install lan-remote as a Windows service. This is the only part
that needs an administrator, once.

In a Command Prompt opened with **Run as administrator**, in the folder with
lan-remote.exe:

```
lan-remote.exe install-service
```

It asks for a PIN twice (shown as `*`; use a long one). It copies the app to
`C:\Program Files\lan-remote`, stores only a hash of the PIN, allows it through
the firewall on private networks, and starts with Windows. There's no "Allow"
question in this mode, but the red bar still shows during every session. If the
viewer unlocked the PC, it locks again when the viewer leaves. Task Manager shows
two processes, **lan-remote-service** and **lan-remote-agent** (the part that
shows the screen); that's expected. To remove it:

```
lan-remote.exe uninstall-service
```

## Locked or signed-out Ubuntu

Ubuntu allows no app to see or control its lock screen or login screen; it
pauses the picture and ignores remote input there. So:

- While someone is connected, lan-remote keeps Ubuntu from locking itself when
  idle. Locking it by hand still works (the viewer then shows a frozen picture
  until it's unlocked at the computer).
- Connecting to a locked Ubuntu says right away that it's locked.
- To reach a locked or signed-out Ubuntu, use Ubuntu's own **Remote Login**
  (Settings → System → Remote Desktop). It speaks RDP: from Windows use
  **Remote Desktop Connection**, from a Mac Microsoft's free **Windows App**
  (Mac App Store). If Ubuntu's firewall is on, allow port 3389 the same way.

## Troubleshooting

**"Could not connect"**
- Check that both computers are on the same network, and that the address
  matches what the shared computer shows.
- On Windows, make sure lan-remote is allowed in Windows Firewall, for the type
  of network you're on (Private or Public).
- A VPN on either computer can block local connections. Pause it and try again.
- **"Timed out" when connecting to Ubuntu:** Ubuntu's firewall is blocking it.
  See step 4 of [Install: Ubuntu](#ubuntu).

**"Wrong PIN"**: type the PIN chosen on the shared computer. After several wrong
tries, connecting takes longer each time (up to a minute); that's the protection
against guessing.

**"That computer runs a different version"**: install the same version of
lan-remote on both computers.

**"That computer's screen is locked"**: an Ubuntu computer is locked. Unlock it
there, or see [Locked or signed-out Ubuntu](#locked-or-signed-out-ubuntu). (A
0.2.1 viewer shows "unknown hello status" instead: update it.)

**"That computer is busy"**: someone else is already viewing it, or lan-remote is
open there to view another computer. One direction at a time.

**The Mac shows ⚠ next to lan-remote in the menu bar**: Screen Recording or
Accessibility is still off for lan-remote. Turn both on in System Settings →
Privacy & Security, then quit and reopen lan-remote.

**The viewer says Screen Sharing is off**: turn on System Settings → General →
Sharing → **Screen Sharing** on that Mac, then type the password again.

**The viewer says the password is wrong, but it's right**: check Caps Lock, and
that the keyboard layout matches the Mac's. In Screen Sharing's settings (ⓘ),
check that your user is allowed under **Allow access for**.

## Known limits

- Works on the local network only. It isn't meant to cross the internet.
- Text clipboard only. No file transfer or sound yet.
- Ctrl+Alt+Del can't be sent. Windows admin prompts (UAC) can only be controlled
  when the optional service is installed.
- One viewer per computer at a time.
- A Mac can't be reached at its login window (after a restart or log out),
  only while someone is signed in.
- Ubuntu can't be reached at its lock or login screen with lan-remote (use
  Ubuntu's Remote Login). Sharing an Ubuntu computer doesn't share its
  clipboard yet. Tested with Ubuntu's standard GNOME desktop on Wayland.
- On macOS 27, unlocking from the viewer needs Screen Sharing's VNC password set up
  (see [Unlock a locked Mac](#unlock-a-locked-mac)).

## Free, and made with love

lan-remote is completely free. It was built with love, by a developer for
developers, and for anyone with more than one computer at home who just wants
them to talk to each other. No ads, no accounts, no subscriptions, no tracking.

## Source code

All of lan-remote's source code is in this repository, so you can read exactly
what it does before you run it, or build it yourself:

```
cargo build --release
```

[DEVELOP.md](DEVELOP.md) explains the layout, how to build the Mac app and the
Ubuntu package, and the details; [PROTOCOL.md](PROTOCOL.md) describes the network protocol, and
[SECURITY.md](SECURITY.md) how sessions are protected. The ready-to-run apps are
in `downloads/`. Found a security problem? Please report it privately (see
SECURITY.md).

## About

lan-remote is written in Rust. It was designed and developed by
[Bijay Yerra](https://github.com/ybijay) together with Claude, Anthropic's AI
assistant. The app says so too: "by Bijay, built with Claude", next to its version.

© 2026 Bijay Yerra. Released under the [MIT license](LICENSE).
