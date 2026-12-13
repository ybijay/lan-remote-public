//! Unlocking a locked Mac from the viewer.
//!
//! macOS ignores keys injected by apps at its lock screen; only its own
//! Screen Sharing can type there. So the server talks RFB (VNC) to Screen
//! Sharing on this same Mac, over loopback, signs in with Apple's
//! Diffie-Hellman authentication (RFB security type 30) as the logged-in
//! user, and types the password at the lock screen. The password reaches
//! this Mac inside lan-remote's encrypted session and never crosses the
//! network in the clear: the RFB keystrokes only travel over 127.0.0.1.
//!
//! Type 30 in short: the server sends a generator, a prime and its public
//! key; the client sends 128 bytes of credentials (user name in the first
//! 64, password in the last 64, each NUL-terminated, the rest random),
//! AES-128-ECB encrypted with MD5(shared secret), followed by its own
//! public key.
//!
//! macOS 27 ignores keys from a viewer signed in that way while the screen
//! is locked. A viewer signed in with the older VNC password (type 2) still
//! can: Screen Sharing first gives it a login window of its own; signing in
//! there moves it onto the real screen, still locked, where typing the
//! password again unlocks it. So when the user saved that VNC password for
//! lan-remote (opt-in, see `saved_vnc_password`), it unlocks that way.

use num_bigint::BigUint;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Screen Sharing's port.
pub const PORT: u16 = 5900;

const SEC_ARD: u8 = 30;
const SEC_VNC: u8 = 2;

/// The Keychain item holding the Screen Sharing VNC password, if the user
/// saved one for lan-remote.
pub const VNC_KEYCHAIN_SERVICE: &str = crate::secrets::SHARE_SERVICE;

/// Why the sign-in stopped when Screen Sharing turned the VNC password
/// down (the unlock then signs in with the account instead).
const VNC_REFUSED: &str = "Screen Sharing's VNC password is not the sharing PIN";

#[derive(Debug, PartialEq, Eq)]
pub enum UnlockError {
    /// Nothing listens on the port: Screen Sharing is off.
    NoScreenSharing,
    /// Screen Sharing refused the user name and password.
    WrongPassword,
    Failed(String),
}

impl From<io::Error> for UnlockError {
    fn from(e: io::Error) -> Self {
        UnlockError::Failed(e.to_string())
    }
}

/// Whether Screen Sharing is listening on this computer.
pub fn available() -> bool {
    TcpStream::connect_timeout(&local(), Duration::from_millis(500)).is_ok()
}

/// Whether a locked screen here can be unlocked this way: a Mac with
/// Screen Sharing on.
pub fn supported() -> bool {
    cfg!(target_os = "macos") && current_user().is_some() && available()
}

/// Unlocks the lock screen for the session's user, for the viewer. Waits a
/// moment after a wrong password, so guessing is slow.
pub fn unlock_session(password: &str) -> lanr_proto::UnlockOutcome {
    use lanr_proto::UnlockOutcome as O;
    if !cfg!(target_os = "macos") {
        return O::Failed;
    }
    let Some(user) = current_user() else {
        return O::Failed;
    };
    let result = unlock(&user, password);
    // A trace for troubleshooting: the outcome only, nothing about the
    // password.
    note(&match &result {
        Ok(u) => format!("unlock as {user}: ok ({} sign-in)", u.route),
        Err(UnlockError::WrongPassword) => format!("unlock as {user}: wrong password"),
        Err(UnlockError::NoScreenSharing) => format!("unlock as {user}: Screen Sharing is off"),
        Err(UnlockError::Failed(e)) => format!("unlock as {user}: failed: {e}"),
    });
    match result {
        Ok(u) => {
            // Screen Sharing accepting the password doesn't mean the lock
            // screen got it (macOS 27 can ignore the keys): check.
            if !wait_unlocked(Duration::from_secs(8)) {
                note("typed the password, but this Mac is still locked");
                return O::Failed;
            }
            hold(u.conn);
            O::Done
        }
        Err(UnlockError::WrongPassword) => {
            std::thread::sleep(Duration::from_secs(2));
            O::WrongPassword
        }
        Err(UnlockError::NoScreenSharing) => O::NoScreenSharing,
        Err(UnlockError::Failed(_)) => O::Failed,
    }
}

