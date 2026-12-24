//! Sending a support report to the developer: makes it anonymous (`for_sending`), encrypts it for the
//! developer's key (`seal`) and posts it over HTTPS to the mailbox in `mailbox/` (`send`). Only ever
//! called from the Send button of a window that shows the whole text (`send_window`).
//!
//! Nothing here is secret: the mailbox only takes reports, and the public key only encrypts.

use crate::status_report::QUESTIONS;
use crate::system::size_u32;
use crypto_box::aead::OsRng;
use crypto_box::{PublicKey, SecretKey};
use std::ffi::c_void;
use std::fmt::Write;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData,
    WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE,
};

/// Host name of the mailbox. Empty: there is none yet, and the window has no Send report button.
const MAILBOX: &str = "rusty-predator.yavicosod.workers.dev";
/// The developer's public key in hex (`cargo run --example reports -- keygen FILE`).
const DEVELOPER_KEY: &str = "17ef2eab05e2a851bd2b69a3423224a935f6c79661dde60e25efa4f52583f75f";
/// Longest answer.
pub const MAX_ANSWER: usize = 5_000;
/// Longest text to send; twice this in hex stays below the mailbox's limit.
pub const MAX_TEXT: usize = 250_000;
/// Newest part of the log to send.
const LOG_BYTES: usize = 64 * 1024;
const LOG_TITLE: &str = "--- log (newest part) ---\n";
/// Start of an encrypted report.
const MAGIC: &str = "RPR1 ";

/// This build has a mailbox to send to.
#[must_use]
pub const fn configured() -> bool {
    !MAILBOX.is_empty() && !DEVELOPER_KEY.is_empty()
}

/// The text to send: what the user wrote, then the report's details.
#[must_use]
pub fn compose(answer: &str, details: &str) -> String {
    let answer = answer.trim();
    format!("What doesn't work:\n{}\n\n{details}", if answer.is_empty() { "(nothing written)" } else { answer })
}

/// `report` (a support report) without its questions (the window asks them) and without dates and
/// times: the newest part of the log, each line with the seconds since the app's start (or since the
/// first line) instead of the time of day.
#[must_use]
pub fn for_sending(report: &str) -> String {
    let report = report.replacen(&format!("{QUESTIONS}\n"), "", 1);
    let Some((head, log)) = report.split_once(LOG_TITLE) else { return report };
    let mut out = format!("{head}{LOG_TITLE}");
    let mut start = None;
    for line in newest_lines(log, LOG_BYTES).lines() {
        let Some((time, text)) = split_time(line) else {
            let _ = writeln!(out, "{line}");
            continue;
        };
        // From zero again at each start, and when the clock was set back.
        if start.is_none_or(|s| time < s) || (text.starts_with("Rusty Predator ") && text.contains(" start; ")) {
            start = Some(time);
        }
        let ms = time - start.unwrap_or(time);
        let _ = writeln!(out, "+{}.{:03} {text}", ms / 1000, ms % 1000);
    }
    out
}

/// The last `max` bytes of `text`, from a line start.
fn newest_lines(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let from = text.len() - max;
    text.as_bytes()[from..].iter().position(|&b| b == b'\n').map_or("", |i| &text[from + i + 1..])
}

/// Milliseconds of a log line's time (`YYYY-MM-DD hh:mm:ss.mmm`, see `log`), and the text after it.
fn split_time(line: &str) -> Option<(i64, &str)> {
    let (stamp, text) = (line.get(..23)?, line.get(23..)?.strip_prefix(' ')?);
    let part = |from: usize, to: usize| stamp.get(from..to)?.parse::<i64>().ok();
    let (y, m, d) = (part(0, 4)?, part(5, 7)?, part(8, 10)?);
    // Days since a fixed date (years counted from March, so February is last).
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d;
    let ms = ((days * 24 + part(11, 13)?) * 60 + part(14, 16)?) * 60_000 + part(17, 19)? * 1000 + part(20, 23)?;
    Some((ms, text))
}

