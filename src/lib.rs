//! Rusty Predator library: protocol, controller, settings and Windows front end.
//! Kept separate from `main.rs` so unit tests run without the elevation manifest.
//!
//! Layers, bottom up:
//! - `protocol`: bit-level encodings of the BIOS WMI methods (pure, fully unit-tested).
//! - `wmi`: COM/WMI plumbing that sends them (`Backend` implementation, hotkey events).
//! - `controller`: turns `settings::Settings` into firmware calls; modes, rollback.
//! - `fan_curve`: the software fan curves of Balanced and Eco.
//! - `eco_limits`: Eco's Windows-side limits (power plan, nvidia-smi).
//! - `settings`: the settings file.
//! - `models`: the known laptops and what each does differently.
//! - `smbios`: Acer's OEM SMBIOS structures (gaming-interface version, keyboard type, hotkeys).
//! - `gui`: the Win32 window and tray icon; `status_report`: `--status`.
//! - `hid`: Acer's HID lighting devices (per-key keyboards, Darfon lights, EC zones).
//! - `system`: small Windows helpers (System32 programs, power status).
//! - `send`: anonymises, encrypts and sends a support report; `send_window`: its window.
//! - `log`: the always-on log file that goes into support reports.

pub mod controller;
pub mod eco_limits;
pub mod fan_curve;
pub mod gui;
pub mod hid;
pub mod log;
pub mod models;
pub mod protocol;
pub mod send;
pub mod send_window;
pub mod settings;
pub mod smbios;
pub mod status_report;
pub mod system;
pub mod wmi;
