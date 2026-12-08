//! Keeps one computer from being a server and a client at the same time.
//! Viewing your own screen, directly or through a chain of machines that
//! leads back, nests the picture endlessly and can lock up the machine.
//!
//! Uses OS file locks, so a crashed app never leaves a stale lock behind.
//! The locks live in the temp folder, or in a machine-wide folder when the
//! unattended add-on is installed (its server runs as another account).
//!
//! The unattended server is always running, so for it the rule is applied
//! per session: it refuses viewers while a client runs here, and a client
//! refuses to start while this machine is being viewed.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// Held for the life of the app.
pub struct InstanceLock {
    _file: File,
}

fn lock_file(dir: &Path, name: &str) -> std::io::Result<File> {
    let p: PathBuf = dir.join(name);
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&p)
        // Created by the service account: reading is enough to lock it.
        .or_else(|_| OpenOptions::new().read(true).open(&p))
}

/// Folder shared by every account on the machine, if the unattended add-on
/// created it.
pub fn shared_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    #[cfg(not(windows))]
    let base = PathBuf::from("/Users/Shared");
    base.join("lan-remote")
}

fn lock_dir() -> PathBuf {
    let shared = shared_dir();
    if shared.is_dir() {
        shared
    } else {
        std::env::temp_dir()
    }
}

const SERVER: &str = "lan-remote-server.lock";
const CLIENT: &str = "lan-remote-client.lock";
const SESSION: &str = "lan-remote-session.lock";

fn busy(r: Result<(), TryLockError>) -> std::io::Result<bool> {
    match r {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Call at server start. Fails if a server or a client already runs here.
pub fn claim_server() -> Result<InstanceLock, String> {
    claim_server_in(&lock_dir())
}

fn claim_server_in(dir: &Path) -> Result<InstanceLock, String> {
    let err = |e: std::io::Error| format!("cannot check for other lan-remote apps: {e}");
    let server = lock_file(dir, SERVER).map_err(err)?;
    if busy(server.try_lock()).map_err(err)? {
        return Err("A lan-remote server is already running on this computer.".into());
    }
    let client = lock_file(dir, CLIENT).map_err(err)?;
    if busy(client.try_lock()).map_err(err)? {
        return Err(
            "A lan-remote client is open on this computer. Close it first: \
            one computer can't share its screen and view another at the same time."
                .into(),
        );
    }
    drop(client); // only checked; clients may start once we hold SERVER
    Ok(InstanceLock { _file: server })
}

/// Call at client start. Fails if a server runs here. Several clients are fine.
pub fn claim_client() -> Result<InstanceLock, String> {
    claim_client_in(&lock_dir())
}

fn claim_client_in(dir: &Path) -> Result<InstanceLock, String> {
    let err = |e: std::io::Error| format!("cannot check for other lan-remote apps: {e}");
    let server = lock_file(dir, SERVER).map_err(err)?;
    if busy(server.try_lock_shared()).map_err(err)? {
        return Err(
            "A lan-remote server is running on this computer. Close it first: \
            one computer can't share its screen and view another at the same time."
                .into(),
        );
    }
    drop(server);
    let session = lock_file(dir, SESSION).map_err(err)?;
    if busy(session.try_lock_shared()).map_err(err)? {
        return Err(
            "This computer is being viewed remotely right now. One computer can't \
            be viewed and view another at the same time."
                .into(),
        );
    }
    drop(session);
    let client = lock_file(dir, CLIENT).map_err(err)?;
    client.try_lock_shared().map_err(|e| match e {
        TryLockError::WouldBlock => "A lan-remote server is starting on this computer.".into(),
        TryLockError::Error(e) => err(e),
    })?;
    Ok(InstanceLock { _file: client })
}

/// For the always-on unattended server: true if a client runs here now.
pub fn client_running() -> bool {
    client_running_in(&lock_dir())
}

fn client_running_in(dir: &Path) -> bool {
    lock_file(dir, CLIENT)
        .and_then(|f| busy(f.try_lock()))
        .unwrap_or(false)
}

/// For the always-on unattended server: held while someone views this
/// machine, so no client starts here meanwhile.
pub fn hold_session() -> Option<InstanceLock> {
    let f = lock_file(&lock_dir(), SESSION).ok()?;
    f.try_lock().ok()?;
    Some(InstanceLock { _file: f })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_and_client_exclude_each_other() {
        // A private folder, so real lan-remote apps on this machine don't interfere.
        let dir = std::env::temp_dir().join(format!("lanr-lock-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let claim_server = || claim_server_in(&dir);
        let claim_client = || claim_client_in(&dir);
        let s = claim_server().unwrap();
        assert!(claim_server().is_err(), "second server");
        assert!(claim_client().is_err(), "client while server runs");
        drop(s);
        let c1 = claim_client().unwrap();
        let _c2 = claim_client().expect("several clients are fine");
        assert!(claim_server().is_err(), "server while client runs");
        drop(c1);
        drop(_c2);
        // The always-on unattended server, per session:
        assert!(!client_running_in(&dir));
        let c = claim_client().unwrap();
        assert!(client_running_in(&dir));
        drop(c);
        let f = lock_file(&dir, SESSION).unwrap();
        f.try_lock().unwrap(); // a session is active
        assert!(claim_client().is_err(), "client while being viewed");
        drop(f);
        assert!(claim_client().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
