#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Rusty Predator: a small replacement for Acer PredatorSense.
//!
//! Usage:
//!   rusty-predator                 open the window (and tray icon)
//!   rusty-predator --hidden        start in the tray only
//!   rusty-predator --toggle        show/hide a running instance, or start with the window open
//!   rusty-predator --status [FILE] read-only hardware report to FILE (or stdout; but the
//!                                 elevation prompt starts a new process, so stdout is only
//!                                 seen from an already elevated prompt: pass FILE)
//!   rusty-predator --detect [FILE] support report to FILE: Windows version, the read-only feature
//!                                 sweep, the settings and the log (longer than in the report the
//!                                 window sends or saves, and with real times)
//!
//! Needs administrator rights (the BIOS WMI methods refuse other callers); the manifest that
//! build.rs embeds requires elevation. Everything else lives in the library crate.

use rusty_predator::gui::{self, StartMode};
use rusty_predator::{models, status_report, system, wmi};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

/// Write `text` to `out` (or stdout); exit code 0 on success, 1 if the write failed or the report
/// is an error.
fn write_report(out: Option<&str>, text: &str) -> i32 {
    let ok = if let Some(path) = out {
        std::fs::write(path, text).is_ok()
    } else {
        use std::io::Write;
        std::io::stdout().write_all(text.as_bytes()).is_ok()
    };
    i32::from(!ok || text.starts_with("error"))
}

/// `--status`: the read-only hardware report.
fn status_mode(out: Option<&str>) -> i32 {
    let text = match wmi::Wmi::connect() {
        Ok(w) => {
            let ec_hid = rusty_predator::hid::ec_hid::detect().is_some();
            status_report::report(w, models::find(&system::firmware_ids().0, ec_hid)).0
        }
        Err(e) => format!("error: {e}\n"),
    };
    write_report(out, &text)
}

/// `--detect`: the support report (like the Report a problem window, with a longer log and real times).
fn detect_mode(out: Option<&str>) -> i32 {
    rusty_predator::log::init();
    rusty_predator::log::line("--detect: support report");
    let text = status_report::support_report(rusty_predator::hid::ec_hid::detect().as_ref());
    write_report(out, &text)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The window and WMI calls share the main (STA) thread; the hotkey thread has its own MTA.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    wmi::init_security();
    let code = match args.first().map(String::as_str) {
        Some("--status") => status_mode(args.get(1).map(String::as_str)),
        Some("--detect") => detect_mode(args.get(1).map(String::as_str)),
        Some("--hidden") => gui::run(StartMode::Hidden),
        Some("--toggle") => gui::run(StartMode::Toggle),
        None => gui::run(StartMode::Window),
        Some(_) => {
            eprintln!("usage: rusty-predator [--hidden | --toggle | --status [FILE] | --detect [FILE]]");
            2
        }
    };
    std::process::exit(code);
}