/// `text` encrypted for `key` as a libsodium sealed box, in hex. Only the key's owner can open it, not
/// even the sender.
///
/// # Errors
/// A message when Windows gives no random numbers.
pub fn seal(text: &str, key: &PublicKey) -> Result<String, String> {
    let sealed = key.seal(&mut OsRng, text.as_bytes()).map_err(|_| "encryption failed")?;
    let mut out = String::with_capacity(MAGIC.len() + sealed.len() * 2);
    out.push_str(MAGIC);
    for b in sealed {
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

/// Open what `seal` made; `None` for another key's or a damaged report.
#[must_use]
pub fn unseal(sealed: &str, key: &SecretKey) -> Option<String> {
    let bytes = from_hex(sealed.trim().strip_prefix(MAGIC)?)?;
    String::from_utf8(key.unseal(&bytes).ok()?).ok()
}

/// The bytes of a hex string.
#[must_use]
pub fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok());
    let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
    let bytes = pairs.iter().map(|[a, b]| Some(digit(*a)? << 4 | digit(*b)?)).collect();
    rest.is_empty().then_some(bytes)?
}

/// Encrypt `text` and send it to the developer's mailbox; returns the code of the report.
///
/// # Errors
/// A message for the user: no connection, or the mailbox refused it.
pub fn send(text: &str) -> Result<String, String> {
    let key = from_hex(DEVELOPER_KEY).and_then(|k| <[u8; 32]>::try_from(k).ok()).filter(|_| configured());
    let key = key.ok_or("this version has no mailbox")?;
    send_to(MAILBOX, 443, true, &PublicKey::from(key), text)
}

/// `send` to a given mailbox. `https` is off only in the end-to-end test on this PC.
///
/// # Errors
/// As `send`.
pub fn send_to(host: &str, port: u16, https: bool, key: &PublicKey, text: &str) -> Result<String, String> {
    if text.len() > MAX_TEXT {
        return Err("the text is too long".into());
    }
    let (status, body) = post(host, port, https, seal(text, key)?.as_bytes()).map_err(|e| {
        format!("no connection, please check the internet and try again (error {})", e.code().0 & 0xFFFF)
    })?;
    match status {
        201 if is_code(&body) => Ok(body),
        429 => Err("too many reports, wait a minute".into()),
        503 => Err("the mailbox is full today, try again tomorrow".into()),
        _ => Err(format!("the mailbox answered {status}")),
    }
}

/// A report's code: `XXXX-XXXX`, capital letters and digits.
#[must_use]
pub fn is_code(s: &str) -> bool {
    s.len() == 9
        && s.bytes()
            .enumerate()
            .all(|(i, b)| if i == 4 { b == b'-' } else { b.is_ascii_uppercase() || b.is_ascii_digit() })
}

/// A `WinHTTP` handle, closed when dropped.
struct Http(*mut c_void);