/// Waits up to `limit` for the lock screen to go away.
fn wait_unlocked(limit: Duration) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::time::Instant;
        let end = Instant::now() + limit;
        loop {
            if !crate::platform::macos::screen_locked() {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = limit;
        true
    }
}

/// Appends a line to ~/Library/Logs/lan-remote.log (a Mac app started from
/// Finder has nowhere else to write). Elsewhere only to standard error.
pub fn note(line: &str) {
    if !cfg!(target_os = "macos") {
        eprintln!("{line}");
        return;
    }
    eprintln!("{line}");
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let path = std::path::Path::new(&home).join("Library/Logs/lan-remote.log");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = writeln!(f, "[{secs}] {line}");
    }
}

fn local() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], PORT))
}

/// The Screen Sharing connection that unlocked the screen. macOS locks the
/// screen again as soon as that connection closes (it was locked when it
/// connected), so it stays open, idle, for the rest of the lan-remote
/// session. `release` closes it: the Mac then locks again, as it was.
static HELD: std::sync::Mutex<Option<TcpStream>> = std::sync::Mutex::new(None);

fn hold(conn: TcpStream) {
    if let Some(old) = HELD.lock().unwrap().replace(conn) {
        let _ = old.shutdown(std::net::Shutdown::Both);
    }
}

/// Closes the connection kept by an unlock, if any (end of the lan-remote
/// session). macOS then locks the screen again.
pub fn release() {
    if let Some(conn) = HELD.lock().unwrap().take() {
        let _ = conn.shutdown(std::net::Shutdown::Both);
    }
}

/// A Screen Sharing connection that typed the password.
pub struct Unlocked {
    /// Must stay open while the screen should stay unlocked.
    pub conn: TcpStream,
    /// Whether Screen Sharing sent its first picture before the typing.
    pub viewed: bool,
    /// How it signed in: "account" (type 30) or "vnc" (type 2).
    pub route: &'static str,
}

/// Unlocks this Mac's lock screen by typing `password` through Screen
/// Sharing, signed in as `user`.
pub fn unlock(user: &str, password: &str) -> Result<Unlocked, UnlockError> {
    // Only macOS 27 and later need the VNC route. On older ones the account
    // sign-in types at the lock screen fine, and a VNC try that fails first
    // (Screen Sharing's VNC password isn't the PIN) makes Screen Sharing
    // turn down the account sign-in that follows.
    let vnc = if needs_vnc_route(macos_major()) {
        saved_vnc_password()
    } else {
        None
    };
    let name = vnc.as_ref().and_then(|_| full_name());
    unlock_at(
        local(),
        user,
        password,
        vnc.as_deref(),
        name.as_deref(),
        Duration::from_millis(1500),
        &screen_still_locked,
    )
}

/// Whether this macOS ignores keys from an account sign-in at the lock
/// screen (macOS 27 does; 15 and 26 don't). Unknown counts as yes.
fn needs_vnc_route(major: Option<u32>) -> bool {
    major.is_none_or(|m| m >= 27)
}

/// This Mac's macOS major version, e.g. 27.
fn macos_major() -> Option<u32> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(out.stdout)
        .ok()?
        .trim()
        .split('.')
        .next()?
        .parse()
        .ok()
}

fn screen_still_locked() -> bool {
    #[cfg(target_os = "macos")]
    return crate::platform::macos::screen_locked();
    #[cfg(not(target_os = "macos"))]
    return false;
}

/// The Screen Sharing VNC password ("VNC viewers may control screen with
/// password"), as far as lan-remote knows it: the sharing PIN remembered
/// in the Keychain (see `secrets`). The user sets Screen Sharing's VNC
/// password to that same PIN for unlocking to work on macOS 27; if they
/// didn't, Screen Sharing turns it down and the unlock signs in the other
/// way.
pub fn saved_vnc_password() -> Option<String> {
    crate::secrets::saved_share_pin()
}

/// The logged-in user's full name, as the login window lists it.
fn full_name() -> Option<String> {
    let out = std::process::Command::new("/usr/bin/id")
        .arg("-F")
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let n = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !n.is_empty()).then_some(n)
}

