//! The optional unattended add-on for Windows: a service, installed once by
//! an administrator, that keeps a lan-remote server running at all times,
//! including at the lock and sign-in screens.
//!
//! The service itself runs as SYSTEM in session 0, which has no screen. It
//! starts an "agent" (a second copy of this exe, `lan-remote-agent.exe`,
//! in `agent` mode, so Task Manager tells the two apart) as SYSTEM inside the
//! session shown on the console, and restarts it when that session changes
//! (sign-out, user switch). The agent is an ordinary lan-remote server that
//! follows the input desktop (see `win_desktop`), so the viewer can see the
//! lock screen and type the Windows password.

use std::io;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TokenPrimary, TokenSessionId,
    TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
    TOKEN_QUERY,
};
use windows_sys::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::Threading::{
    CreateProcessAsUserW, GetCurrentProcess, GetExitCodeProcess, OpenProcessToken,
    TerminateProcess, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
};

pub const SERVICE_NAME: &str = "LanRemote";
const DISPLAY_NAME: &str = "lan-remote unattended access";
const FIREWALL_RULE: &str = "lan-remote";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// C:\Program Files\lan-remote: where the service's copy of the exe lives
/// (only administrators can change it, unlike a build folder).
pub fn program_dir() -> PathBuf {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join("lan-remote")
}

/// C:\ProgramData\lan-remote: settings, logs and the shared locks.
pub fn data_dir() -> PathBuf {
    lanr_proto::instance::shared_dir()
}

fn conf_path() -> PathBuf {
    data_dir().join("service.conf")
}

/// Whether the unattended add-on is installed (its settings file exists;
/// only administrators can read it, but anyone can see it is there).
pub fn installed() -> bool {
    conf_path().exists()
}

/// What the installer saved: the port and a SHA-256 of the PIN.
pub struct ServiceConf {
    pub port: u16,
    pub pin_sha256: [u8; 32],
}

pub fn read_conf() -> io::Result<ServiceConf> {
    let text = std::fs::read_to_string(conf_path())?;
    let mut port = lanr_proto::DEFAULT_PORT;
    let mut hash = None;
    for line in text.lines() {
        match line.split_once('=') {
            Some(("port", v)) => port = v.trim().parse().unwrap_or(port),
            Some(("pin_sha256", v)) => hash = parse_hex(v.trim()),
            _ => {}
        }
    }
    let pin_sha256 = hash.ok_or_else(|| io::Error::other("service.conf has no pin_sha256"))?;
    Ok(ServiceConf { port, pin_sha256 })
}

fn parse_hex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Sends this process's error output to a log file (services have no console).
pub fn log_to(name: &str) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE};
    let path = data_dir().join(name);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        unsafe { SetStdHandle(STD_ERROR_HANDLE, f.as_raw_handle() as HANDLE) };
        std::mem::forget(f); // stays open for the life of the process
    }
    // Make sure a crash leaves a trace in the log, with where it happened.
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let bt = std::backtrace::Backtrace::force_capture();
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
        {
            let _ = writeln!(f, "PANIC: {info}\n{bt}");
        }
    }));
    eprintln!("---- started (pid {})", std::process::id());
}

/// Like `eprintln!`, but never panics if the log can't be written.
macro_rules! log {
    ($($t:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

// ---- running as the service -------------------------------------------

static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());

fn set_status(state: SERVICE_STATUS_CURRENT_STATE) {
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN
        } else {
            0
        },
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: 5000,
    };
    unsafe { SetServiceStatus(STATUS.load(Ordering::SeqCst), &st) };
}

unsafe extern "system" fn handler(
    control: u32,
    _ev: u32,
    _data: *mut core::ffi::c_void,
    _ctx: *mut core::ffi::c_void,
) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            STOP.store(true, Ordering::SeqCst);
            set_status(SERVICE_STOP_PENDING);
        }
        _ => {}
    }
    0 // NO_ERROR
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut windows_sys::core::PWSTR) {
    let name = wide(SERVICE_NAME);
    let h = RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(handler), null());
    if h.is_null() {
        return;
    }
    STATUS.store(h, Ordering::SeqCst);
    set_status(SERVICE_RUNNING);
    log!("service started");
    supervise();
    log!("service stopped");
    set_status(SERVICE_STOPPED);
}