impl Http {
    fn new(h: *mut c_void) -> windows::core::Result<Http> {
        if h.is_null() {
            Err(windows::core::Error::from_thread())
        } else {
            Ok(Http(h))
        }
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// POST `body` to `/report`: the status and the start of the answer. Windows checks the certificate;
/// redirects are not followed, and no name or version of anything is sent along.
fn post(host: &str, port: u16, https: bool, body: &[u8]) -> windows::core::Result<(u32, String)> {
    let len = u32::try_from(body.len()).unwrap_or(u32::MAX);
    unsafe {
        let session = Http::new(WinHttpOpen(
            w!("RustyPredator"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 30_000, 30_000)?;
        let server = Http::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let request = Http::new(WinHttpOpenRequest(
            server.0,
            w!("POST"),
            w!("/report"),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        ))?;
        let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never))?;
        let headers: Vec<u16> = "Content-Type: text/plain\r\n".encode_utf16().collect();
        WinHttpSendRequest(request.0, Some(&headers), Some(body.as_ptr().cast()), len, len, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let mut status = 0u32;
        let mut size = size_u32::<u32>();
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &raw mut size,
            std::ptr::null_mut(),
        )?;
        let mut answer = [0u8; 64];
        let mut got = 0u32;
        WinHttpReadData(request.0, answer.as_mut_ptr().cast(), 64, &raw mut got)?;
        Ok((status, String::from_utf8_lossy(&answer[..got as usize]).trim().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_reports_open_only_with_the_right_key() {
        let key = SecretKey::generate(&mut OsRng);
        let sealed = seal("Fan 3: 76 °C", &key.public_key()).unwrap();
        assert!(sealed.starts_with("RPR1 ") && sealed.len() == 5 + 2 * (13 + 48), "{sealed}");
        assert_eq!(unseal(&format!("{sealed}\n"), &key).as_deref(), Some("Fan 3: 76 °C"));
        assert_eq!(unseal(&sealed, &SecretKey::generate(&mut OsRng)), None);
        assert_eq!(unseal(&sealed[..sealed.len() - 2], &key), None);
        assert_ne!(seal("a", &key.public_key()), seal("a", &key.public_key()), "never the same twice");
    }

    #[test]
    fn hex() {
        assert_eq!(from_hex("00fF"), Some(vec![0, 255]));
        assert_eq!((from_hex("0"), from_hex("0g"), from_hex("é")), (None, None, None));
    }

    #[test]
    fn times_become_seconds_since_the_start() {
        let report = "Report\n@Q\nzone1=#FF0000\n--- log (newest part) ---\n\
                      2026-02-28 23:59:59.500 exit\n\
                      2026-03-01 00:00:01.000 power\n\
                      panicked, second line\n\
                      2026-03-01 08:00:00.000 Rusty Predator 0.3.2 start; Predator PT515-51\n\
                      2026-03-01 08:00:02.345 Turbo on\n\
                      2026-03-01 07:00:00.000 clock set back\n";
        assert_eq!(
            for_sending(&report.replace("@Q", QUESTIONS)),
            "Report\nzone1=#FF0000\n--- log (newest part) ---\n\
             +0.000 exit\n+1.500 power\npanicked, second line\n\
             +0.000 Rusty Predator 0.3.2 start; Predator PT515-51\n+2.345 Turbo on\n+0.000 clock set back\n"
        );
    }

    #[test]
    fn the_answer_comes_first() {
        assert_eq!(compose(" Zone 2 is dark\n", "Windows: 11"), "What doesn't work:\nZone 2 is dark\n\nWindows: 11");
        assert!(compose(" \n", "x").contains("(nothing written)"));
    }

    #[test]
    fn leap_days_count() {
        let at = |s: &str| split_time(&format!("{s} x")).unwrap().0;
        assert_eq!(at("2028-03-01 00:00:00.000") - at("2028-02-28 00:00:00.000"), 2 * 86_400_000);
        assert_eq!(at("2027-01-01 00:00:00.000") - at("2026-12-31 23:59:59.999"), 1);
        assert_eq!(split_time("no time here, but a long enough line"), None);
        assert_eq!(split_time("ééééééééééééééééééééééé"), None);
    }

    #[test]
    fn only_the_newest_part_of_a_long_log_is_sent() {
        let log = "2026-01-01 00:00:00.000 °C line\n".repeat(5000);
        let sent = for_sending(&format!("x\n{LOG_TITLE}{log}"));
        assert!(sent.len() < LOG_BYTES && sent.ends_with("+0.000 °C line\n"));
        assert!(!sent.contains("2026"));
    }

    #[test]
    fn codes() {
        assert!(is_code("K7F2-9QXD"));
        for bad in ["", "K7F2-9QX", "K7F2 9QXD", "k7f2-9qxd", "../..-abcd", "K7F2-9QXDD"] {
            assert!(!is_code(bad), "{bad}");
        }
    }

    #[test]
    fn mailbox_and_key_are_set_together() {
        assert_eq!(MAILBOX.is_empty(), DEVELOPER_KEY.is_empty());
        assert!(!configured() || from_hex(DEVELOPER_KEY).is_some_and(|k| k.len() == 32));
        assert!(!MAILBOX.contains('/'));
    }
}