/// The logged-in user's short name.
pub fn current_user() -> Option<String> {
    ["USER", "LOGNAME"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|u| !u.is_empty()))
        .or_else(|| {
            let home = std::env::var_os("HOME")?;
            Some(
                std::path::Path::new(&home)
                    .file_name()?
                    .to_str()?
                    .to_string(),
            )
        })
}

fn read_n(s: &mut TcpStream, n: usize) -> io::Result<Vec<u8>> {
    let mut b = vec![0; n];
    s.read_exact(&mut b)?;
    Ok(b)
}

fn read_u8(s: &mut TcpStream) -> io::Result<u8> {
    Ok(read_n(s, 1)?[0])
}

fn read_u16(s: &mut TcpStream) -> io::Result<u16> {
    let b = read_n(s, 2)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

fn read_u32(s: &mut TcpStream) -> io::Result<u32> {
    let b = read_n(s, 4)?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// A failure reason string, if the server sends one (RFB 3.8).
fn read_reason(s: &mut TcpStream) -> String {
    match read_u32(s) {
        Ok(n) if n <= 4096 => read_n(s, n as usize)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// `v` as exactly `len` big-endian bytes.
fn be_bytes(v: &BigUint, len: usize) -> Vec<u8> {
    let b = v.to_bytes_be();
    let mut out = vec![0; len.saturating_sub(b.len())];
    out.extend_from_slice(&b[b.len().saturating_sub(len)..]);
    out
}

fn random(n: usize) -> Result<Vec<u8>, UnlockError> {
    let mut b = vec![0; n];
    getrandom::getrandom(&mut b).map_err(|e| UnlockError::Failed(e.to_string()))?;
    Ok(b)
}

/// The 128 bytes of type-30 credentials, before encryption.
fn credentials(user: &str, password: &str) -> Result<[u8; 128], UnlockError> {
    if user.len() > 63 || password.len() > 63 {
        return Err(UnlockError::Failed(
            "the user name or password is too long for Screen Sharing".into(),
        ));
    }
    let mut c = [0u8; 128];
    c.copy_from_slice(&random(128)?);
    c[..user.len()].copy_from_slice(user.as_bytes());
    c[user.len()] = 0;
    c[64..64 + password.len()].copy_from_slice(password.as_bytes());
    c[64 + password.len()] = 0;
    Ok(c)
}

fn aes_ecb_encrypt(key: &[u8; 16], data: &mut [u8]) {
    use aes::cipher::{BlockEncrypt, KeyInit};
    let cipher = aes::Aes128::new(key.into());
    for block in data.chunks_exact_mut(16) {
        cipher.encrypt_block(block.into());
    }
}

/// What `sign_in` returns: the screen's width, height and bits per pixel,
/// and whether it signed in with the VNC password.
struct Session {
    width: u16,
    height: u16,
    bpp: u8,
    vnc: bool,
}

/// The VNC password's answer to the server's challenge: DES with the
/// password's first 8 bytes as the key, each byte's bits reversed.
fn vnc_response(password: &str, challenge: &[u8]) -> Vec<u8> {
    use des::cipher::{BlockEncrypt, KeyInit};
    let mut key = [0u8; 8];
    for (k, b) in key.iter_mut().zip(password.bytes()) {
        *k = b.reverse_bits();
    }
    let cipher = des::Des::new(&key.into());
    let mut out = challenge.to_vec();
    for block in out.chunks_exact_mut(8) {
        cipher.encrypt_block(block.into());
    }
    out
}

/// The RFB handshake and sign-in: with the VNC password when there is one
/// and Screen Sharing offers it, otherwise as `user` (type 30).
fn sign_in(
    s: &mut TcpStream,
    user: &str,
    password: &str,
    vnc_password: Option<&str>,
) -> Result<Session, UnlockError> {
    let version = read_n(s, 12)?;
    if !version.starts_with(b"RFB ") {
        return Err(UnlockError::Failed("not a Screen Sharing server".into()));
    }
    s.write_all(b"RFB 003.008\n")?;

    let n = read_u8(s)?;
    if n == 0 {
        let why = read_reason(s);
        return Err(UnlockError::Failed(format!(
            "Screen Sharing refused: {why}"
        )));
    }
    let types = read_n(s, n as usize)?;
    let vnc = match vnc_password {
        Some(v) if types.contains(&SEC_VNC) => {
            s.write_all(&[SEC_VNC])?;
            let challenge = read_n(s, 16)?;
            s.write_all(&vnc_response(v, &challenge))?;
            if read_u32(s)? != 0 {
                return Err(UnlockError::Failed(VNC_REFUSED.into()));
            }
            true
        }
        _ => false,
    };
    if !vnc {
        sign_in_with_account(s, &types, user, password)?;
    }

    // ClientInit (shared), then ServerInit.
    s.write_all(&[1])?;
    let width = read_u16(s)?;
    let height = read_u16(s)?;
    let bpp = read_n(s, 16)?[0]; // pixel format
    let name_len = read_u32(s)?;
    if name_len > 4096 {
        return Err(UnlockError::Failed("unexpected server name".into()));
    }
    read_n(s, name_len as usize)?;
    Ok(Session {
        width,
        height,
        bpp,
        vnc,
    })
}

/// Type 30: Apple's Diffie-Hellman sign-in with a Mac account.
fn sign_in_with_account(
    s: &mut TcpStream,
    types: &[u8],
    user: &str,
    password: &str,
) -> Result<(), UnlockError> {
    if !types.contains(&SEC_ARD) {
        return Err(UnlockError::Failed(
            "Screen Sharing doesn't offer sign-in with a Mac account".into(),
        ));
    }
    s.write_all(&[SEC_ARD])?;

    let generator = read_u16(s)?;
    let key_len = read_u16(s)? as usize;
    if !(16..=1024).contains(&key_len) {
        return Err(UnlockError::Failed("unexpected key size".into()));
    }
    let prime = BigUint::from_bytes_be(&read_n(s, key_len)?);
    let server_public = BigUint::from_bytes_be(&read_n(s, key_len)?);
    let private = BigUint::from_bytes_be(&random(key_len)?);
    let public = BigUint::from(generator).modpow(&private, &prime);
    let shared = server_public.modpow(&private, &prime);

    use md5::Digest;
    let key: [u8; 16] = md5::Md5::digest(be_bytes(&shared, key_len)).into();
    let mut creds = credentials(user, password)?;
    aes_ecb_encrypt(&key, &mut creds);
    let mut reply = creds.to_vec();
    reply.extend_from_slice(&be_bytes(&public, key_len));
    s.write_all(&reply)?;

    if read_u32(s)? != 0 {
        let why = read_reason(s);
        if !why.is_empty() {
            note(&format!("Screen Sharing turned the sign-in down: {why}"));
        }
        return Err(UnlockError::WrongPassword);
    }
    Ok(())
}

fn skip(s: &mut TcpStream, mut n: usize) -> io::Result<()> {
    let mut buf = vec![0u8; 64 * 1024];
    while n > 0 {
        let k = n.min(buf.len());
        s.read_exact(&mut buf[..k])?;
        n -= k;
    }
    Ok(())
}

fn request_update(s: &mut TcpStream, incremental: bool, w: u16, h: u16) -> io::Result<()> {
    let mut m = [3u8, incremental as u8, 0, 0, 0, 0, 0, 0, 0, 0];
    m[6..8].copy_from_slice(&w.to_be_bytes());
    m[8..10].copy_from_slice(&h.to_be_bytes());
    s.write_all(&m)
}

/// Behaves like a real viewer before typing: asks for the screen (raw
/// pixels) and reads the first picture. macOS 27's Screen Sharing ignored
/// every key ("ignore key event") from a viewer that typed right after
/// signing in. Returns whether the first picture arrived.
fn start_viewing(s: &mut TcpStream, w: u16, h: u16, bpp: u8) -> io::Result<bool> {
    s.write_all(&[2, 0, 0, 1, 0, 0, 0, 0])?; // SetEncodings: Raw
    request_update(s, false, w, h)?;
    let got = match read_first_update(s, bpp) {
        Ok(got) => got,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            false
        }
        Err(e) => return Err(e),
    };
    request_update(s, true, w, h)?;
    Ok(got)
}

fn read_first_update(s: &mut TcpStream, bpp: u8) -> io::Result<bool> {
    let px = (bpp as usize / 8).max(1);
    loop {
        match read_u8(s)? {
            // FramebufferUpdate
            0 => {
                read_n(s, 1)?;
                let rects = read_u16(s)?;
                for _ in 0..rects {
                    let r = read_n(s, 12)?;
                    let rw = u16::from_be_bytes([r[4], r[5]]) as usize;
                    let rh = u16::from_be_bytes([r[6], r[7]]) as usize;
                    if i32::from_be_bytes([r[8], r[9], r[10], r[11]]) != 0 {
                        return Ok(false); // not raw: can't follow it further
                    }
                    skip(s, rw * rh * px)?;
                }
                return Ok(true);
            }
            // SetColourMapEntries
            1 => {
                read_n(s, 3)?;
                let n = read_u16(s)? as usize;
                skip(s, 6 * n)?;
            }
            2 => {} // Bell
            // ServerCutText
            3 => {
                read_n(s, 3)?;
                let n = read_u32(s)? as usize;
                if n > 1 << 20 {
                    return Ok(false);
                }
                skip(s, n)?;
            }
            _ => return Ok(false),
        }
    }
}

/// X11 keysym for a character, and whether a US keyboard needs Shift for it.
fn keysym(c: char) -> (u32, bool) {
    let shifted = c.is_ascii_uppercase() || "~!@#$%^&*()_+{}|:\"<>?".contains(c);
    let cp = c as u32;
    let sym = if (0x20..=0x7e).contains(&cp) || (0xa0..=0xff).contains(&cp) {
        cp
    } else {
        0x0100_0000 | cp
    };
    (sym, shifted)
}

const XK_SHIFT_L: u32 = 0xffe1;
const XK_RETURN: u32 = 0xff0d;

fn key(s: &mut TcpStream, sym: u32, down: bool) -> io::Result<()> {
    let mut m = [4u8, down as u8, 0, 0, 0, 0, 0, 0];
    m[4..].copy_from_slice(&sym.to_be_bytes());
    s.write_all(&m)
}

fn tap(s: &mut TcpStream, sym: u32) -> io::Result<()> {
    key(s, sym, true)?;
    key(s, sym, false)?;
    std::thread::sleep(Duration::from_millis(15));
    Ok(())
}

fn pointer(s: &mut TcpStream, x: u16, y: u16) -> io::Result<()> {
    let mut m = [5u8, 0, 0, 0, 0, 0];
    m[2..4].copy_from_slice(&x.to_be_bytes());
    m[4..6].copy_from_slice(&y.to_be_bytes());
    s.write_all(&m)
}

/// Wakes the display, shows the password field, and types `password`
/// and Return.
fn type_password(
    s: &mut TcpStream,
    w: u16,
    h: u16,
    password: &str,
    settle: Duration,
) -> io::Result<()> {
    wake(s, w, h, settle)?;
    type_text(s, password)?;
    tap(s, XK_RETURN)?;
    s.flush()
}

/// Moves the pointer and taps Shift, which wakes the display and shows
/// the password field, then waits `settle`.
fn wake(s: &mut TcpStream, w: u16, h: u16, settle: Duration) -> io::Result<()> {
    pointer(s, w / 2, h / 2)?;
    pointer(s, w / 2 + 1, h / 2)?;
    tap(s, XK_SHIFT_L)?;
    std::thread::sleep(settle);
    Ok(())
}

fn type_text(s: &mut TcpStream, text: &str) -> io::Result<()> {
    for c in text.chars() {
        let (sym, shifted) = keysym(c);
        if shifted {
            key(s, XK_SHIFT_L, true)?;
        }
        tap(s, sym)?;
        if shifted {
            key(s, XK_SHIFT_L, false)?;
        }
    }
    Ok(())
}

/// At Screen Sharing's own login window, which lists the Mac's users when
/// there are several: picks the user by typing their full name (the list
/// jumps to a name as it's typed) and Return, then types the password.
fn sign_in_at_login_window(
    s: &mut TcpStream,
    w: u16,
    h: u16,
    full_name: Option<&str>,
    password: &str,
    settle: Duration,
) -> io::Result<()> {
    wake(s, w, h, settle)?;
    if let Some(name) = full_name.filter(|n| !n.is_empty()) {
        type_text(s, name)?;
        tap(s, XK_RETURN)?;
        s.flush()?;
        std::thread::sleep(settle);
    }
    type_text(s, password)?;
    tap(s, XK_RETURN)?;
    s.flush()
}

/// How long after signing in at Screen Sharing's own login window before
/// it shows the real (locked) screen.
const SWITCH_WAIT: Duration = Duration::from_secs(4);

/// `settle`: how long to wait after waking the screen before typing.
/// `still_locked`: whether this Mac's screen is still locked (checked
/// before typing the password a second time, so it never lands anywhere
/// but a lock screen).
fn unlock_at(
    addr: SocketAddr,
    user: &str,
    password: &str,
    vnc_password: Option<&str>,
    full_name: Option<&str>,
    settle: Duration,
    still_locked: &dyn Fn() -> bool,
) -> Result<Unlocked, UnlockError> {
    let open = |vnc_password: Option<&str>| -> Result<(TcpStream, Session), UnlockError> {
        let mut s = match TcpStream::connect_timeout(&addr, Duration::from_secs(3)) {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                return Err(UnlockError::NoScreenSharing)
            }
            Err(e) => return Err(e.into()),
        };
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        s.set_write_timeout(Some(Duration::from_secs(10)))?;
        s.set_nodelay(true)?;
        let session = sign_in(&mut s, user, password, vnc_password)?;
        Ok((s, session))
    };
    // A VNC password that isn't Screen Sharing's: sign in with the account.
    let (mut s, session) = match open(vnc_password) {
        Err(UnlockError::Failed(why)) if vnc_password.is_some() && why == VNC_REFUSED => {
            note(&format!(
                "unlock: {why}; signing in with the account instead"
            ));
            open(None)?
        }
        other => other?,
    };
    let (w, h) = (session.width, session.height);
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let viewed = start_viewing(&mut s, w, h, session.bpp)?;

    // From here on, read and drop whatever Screen Sharing sends, so it
    // never stalls; the connection stays open for the whole session.
    s.set_read_timeout(None)?;
    if let Ok(mut r) = s.try_clone() {
        std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            while matches!(r.read(&mut buf), Ok(n) if n > 0) {}
        });
    }

    if session.vnc {
        sign_in_at_login_window(&mut s, w, h, full_name, password, settle)?;
    } else {
        type_password(&mut s, w, h, password, settle)?;
    }
    if session.vnc {
        // That signed in at Screen Sharing's own login window; now the real
        // lock screen shows, and takes the password once more.
        std::thread::sleep(SWITCH_WAIT.min(settle * 4));
        if still_locked() {
            type_password(&mut s, w, h, password, settle)?;
        }
    }
    Ok(Unlocked {
        conn: s,
        viewed,
        route: if session.vnc { "vnc" } else { "account" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    // RFC 2409 Oakley group 2 (1024-bit), as Screen Sharing uses.
    const PRIME: &str = "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD1\
        29024E088A67CC74020BBEA63B139B22514A08798E3404DD\
        EF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245\
        E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7ED\
        EE386BFB5A899FA5AE9F24117C4B1FE649286651ECE65381\
        FFFFFFFFFFFFFFFF";

    const FULL: Option<&str> = Some("Alex Example");

    /// Closes an unlock's connection the way `release` does (a plain drop
    /// leaves the reading thread's copy open).
    fn close(u: Unlocked) {
        let _ = u.conn.shutdown(std::net::Shutdown::Both);
    }

    fn rd(s: &mut TcpStream, n: usize) -> Vec<u8> {
        read_n(s, n).unwrap()
    }

    /// A minimal Screen Sharing: signs the client in if the credentials
    /// match, and returns the keysyms pressed.
    fn fake_server(
        listener: TcpListener,
        user: &'static str,
        password: &'static str,
        vnc: Option<&'static str>,
    ) -> std::thread::JoinHandle<Option<Vec<u32>>> {
        std::thread::spawn(move || loop {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"RFB 003.889\n").unwrap();
            assert_eq!(rd(&mut s, 12), b"RFB 003.008\n");
            s.write_all(&[4, 30, 33, 36, 2]).unwrap();
            let picked = rd(&mut s, 1)[0];
            if picked == 2 {
                let challenge = random(16).unwrap();
                s.write_all(&challenge).unwrap();
                let answer = rd(&mut s, 16);
                if answer != vnc_response(vnc.unwrap(), &challenge) {
                    // Failed, with the reason. The client may hang up as soon
                    // as it reads "failed", so a write error here is fine
                    // (unwrapping it killed this fake server on Windows, and
                    // the client's next try then found nobody listening).
                    let _ = s.write_all(&[0, 0, 0, 1, 0, 0, 0, 4, b'n', b'o', b'p', b'e']);
                    continue; // the unlock comes back to sign in as the user
                }
                s.write_all(&[0, 0, 0, 0]).unwrap();
                return Some(serve(s));
            }
            assert_eq!(picked, 30);

            let prime = BigUint::parse_bytes(PRIME.as_bytes(), 16).unwrap();
            let len = 128;
            let private = BigUint::from_bytes_be(&random(len).unwrap());
            let public = BigUint::from(2u32).modpow(&private, &prime);
            let mut m = vec![0, 2];
            m.extend_from_slice(&(len as u16).to_be_bytes());
            m.extend_from_slice(&be_bytes(&prime, len));
            m.extend_from_slice(&be_bytes(&public, len));
            s.write_all(&m).unwrap();

            let mut creds = rd(&mut s, 128);
            let client_public = BigUint::from_bytes_be(&rd(&mut s, len));
            let shared = client_public.modpow(&private, &prime);
            use md5::Digest;
            let key: [u8; 16] = md5::Md5::digest(be_bytes(&shared, len)).into();
            {
                use aes::cipher::{BlockDecrypt, KeyInit};
                let c = aes::Aes128::new((&key).into());
                for b in creds.chunks_exact_mut(16) {
                    c.decrypt_block(b.into());
                }
            }
            let field = |b: &[u8]| {
                let end = b.iter().position(|&x| x == 0).unwrap();
                String::from_utf8(b[..end].to_vec()).unwrap()
            };
            if field(&creds[..64]) != user || field(&creds[64..]) != password {
                s.write_all(&[0, 0, 0, 1, 0, 0, 0, 4]).unwrap();
                s.write_all(b"nope").unwrap();
                return None;
            }
            s.write_all(&[0, 0, 0, 0]).unwrap();
            return Some(serve(s));
        })
    }

    /// After sign-in: init, then collect the keysyms pressed until the
    /// client closes.
    fn serve(mut s: TcpStream) -> Vec<u32> {
        {
            assert_eq!(rd(&mut s, 1), [1]);
            let mut init = vec![0x07, 0x80, 0x04, 0x38];
            init.extend_from_slice(&[32]);
            init.extend_from_slice(&[0; 15]);
            init.extend_from_slice(&[0, 0, 0, 3]);
            init.extend_from_slice(b"Mac");
            s.write_all(&init).unwrap();

            let mut keys = Vec::new();
            let mut t = [0u8; 1];
            while s.read_exact(&mut t).is_ok() {
                match t[0] {
                    4 => {
                        let m = rd(&mut s, 7);
                        if m[0] == 1 {
                            keys.push(u32::from_be_bytes([m[3], m[4], m[5], m[6]]));
                        }
                    }
                    5 => {
                        rd(&mut s, 5);
                    }
                    // SetEncodings
                    2 => {
                        let m = rd(&mut s, 3);
                        let n = u16::from_be_bytes([m[1], m[2]]) as usize;
                        rd(&mut s, 4 * n);
                    }
                    // FramebufferUpdateRequest: a full one gets a 2x1 raw
                    // picture, after a bell to skip over.
                    3 => {
                        let m = rd(&mut s, 9);
                        if m[0] == 0 {
                            let mut u = vec![2, 0, 0, 0, 1];
                            u.extend_from_slice(&[0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0]);
                            u.extend_from_slice(&[0xaa; 8]);
                            s.write_all(&u).unwrap();
                        }
                    }
                    other => panic!("unexpected message {other}"),
                }
            }
            keys
        }
    }

    #[test]
    fn signs_in_and_types_the_password() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let server = fake_server(l, "alex", "Pa ss1!", None);
        let u = unlock_at(addr, "alex", "Pa ss1!", None, FULL, Duration::ZERO, &|| {
            true
        })
        .unwrap();
        assert!(u.viewed);
        close(u);
        let keys = server.join().unwrap().unwrap();
        let typed: Vec<u32> = keys.into_iter().filter(|&k| k != XK_SHIFT_L).collect();
        let want: Vec<u32> = "Pa ss1!"
            .chars()
            .map(|c| c as u32)
            .chain([XK_RETURN])
            .collect();
        assert_eq!(typed, want);
    }

    #[test]
    fn wrong_password_is_reported() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let server = fake_server(l, "alex", "right", None);
        assert_eq!(
            unlock_at(addr, "alex", "wrong", None, FULL, Duration::ZERO, &|| true).err(),
            Some(UnlockError::WrongPassword)
        );
        assert!(server.join().unwrap().is_none());
    }

    #[test]
    fn no_screen_sharing_is_reported() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        drop(l);
        assert_eq!(
            unlock_at(addr, "u", "p", None, FULL, Duration::ZERO, &|| true).err(),
            Some(UnlockError::NoScreenSharing)
        );
    }

    #[test]
    fn vnc_route_types_the_password_twice_while_locked() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let server = fake_server(l, "alex", "unused", Some("vncpass1"));
        let u = unlock_at(
            addr,
            "alex",
            "Mac pw!",
            Some("vncpass1"),
            FULL,
            Duration::ZERO,
            &|| true,
        )
        .unwrap();
        assert_eq!(u.route, "vnc");
        close(u);
        let keys = server.join().unwrap().unwrap();
        let typed: Vec<u32> = keys.into_iter().filter(|&k| k != XK_SHIFT_L).collect();
        let once: Vec<u32> = "Mac pw!"
            .chars()
            .map(|c| c as u32)
            .chain([XK_RETURN])
            .collect();
        let pick: Vec<u32> = "Alex Example"
            .chars()
            .map(|c| c as u32)
            .chain([XK_RETURN])
            .collect();
        // Pick the user, password at Screen Sharing's login window, then
        // the password again at the real lock screen.
        assert_eq!(typed, [pick, once.clone(), once].concat());
    }

    #[test]
    fn vnc_route_types_once_if_that_unlocked_it() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let server = fake_server(l, "alex", "unused", Some("vncpass1"));
        close(
            unlock_at(
                addr,
                "alex",
                "pw",
                Some("vncpass1"),
                FULL,
                Duration::ZERO,
                &|| false,
            )
            .unwrap(),
        );
        let keys = server.join().unwrap().unwrap();
        // Name + Return, password + Return; no second password.
        assert_eq!(keys.iter().filter(|&&k| k == XK_RETURN).count(), 2);
    }

    #[test]
    fn wrong_vnc_password_signs_in_with_the_account() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let server = fake_server(l, "alex", "pw", Some("right"));
        let u = unlock_at(
            addr,
            "alex",
            "pw",
            Some("wrong"),
            FULL,
            Duration::ZERO,
            &|| true,
        )
        .unwrap();
        assert_eq!(u.route, "account");
        close(u);
        let keys = server.join().unwrap().unwrap();
        // Typed once, at the lock screen.
        assert_eq!(keys.iter().filter(|&&k| k == XK_RETURN).count(), 1);
    }

    #[test]
    fn only_new_macos_takes_the_vnc_route() {
        assert!(!needs_vnc_route(Some(15)));
        assert!(!needs_vnc_route(Some(26)));
        assert!(needs_vnc_route(Some(27)));
        assert!(needs_vnc_route(Some(28)));
        assert!(needs_vnc_route(None));
    }

    #[test]
    fn vnc_response_encrypts_each_half_alike() {
        // DES with bit-reversed key bytes; key "password", zero challenge.
        let r = vnc_response("password", &[0u8; 16]);
        assert_eq!(&r[..8], &r[8..]);
        assert_ne!(r, vec![0u8; 16]);
    }

    #[test]
    fn keysyms() {
        assert_eq!(keysym('a'), (0x61, false));
        assert_eq!(keysym('A'), (0x41, true));
        assert_eq!(keysym('!'), (0x21, true));
        assert_eq!(keysym('é'), (0xe9, false));
        assert_eq!(keysym('€'), (0x0100_20ac, false));
    }
}