/// Entry point for `lan-remote-service service` (started by Windows, not by hand).
pub fn run() -> io::Result<()> {
    log_to("service.log");
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: name.as_mut_ptr(),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW {
            lpServiceName: null_mut(),
            lpServiceProc: None,
        },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err(io::Error::other(
            "this mode is started by Windows as a service; use install-service instead",
        ));
    }
    Ok(())
}

struct Agent {
    process: HANDLE,
    session: u32,
    started: Instant,
}

impl Agent {
    fn alive(&self) -> bool {
        let mut code = 0u32;
        unsafe { GetExitCodeProcess(self.process, &mut code) != 0 && code == 259 }
        // STILL_ACTIVE
    }
    fn stop(self) {
        unsafe {
            TerminateProcess(self.process, 0);
            CloseHandle(self.process);
        }
    }
}

/// Keeps one agent running in whichever session owns the console.
fn supervise() {
    let mut agent: Option<Agent> = None;
    let mut retry_at = Instant::now();
    while !STOP.load(Ordering::SeqCst) {
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if let Some(a) = agent.take() {
            if a.alive() && a.session == session {
                agent = Some(a);
            } else {
                if a.started.elapsed() < Duration::from_secs(5) {
                    // Died right away (bad config, port taken...): don't spin.
                    retry_at = Instant::now() + Duration::from_secs(10);
                }
                log!("agent in session {} ended; restarting", a.session);
                a.stop();
            }
        }
        if agent.is_none() && session != u32::MAX && Instant::now() >= retry_at {
            match unsafe { spawn_agent(session) } {
                Ok(p) => {
                    log!("agent started in session {session}");
                    agent = Some(Agent {
                        process: p,
                        session,
                        started: Instant::now(),
                    })
                }
                Err(e) => {
                    log!("cannot start agent in session {session}: {e}");
                    retry_at = Instant::now() + Duration::from_secs(10);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if let Some(a) = agent {
        a.stop();
    }
}

unsafe fn spawn_agent(session: u32) -> io::Result<HANDLE> {
    let me = std::env::current_exe()?;
    let exe = match me.parent().map(|d| d.join(AGENT_EXE)) {
        Some(agent) if agent.exists() => agent,
        _ => me,
    };
    let mut tok: HANDLE = null_mut();
    if OpenProcessToken(
        GetCurrentProcess(),
        TOKEN_DUPLICATE
            | TOKEN_QUERY
            | TOKEN_ASSIGN_PRIMARY
            | TOKEN_ADJUST_SESSIONID
            | TOKEN_ADJUST_DEFAULT,
        &mut tok,
    ) == 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut dup: HANDLE = null_mut();
    let ok = DuplicateTokenEx(
        tok,
        0x0200_0000, // MAXIMUM_ALLOWED
        null(),
        SecurityImpersonation,
        TokenPrimary,
        &mut dup,
    );
    CloseHandle(tok);
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SYSTEM's token, but in the console user's session (needs SYSTEM).
    if SetTokenInformation(dup, TokenSessionId, &session as *const u32 as *const _, 4) == 0 {
        let e = io::Error::last_os_error();
        CloseHandle(dup);
        return Err(e);
    }
    let mut desktop = wide(r"winsta0\default");
    let mut si: STARTUPINFOW = std::mem::zeroed();
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.lpDesktop = desktop.as_mut_ptr();
    let mut cmd = wide(&format!("\"{}\" agent", exe.display()));
    let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
    let ok = CreateProcessAsUserW(
        dup,
        null(),
        cmd.as_mut_ptr(),
        null(),
        null(),
        0,
        CREATE_NO_WINDOW,
        null(),
        null(),
        &si,
        &mut pi,
    );
    let e = io::Error::last_os_error();
    CloseHandle(dup);
    if ok == 0 {
        return Err(e);
    }
    CloseHandle(pi.hThread);
    Ok(pi.hProcess)
}

// ---- install / uninstall (administrator, once) -------------------------

struct Sc(SC_HANDLE);
impl Drop for Sc {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn open_scm() -> io::Result<Sc> {
    let h = unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS) };
    if h.is_null() {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(5) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "administrator rights are needed: right-click Command Prompt or \
                 PowerShell, choose \"Run as administrator\", and run this again",
            ));
        }
        return Err(e);
    }
    Ok(Sc(h))
}

