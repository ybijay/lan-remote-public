//! Remembered PINs: how they are shown (masked) and, on a Mac, kept in the
//! login Keychain.
//!
//! On a Mac every item is written and read through /usr/bin/security, so
//! the item's access list names that tool and macOS never asks, even while
//! the screen is locked (the unlock reads the sharing PIN then). The secret
//! goes to `security` on its standard input (`security -i`), never on its
//! command line, where other programs could see it.

/// Keychain service of the sharing PIN on a Mac. It is also Screen
/// Sharing's VNC password when the user set that to the same value (needed
/// to unlock macOS 27), so the name stays the one the docs used before.
pub const SHARE_SERVICE: &str = "lan-remote-vnc";
/// Account of the sharing PIN's Keychain item.
pub const SHARE_ACCOUNT: &str = "lan-remote";
/// Keychain service of the PINs remembered by the viewer, one item per
/// computer (the account is its address).
pub const VIEWER_SERVICE: &str = "lan-remote-viewer";

/// A PIN as shown on screen: four dots, then its last character (last two
/// when it has 8 or more), or only dots when it is shorter than 4.
pub fn masked(pin: &str) -> String {
    let n = pin.chars().count();
    let shown = match n {
        0..=3 => 0,
        4..=7 => 1,
        _ => 2,
    };
    let tail: String = pin.chars().skip(n - shown).collect();
    format!("\u{2022}\u{2022}\u{2022}\u{2022}{tail}")
}

/// Whether `s` can go into a `security -i` line as it is: no spaces,
/// quotes, backslashes or other characters its parser treats specially.
fn plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-:@%[]+=,".contains(c))
}

/// The `security -i` line that saves `secret`. Simple secrets go as they
/// are, anything else as hex (`-X`). None when the service or account
/// can't be written safely.
fn add_line(service: &str, account: &str, secret: &str) -> Option<String> {
    if !plain(service) || !plain(account) || secret.is_empty() {
        return None;
    }
    let value = if plain(secret) {
        format!("-w {secret}")
    } else {
        let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
        format!("-X {hex}")
    };
    Some(format!(
        "add-generic-password -U -s {service} -a {account} {value}\n"
    ))
}

/// Reads a saved secret. None if there is none (or not on a Mac).
pub fn keychain_load(service: &str, account: Option<&str>) -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut cmd = std::process::Command::new("/usr/bin/security");
    cmd.args(["find-generic-password", "-s", service]);
    if let Some(a) = account {
        cmd.args(["-a", a]);
    }
    let out = cmd
        .arg("-w")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let p = String::from_utf8(out.stdout).ok()?;
    let p = p.trim_end_matches(['\r', '\n']).to_string();
    (!p.is_empty()).then_some(p)
}

/// Saves (or replaces) a secret. True if it reads back the same.
pub fn keychain_save(service: &str, account: &str, secret: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    if !cfg!(target_os = "macos") {
        return false;
    }
    if keychain_load(service, Some(account)).as_deref() == Some(secret) {
        return true;
    }
    let Some(line) = add_line(service, account, secret) else {
        return false;
    };
    let Ok(mut child) = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(line.as_bytes());
        let _ = stdin.write_all(b"quit\n");
    }
    let _ = child.wait();
    keychain_load(service, Some(account)).as_deref() == Some(secret)
}

/// Removes a saved secret, if there is one.
pub fn keychain_forget(service: &str, account: &str) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let _ = std::process::Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-s", service, "-a", account])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// The Mac's remembered sharing PIN.
pub fn saved_share_pin() -> Option<String> {
    keychain_load(SHARE_SERVICE, None)
}

/// Remembers the Mac's sharing PIN. True if it was saved.
pub fn save_share_pin(pin: &str) -> bool {
    keychain_save(SHARE_SERVICE, SHARE_ACCOUNT, pin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_all_but_the_end() {
        assert_eq!(masked(""), "••••");
        assert_eq!(masked("123"), "••••");
        assert_eq!(masked("1234"), "••••4");
        assert_eq!(masked("secret7"), "••••7");
        assert_eq!(masked("longer-pin"), "••••in");
        assert_eq!(masked("pässwörd"), "••••rd");
    }

    #[test]
    fn simple_secrets_go_as_they_are() {
        assert_eq!(
            add_line("lan-remote-vnc", "lan-remote", "1234").as_deref(),
            Some("add-generic-password -U -s lan-remote-vnc -a lan-remote -w 1234\n")
        );
    }

    #[test]
    fn other_secrets_go_as_hex() {
        assert_eq!(
            add_line("s", "192.168.1.10", "a b\"c").as_deref(),
            Some("add-generic-password -U -s s -a 192.168.1.10 -X 6120622263\n")
        );
    }

    #[test]
    fn odd_accounts_are_refused() {
        assert_eq!(add_line("s", "my mac", "1"), None);
        assert_eq!(add_line("s", "a\"b", "1"), None);
        assert_eq!(add_line("s", "a", ""), None);
    }
}
