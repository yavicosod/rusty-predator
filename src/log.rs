//! The app's log, always on: `%APPDATA%\RustyPredator\rusty-predator.log`. One line per event:
//! start-up (version, model, BIOS, Windows, detected features), the window's status messages (every
//! action and its result), every firmware and HID write, and panics. Button tracing is added only
//! while a file named `debug` exists in the same folder.
//!
//! The log goes into the support report (`status_report::support_report`), so it holds no
//! personal data: the user profile path is written as `%USERPROFILE%`. At start a log over 1 MB
//! is cut to its newest half. It is written with the user's own rights, like the settings.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

struct Log {
    file: File,
    verbose: bool,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

/// Size above which the log is cut at start.
const MAX_BYTES: usize = 1 << 20;

/// `%APPDATA%\RustyPredator\rusty-predator.log`.
#[must_use]
pub fn path() -> Option<PathBuf> {
    Some(crate::settings::path()?.with_file_name("rusty-predator.log"))
}

/// Open the log; later calls do nothing. Also logs panics from then on.
pub fn init() {
    let Ok(mut log) = LOG.lock() else { return };
    if log.is_some() {
        return;
    }
    let Some(path) = path() else { return };
    let verbose = path.with_file_name("debug").exists();
    let open = || {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if let Ok(text) = std::fs::read(&path) {
            if text.len() > MAX_BYTES {
                std::fs::write(&path, newest(&text, MAX_BYTES / 2))?;
            }
        }
        OpenOptions::new().create(true).append(true).open(&path)
    };
    if let Ok(file) = crate::system::as_plain_user(open) {
        *log = Some(Log { file, verbose });
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // try_lock: a panic inside `line` itself must not wait for its own lock.
            if let Ok(mut log) = LOG.try_lock() {
                if let Some(l) = log.as_mut() {
                    let _ = writeln!(l.file, "{} panic: {}", now(), scrub(&info.to_string()));
                }
            }
            default(info);
        }));
    }
}

/// Append a line (with the local time) to the log.
pub fn line(msg: &str) {
    write(msg, false);
}

/// Append a tracing line, only while the `debug` file exists.
pub fn debug(msg: &str) {
    write(msg, true);
}

/// Tracing lines are on (`debug` file present at start).
#[must_use]
pub fn verbose() -> bool {
    LOG.lock().ok().and_then(|l| l.as_ref().map(|l| l.verbose)) == Some(true)
}

fn write(msg: &str, verbose_only: bool) {
    if let Ok(mut log) = LOG.lock() {
        if let Some(l) = log.as_mut().filter(|l| l.verbose || !verbose_only) {
            let _ = writeln!(l.file, "{} {}", now(), scrub(msg));
        }
    }
}

/// The newest `max` bytes of the log, from a line start; `None` without a log.
#[must_use]
pub fn tail(max: usize) -> Option<String> {
    let text = std::fs::read(path()?).ok()?;
    Some(String::from_utf8_lossy(newest(&text, max)).into_owned())
}

/// The last `max` bytes of `text`, starting after a newline when cut.
fn newest(text: &[u8], max: usize) -> &[u8] {
    if text.len() <= max {
        return text;
    }
    let cut = &text[text.len() - max..];
    cut.iter().position(|&b| b == b'\n').map_or(cut, |i| &cut[i + 1..])
}

/// `msg` with the user profile path replaced (it carries the account name).
fn scrub(msg: &str) -> String {
    match std::env::var("USERPROFILE") {
        Ok(home) if !home.is_empty() => msg.replace(&home, "%USERPROFILE%"),
        _ => msg.to_string(),
    }
}

/// Local time, `YYYY-MM-DD hh:mm:ss.mmm`.
fn now() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_starts_at_a_line() {
        assert_eq!(newest(b"one\ntwo\nthree\n", 100), b"one\ntwo\nthree\n");
        assert_eq!(newest(b"one\ntwo\nthree\n", 9), b"three\n");
        assert_eq!(newest(b"abcdef", 3), b"def");
    }

    #[test]
    fn profile_path_is_hidden() {
        if let Ok(home) = std::env::var("USERPROFILE") {
            assert_eq!(scrub(&format!("wrote {home}\\x.txt")), "wrote %USERPROFILE%\\x.txt");
        }
    }

    #[test]
    fn time_format() {
        let t = now();
        assert_eq!((t.len(), &t[4..5], &t[13..14]), (23, "-", ":"));
    }
}