/// Stops and removes the service if it exists. Returns true if it existed.
fn remove_service(scm: &Sc) -> io::Result<bool> {
    let name = wide(SERVICE_NAME);
    let h = unsafe { OpenServiceW(scm.0, name.as_ptr(), SERVICE_ALL_ACCESS) };
    if h.is_null() {
        return Ok(false);
    }
    let svc = Sc(h);
    let mut st: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    unsafe { ControlService(svc.0, SERVICE_CONTROL_STOP, &mut st) };
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if unsafe { QueryServiceStatus(svc.0, &mut st) } == 0
            || st.dwCurrentState == SERVICE_STOPPED
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    if unsafe { DeleteService(svc.0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

fn copy_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut last = None;
    for _ in 0..20 {
        match std::fs::copy(from, to) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(last.unwrap())
}

fn netsh(args: &[&str]) {
    let _ = std::process::Command::new("netsh")
        .args(args)
        .stdout(std::process::Stdio::null())
        .status();
}

/// The installed copies' file names, under `program_dir()`: the same
/// program twice, so the service and its agent have their own names.
pub const SERVICE_EXE: &str = "lan-remote-service.exe";
pub const AGENT_EXE: &str = "lan-remote-agent.exe";

pub fn install(pin: &str, port: u16) -> io::Result<()> {
    let scm = open_scm()?;
    if remove_service(&scm)? {
        eprintln!("Removed the previous lan-remote service.");
    }
    let prog = program_dir();
    let data = data_dir();
    std::fs::create_dir_all(&prog)?;
    std::fs::create_dir_all(&data)?;
    // Named for what it is in Task Manager (the service and its agent).
    let exe = prog.join(SERVICE_EXE);
    // From before the rename.
    let _ = std::fs::remove_file(prog.join("lanr-server.exe"));
    let me = std::env::current_exe()?;
    if me != exe {
        copy_with_retry(&me, &exe)?;
    }
    copy_with_retry(&me, &prog.join(AGENT_EXE))?;
    let hex: String = crate::pin_hash(pin)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    std::fs::write(conf_path(), format!("port={port}\npin_sha256={hex}\n"))?;
    // The stored hash is enough to connect, so only SYSTEM and
    // administrators may read it (ProgramData lets every user read by default).
    let _ = std::process::Command::new("icacls")
        .arg(conf_path())
        .args([
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:F",
            "*S-1-5-32-544:F",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();

    let name = wide(SERVICE_NAME);
    let display = wide(DISPLAY_NAME);
    let bin = wide(&format!("\"{}\" service", exe.display()));
    let h = unsafe {
        CreateServiceW(
            scm.0,
            name.as_ptr(),
            display.as_ptr(),
            SERVICE_ALL_ACCESS,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_AUTO_START,
            SERVICE_ERROR_NORMAL,
            bin.as_ptr(),
            null(),
            null_mut(),
            null(),
            null(), // LocalSystem
            null(),
        )
    };
    if h.is_null() {
        return Err(io::Error::last_os_error());
    }
    let svc = Sc(h);
    // If it ever crashes, Windows restarts it after 5 s.
    unsafe {
        let mut actions = [SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 5000,
        }; 3];
        let fa = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 3600,
            lpRebootMsg: null_mut(),
            lpCommand: null_mut(),
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
        };
        ChangeServiceConfig2W(
            svc.0,
            SERVICE_CONFIG_FAILURE_ACTIONS,
            &fa as *const _ as *const _,
        );
    }
    let port_s = port.to_string();
    netsh(&[
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        &format!("name={FIREWALL_RULE}"),
    ]);
    netsh(&[
        "advfirewall",
        "firewall",
        "add",
        "rule",
        &format!("name={FIREWALL_RULE}"),
        "dir=in",
        "action=allow",
        "protocol=TCP",
        &format!("localport={port_s}"),
        // Any network type (home Wi-Fi is often marked Public), but only
        // from the local subnet: this is LAN-only by design.
        "profile=any",
        "remoteip=localsubnet",
    ]);
    if unsafe { StartServiceW(svc.0, 0, null()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn uninstall() -> io::Result<()> {
    let scm = open_scm()?;
    let existed = remove_service(&scm)?;
    netsh(&[
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        &format!("name={FIREWALL_RULE}"),
    ]);
    std::thread::sleep(Duration::from_millis(500));
    let _ = std::fs::remove_dir_all(program_dir());
    let _ = std::fs::remove_dir_all(data_dir());
    if !existed {
        eprintln!("The lan-remote service was not installed.");
    }
    Ok(())
}
