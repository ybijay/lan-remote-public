//! Typing a PIN or password in a console: each character shows as `*`,
//! never as itself. Falls back to a plain line read when the input isn't a
//! console (e.g. piped).

use std::io::{self, Write};

/// Asks `question` and reads a secret, showing `*` per character.
pub fn read(question: &str) -> io::Result<String> {
    eprint!("{question}");
    let _ = io::stderr().flush();
    let s = match imp::read_hidden() {
        Some(r) => r?,
        None => {
            let mut s = String::new();
            io::stdin().read_line(&mut s)?;
            s
        }
    };
    Ok(s.trim().to_string())
}

/// Asks twice (the PIN can't be seen, so a typo would go unnoticed). Err
/// if the two differ.
pub fn read_twice(question: &str) -> io::Result<String> {
    let first = read(question)?;
    if first.is_empty() {
        return Ok(first);
    }
    let again = read("Type it again: ")?;
    if again != first {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the two entries don't match; nothing was changed",
        ));
    }
    Ok(first)
}

/// What a key does to the secret being typed.
enum Key {
    Done,
    Erase,
    Cancel,
    Other,
}

fn key(c: u32) -> Key {
    match c {
        0x0d | 0x0a => Key::Done,
        0x08 | 0x7f => Key::Erase,
        0x03 => Key::Cancel,
        _ => Key::Other,
    }
}

#[cfg(windows)]
mod imp {
    use super::{key, Key};
    use std::io;
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, ReadConsoleW, SetConsoleMode, CONSOLE_MODE,
        ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, STD_INPUT_HANDLE,
    };

    pub fn read_hidden() -> Option<io::Result<String>> {
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode: CONSOLE_MODE = 0;
            if GetConsoleMode(h, &mut mode) == 0 {
                return None; // not a console
            }
            SetConsoleMode(h, mode & !(ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT));
            let mut out: Vec<u16> = Vec::new();
            let result = loop {
                let mut c = 0u16;
                let mut n = 0u32;
                if ReadConsoleW(h, (&mut c as *mut u16).cast(), 1, &mut n, std::ptr::null()) == 0 {
                    break Err(io::Error::last_os_error());
                }
                if n == 0 {
                    continue;
                }
                match key(c as u32) {
                    Key::Done => break Ok(()),
                    Key::Erase => {
                        if out.pop().is_some() {
                            eprint!("\x08 \x08");
                        }
                    }
                    Key::Cancel => break Err(io::Error::from(io::ErrorKind::Interrupted)),
                    Key::Other => {
                        out.push(c);
                        // One star per character, not per surrogate half.
                        if !(0xDC00..0xE000).contains(&c) {
                            eprint!("*");
                        }
                    }
                }
            };
            SetConsoleMode(h, mode);
            eprintln!();
            Some(result.map(|()| String::from_utf16_lossy(&out)))
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::{key, Key};
    use std::io::{self, Read};

    pub fn read_hidden() -> Option<io::Result<String>> {
        unsafe {
            let mut old: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut old) != 0 {
                return None; // not a terminal
            }
            let mut raw = old;
            raw.c_lflag &= !(libc::ECHO | libc::ICANON);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            libc::tcsetattr(0, libc::TCSANOW, &raw);
            let mut out: Vec<u8> = Vec::new();
            let mut stdin = io::stdin().lock();
            let result = loop {
                let mut b = [0u8; 1];
                match stdin.read(&mut b) {
                    Ok(0) => break Ok(()),
                    Ok(_) => {}
                    Err(e) => break Err(e),
                }
                match key(b[0] as u32) {
                    Key::Done => break Ok(()),
                    Key::Erase => {
                        // Remove one whole UTF-8 character.
                        while let Some(x) = out.pop() {
                            if x & 0xC0 != 0x80 {
                                eprint!("\x08 \x08");
                                break;
                            }
                        }
                    }
                    Key::Cancel => break Err(io::Error::from(io::ErrorKind::Interrupted)),
                    Key::Other => {
                        out.push(b[0]);
                        // One star per character (not per continuation byte).
                        if b[0] & 0xC0 != 0x80 {
                            eprint!("*");
                        }
                    }
                }
            };
            libc::tcsetattr(0, libc::TCSANOW, &old);
            eprintln!();
            Some(result.map(|()| String::from_utf8_lossy(&out).into_owned()))
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    pub fn read_hidden() -> Option<std::io::Result<String>> {
        None
    }
}
