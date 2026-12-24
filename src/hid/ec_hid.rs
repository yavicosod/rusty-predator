//! The embedded controller's HID interface on 2025+ Predators (VID 0x1025, PID 0x174B, usage page
//! 0xFF05): 65-byte feature reports with ID 0xA0 carry a command, a function and arguments, and the
//! EC answers in the same report. Rusty Predator uses it for the operating modes, the keyboard
//! backlight timeout and the battery charge window (writes, Experimental) and reads the power state,
//! the overclock profile of each mode and Whisper mode.
//!
//! Every layout below is from PredatorSense 5.2.109 (`AcerQAAgent.exe` `i3d::AcerHID2025*`,
//! `AcerHardwareService.exe` `acer::KYD100::EcHID`). The operating modes, the profile offsets and
//! the keyboard backlight also match OpenSense, and a PHN16S-71 owner set the charge window with the
//! same bytes; Whisper is Acer's alone and is only read.

use super::{bus, Info, Io};
use crate::controller::{Error, Result};
use crate::protocol::OpMode;
use std::cell::RefCell;
use std::time::Duration;

pub const VID: u16 = 0x1025;
pub const PID: u16 = 0x174B;
pub const USAGE_PAGE: u16 = 0xFF05;
pub const REPORT_ID: u8 = 0xA0;
/// Report length, ID included.
pub const REPORT_LEN: usize = 65;
/// Acer's hardware service holds this mutex around each exchange (1 s wait).
pub const MUTEX: &str = "Global\\ECHIDFeatureVID_1025&PID_174B";

/// Answer statuses: done, and not supported (others may pass, so reads ask again).
const DONE: u16 = 0xE000;
const UNSUPPORTED: u16 = 0xE001;
const SET: u8 = 1;
const GET: u8 = 2;

/// Commands (bytes 3-4 of a request, echoed in the answer).
pub const CMD_STATUS: u16 = 0x0000;
pub const CMD_MODE: u16 = 0x0001;
pub const CMD_OC_PROFILE: u16 = 0x0002;
pub const CMD_DEVICE: u16 = 0x000A;
pub const CMD_BATTERY_BOUNDARY: u16 = 0x0B03;

/// Status types (`CMD_STATUS` function byte).
pub const STATUS_VERSION: u8 = 0;
pub const STATUS_BATTERY_BOOST: u8 = 2;
/// Bit 0: the barrel AC adapter is connected.
pub const STATUS_AC: u8 = 3;
/// Number of GPU overclock profiles.
pub const STATUS_OC_PROFILES: u8 = 4;
/// Which operating modes there are (`modes`).
pub const STATUS_MODE_CAPABILITY: u8 = 5;
/// Above 0 while the EC allows only Quiet and Balanced.
pub const STATUS_MODE_LIMIT: u8 = 6;
/// 1 when the USB-C (PD) adapter is strong enough for every mode.
pub const STATUS_PD_ADAPTER: u8 = 7;

/// `CMD_BATTERY_BOUNDARY` type of the charge window; the EC ignores 0 and 1 but answers done.
const BOUNDARY_WINDOW: u8 = 3;

/// `CMD_DEVICE` device number of the keyboard backlight.
const KEYBOARD_BACKLIGHT: u8 = 2;

/// A request report: ID, `0xA000`, command, function, arguments, zero padding.
#[must_use]
pub fn request(command: u16, function: u8, args: &[u8]) -> Vec<u8> {
    let mut r = vec![0u8; REPORT_LEN];
    r[0] = REPORT_ID;
    r[1..3].copy_from_slice(&0xA000u16.to_le_bytes());
    r[3..5].copy_from_slice(&command.to_le_bytes());
    r[5] = function;
    let n = args.len().min(REPORT_LEN - 6);
    r[6..6 + n].copy_from_slice(&args[..n]);
    r
}

fn word(r: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*r.get(at)?, *r.get(at + 1)?]))
}

/// The interface version, "major.minor" (status type 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u8,
    pub minor: u8,
}

impl Version {
    /// From 0.6 status answers echo the type in byte 5 and carry the value in bytes 7-8 (before:
    /// bytes 5-6), and the keyboard backlight timeout is set here.
    #[must_use]
    pub const fn new_layout(self) -> bool {
        self.major > 0 || self.minor >= 6
    }

    /// The battery charge window is there from 0.4.
    #[must_use]
    pub const fn has_charge_window(self) -> bool {
        self.major > 0 || self.minor >= 4
    }
}

/// The version from a status-type-0 answer (QA `0x1403052aa`): bytes 5/6, or 7/8 when those read
/// 0xFF or the minor is 0 (the new layout echoes type 0 in byte 5).
#[must_use]
pub fn decode_version(r: &[u8]) -> Option<Version> {
    let (major, minor) = (*r.get(5)?, *r.get(6)?);
    let (major, minor) =
        if major == 0xFF || minor == 0xFF || minor == 0 { (*r.get(7)?, *r.get(8)?) } else { (major, minor) };
    (major != 0xFF && minor != 0xFF).then_some(Version { major, minor })
}

/// A status value (u16) from its answer.
#[must_use]
pub fn decode_status(r: &[u8], status: u8, v: Version) -> Option<u16> {
    if v.new_layout() {
        (*r.get(5)? == status).then(|| word(r, 7)).flatten()
    } else {
        word(r, 5)
    }
}

/// The operating modes a mode capability stands for, in Acer's order (QA
/// `TryGetSystemUsageModeCapability` `0x1403babe0`); empty for 2 and unknown values.
#[must_use]
pub fn modes(capability: u16) -> Vec<OpMode> {
    use OpMode::{Balanced, Eco, Performance, Quiet, Turbo};
    match capability {
        1 => vec![Balanced],
        3 => vec![Quiet, Balanced, Performance],
        4 => vec![Quiet, Balanced, Performance, Turbo],
        5 => vec![Eco, Quiet, Balanced, Performance, Turbo],
        _ => Vec::new(),
    }
}

/// The wire byte of `mode`: the number of modes − 1 − its position (QA `0x1403b99f0`), so Turbo is
/// 0 and the quietest mode the highest. It is also the mode's GPU overclock profile.
#[must_use]
pub fn mode_value(modes: &[OpMode], mode: OpMode) -> Option<u8> {
    let i = modes.iter().position(|m| *m == mode)?;
    u8::try_from(modes.len() - 1 - i).ok()
}

/// The mode a wire byte means.
#[must_use]
pub fn mode_from_value(modes: &[OpMode], value: u8) -> Option<OpMode> {
    let i = modes.len().checked_sub(1)?.checked_sub(usize::from(value))?;
    modes.get(i).copied()
}

/// The modes allowed now: all of them on the AC adapter, or on a strong enough USB-C adapter;
/// Quiet and Balanced there while the EC limits them (QA `OnGetSystemUsageModes_2025HID_Gaming`).
/// On battery or a weak adapter Eco as well, which the EC takes and saves the most power.
#[must_use]
pub fn allowed_modes(modes: &[OpMode], ac: bool, pd_ok: bool, limited: bool) -> Vec<OpMode> {
    let powered = ac || pd_ok;
    let allowed = |m: OpMode| match m {
        OpMode::Quiet | OpMode::Balanced => true,
        OpMode::Eco => !powered || !limited,
        _ => powered && !limited,
    };
    modes.iter().copied().filter(|m| allowed(*m)).collect()
}

/// What a mode's profile holds: GPU core and memory clock offsets (MHz), the Whisper Mode flag and
/// the power limits (W; `None` when the EC gives none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OcProfile {
    pub core_mhz: u16,
    pub memory_mhz: u16,
    pub whisper: bool,
    /// CPU long-term and short-term power limits (PL1, PL2).
    pub cpu_pl1_w: Option<u16>,
    pub cpu_pl2_w: Option<u16>,
    pub gpu_max_w: Option<u16>,
}

/// A profile from its answer: PL1 in bytes 7-8, PL2 11-12, the GPU's maximum 13-14, Whisper 17,
/// offsets 20-21 and 22-23.
#[must_use]
pub fn decode_oc_profile(r: &[u8]) -> Option<OcProfile> {
    let watts = |at| word(r, at).filter(|w| !matches!(w, 0 | 0xFFFF));
    Some(OcProfile {
        core_mhz: word(r, 20)?,
        memory_mhz: word(r, 22)?,
        whisper: *r.get(17)? != 0,
        cpu_pl1_w: watts(7),
        cpu_pl2_w: watts(11),
        gpu_max_w: watts(13),
    })
}

/// The EC's battery charge window: charging stops at `upper` % and starts again below `lower` %.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChargeWindow {
    pub on: bool,
    pub upper: u8,
    pub lower: u8,
}

impl ChargeWindow {
    /// The arguments of the set request: battery-boundary type 3, on, upper, lower.
    ///
    /// # Errors
    /// `Error::Range` for limits Acer's software doesn't send (upper 55-100, lower 50-94, upper above
    /// lower): the EC would silently use 80/50.
    fn set_args(self) -> Result<[u8; 4]> {
        if !self.on {
            return Ok([BOUNDARY_WINDOW, 0, 0, 0]);
        }
        let ok = (55..=100).contains(&self.upper) && (50..=94).contains(&self.lower) && self.upper > self.lower;
        if ok {
            Ok([BOUNDARY_WINDOW, 1, self.upper, self.lower])
        } else {
            Err(Error::Range("Charge window"))
        }
    }
}

/// The charge window from its answer (bytes 7, 8, 9).
#[must_use]
pub fn decode_charge_window(r: &[u8]) -> Option<ChargeWindow> {
    Some(ChargeWindow { on: *r.get(7)? == 1, upper: *r.get(8)?, lower: *r.get(9)? })
}

/// Keyboard backlight brightness (%) and timeout (s, 0 = never) from its answer.
#[must_use]
pub fn decode_backlight(r: &[u8]) -> Option<(u16, u16)> {
    (*r.get(6)? == KEYBOARD_BACKLIGHT).then(|| Some((word(r, 9)?, word(r, 11)?))).flatten()
}

/// Request setting the keyboard backlight: device 2, 1, brightness, timeout (u16 each).
#[must_use]
pub fn backlight_request(brightness: u16, timeout_s: u16) -> Vec<u8> {
    let mut args = vec![KEYBOARD_BACKLIGHT, 1, 0];
    args.extend(brightness.min(100).to_le_bytes());
    args.extend(timeout_s.to_le_bytes());
    request(CMD_DEVICE, SET, &args)
}

/// Why an exchange failed.
enum Failure {
    /// The device didn't take or give a report: its handle may be stale.
    Io(Error),
    /// It answered, but not with done.
    Answer(Error),
}

/// Send `req` and return the answer: set, 20 ms, get (Acer's hardware service), under the global
/// mutex when it can be had. An answer that echoes another command is asked again, up to 3 times
/// 200 ms apart (Acer's QA agent), and a read refused with a status that may pass up to 5 times
/// 20 ms apart. The mode is only ever sent once.
fn exchange(io: &dyn Io, req: &[u8]) -> std::result::Result<Vec<u8>, Failure> {
    let command = word(req, 3).unwrap_or(0);
    // Status reads carry their type in the function byte.
    let set = command != CMD_STATUS && req.get(5) == Some(&SET);
    let (mut other, mut refused) = (0, 0);
    loop {
        let mut reply = vec![0u8; REPORT_LEN];
        reply[0] = REPORT_ID;
        {
            let _lock = bus::NamedLock::acquire(MUTEX, 1000);
            io.set_feature(req).map_err(Failure::Io)?;
            std::thread::sleep(Duration::from_millis(20));
            io.get_feature(&mut reply).map_err(Failure::Io)?;
        }
        if word(&reply, 3) != Some(command) {
            other += 1;
            if other < 3 && !is_mode_set(req) {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
            crate::log::line(&format!("EC HID {:02X?}: no matching answer", &req[..req.len().min(13)]));
            return Err(Failure::Answer(Error::Os(format!("EC HID command {command:#06x}: no matching answer"))));
        }
        let status = word(&reply, 1).unwrap_or(0);
        refused += 1;
        if !set && refused < 5 && !matches!(status, DONE | UNSUPPORTED) {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        // Writes and refusals are logged.
        if set || status != DONE {
            crate::log::line(&format!("EC HID {:02X?} -> {status:#06x}", &req[..req.len().min(13)]));
        }
        return if status == DONE {
            Ok(reply)
        } else {
            Err(Failure::Answer(Error::Os(format!("EC HID command {command:#06x} answered {status:#06x}"))))
        };
    }
}

fn is_mode_set(req: &[u8]) -> bool {
    word(req, 3) == Some(CMD_MODE) && req.get(5) == Some(&SET)
}

/// Opens the interface anew.
type Open = Box<dyn Fn() -> Result<Box<dyn Io>>>;

/// The EC HID interface, opened, with what it reported at start.
pub struct EcHid {
    io: RefCell<Box<dyn Io>>,
    /// How to open it again when the handle went stale (`None` in tests).
    open: Option<Open>,
    pub version: Version,
    /// Operating modes, in Acer's order (empty when the EC reports none).
    pub modes: Vec<OpMode>,
    /// Number of GPU overclock profiles.
    pub oc_profiles: u16,
}

impl EcHid {
    /// Ask the interface for its version and mode capability. Read-only.
    ///
    /// # Errors
    /// `Error::Os` when it doesn't answer or answers a version it can't decode.
    pub fn probe(io: Box<dyn Io>) -> Result<EcHid> {
        let version = Version { major: 0, minor: 0 };
        let mut ec = EcHid { io: RefCell::new(io), open: None, version, modes: Vec::new(), oc_profiles: 0 };
        let r = ec.transact(&request(CMD_STATUS, STATUS_VERSION, &[]))?;
        ec.version = decode_version(&r).ok_or_else(|| Error::Os("EC HID version unreadable".into()))?;
        ec.modes = ec.status(STATUS_MODE_CAPABILITY).map(modes).unwrap_or_default();
        ec.oc_profiles = ec.status(STATUS_OC_PROFILES).unwrap_or(0);
        Ok(ec)
    }

    /// Open the interface again (after sleep Windows may have listed it anew); the old handle stays
    /// when that fails.
    ///
    /// # Errors
    /// `Error::NotPresent` when the interface is gone, `Error::Os` when it can't be opened.
    pub fn reopen(&self) -> Result<()> {
        if let Some(open) = &self.open {
            let io = open()?;
            self.io.replace(io);
        }
        Ok(())
    }

    /// `exchange`; when the handle is stale, open the interface again and repeat the request once.
    /// A mode isn't repeated: `set_mode` reads it back.
    fn transact(&self, req: &[u8]) -> Result<Vec<u8>> {
        let once = || exchange(self.io.borrow().as_ref(), req);
        let r = match once() {
            Err(Failure::Io(_)) if self.open.is_some() && self.reopen().is_ok() && !is_mode_set(req) => once(),
            r => r,
        };
        r.map_err(|(Failure::Io(e) | Failure::Answer(e))| e)
    }

    /// A status value; `None` when it can't be read.
    #[must_use]
    pub fn status(&self, status: u8) -> Option<u16> {
        let r = self.transact(&request(CMD_STATUS, status, &[])).ok()?;
        decode_status(&r, status, self.version)
    }

    /// The current operating mode.
    #[must_use]
    pub fn mode(&self) -> Option<OpMode> {
        let r = self.transact(&request(CMD_MODE, GET, &[])).ok()?;
        mode_from_value(&self.modes, *r.get(5)?)
    }

    /// Switch the operating mode and read it back.
    ///
    /// # Errors
    /// `Error::NotPresent` for a mode the EC doesn't have, `Error::Os` when it refuses the mode or
    /// stays in another one.
    pub fn set_mode(&self, mode: OpMode) -> Result<()> {
        let v = mode_value(&self.modes, mode).ok_or(Error::NotPresent("This operating mode"))?;
        let sent = self.transact(&request(CMD_MODE, SET, &[v]));
        let tries = if sent.is_ok() { 5 } else { 1 };
        for attempt in 0..tries {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(100));
            }
            match self.mode() {
                Some(now) if now != mode => {}
                // Unreadable: the EC's answer to the write decides.
                None => return sent.map(|_| ()),
                Some(_) => return Ok(()),
            }
        }
        sent.and(Err(Error::Os("the EC stayed in another operating mode".into())))
    }

    /// The modes the EC allows on the current power source.
    #[must_use]
    pub fn allowed_modes(&self) -> Vec<OpMode> {
        let ac = self.status(STATUS_AC).is_some_and(|v| v & 1 != 0);
        let pd_ok = self.status(STATUS_PD_ADAPTER) == Some(1);
        let limited = self.status(STATUS_MODE_LIMIT).is_some_and(|v| v > 0);
        allowed_modes(&self.modes, ac, pd_ok, limited)
    }

    /// The GPU overclock profile `mode` uses (`None` past the EC's profile count).
    #[must_use]
    pub fn oc_profile(&self, mode: OpMode) -> Option<OcProfile> {
        let index = mode_value(&self.modes, mode).filter(|&v| u16::from(v) < self.oc_profiles)?;
        decode_oc_profile(&self.transact(&request(CMD_OC_PROFILE, GET, &[index])).ok()?)
    }

    /// The battery charge window.
    #[must_use]
    pub fn charge_window(&self) -> Option<ChargeWindow> {
        decode_charge_window(&self.transact(&request(CMD_BATTERY_BOUNDARY, GET, &[BOUNDARY_WINDOW])).ok()?)
    }

    /// Set the battery charge window and return it as read back.
    ///
    /// # Errors
    /// `Error::NotPresent` before interface 0.4, `Error::Range` for limits outside Acer's,
    /// `Error::Os` when the EC refuses it or doesn't keep it.
    pub fn set_charge_window(&self, window: ChargeWindow) -> Result<ChargeWindow> {
        if !self.version.has_charge_window() {
            return Err(Error::NotPresent("The charge window"));
        }
        self.transact(&request(CMD_BATTERY_BOUNDARY, SET, &window.set_args()?))?;
        self.charge_window()
            .filter(|now| *now == window || (!now.on && !window.on))
            .ok_or_else(|| Error::Os("the EC did not keep the charge window".into()))
    }

    /// Keyboard backlight brightness and timeout (interface 0.6 and later).
    #[must_use]
    pub fn backlight(&self) -> Option<(u16, u16)> {
        if !self.version.new_layout() {
            return None;
        }
        decode_backlight(&self.transact(&request(CMD_DEVICE, GET, &[KEYBOARD_BACKLIGHT])).ok()?)
    }

    /// Set the keyboard backlight timeout, keeping the brightness the EC holds.
    ///
    /// # Errors
    /// `Error::NotPresent` before interface 0.6 or when the backlight can't be read; the
    /// `transact` error.
    pub fn set_backlight_timeout(&self, timeout_s: u16) -> Result<()> {
        let (brightness, _) = self.backlight().ok_or(Error::NotPresent("Backlight timeout"))?;
        self.transact(&backlight_request(brightness, timeout_s)).map(|_| ())
    }
}

/// Find and open the interface.
fn open() -> Result<Box<dyn Io>> {
    let mine = |i: &Info| i.vid == VID && i.pid == PID && i.usage_page == USAGE_PAGE;
    let info = bus::list().into_iter().find(mine).ok_or(Error::NotPresent("The EC HID interface"))?;
    Ok(Box::new(bus::Device::open(&info.path)?))
}

/// Open the EC HID interface if this laptop has one and it answers. Read-only.
#[must_use]
pub fn detect() -> Option<EcHid> {
    let mut ec = EcHid::probe(open().ok()?).ok()?;
    ec.open = Some(Box::new(open));
    Some(ec)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A request's command and function.
    type Key = (u16, u8);

    /// An EC that answers each command from a table of whole answers (by command and function).
    #[derive(Default)]
    pub struct FakeEc {
        pub answers: RefCell<Vec<(Key, Vec<u8>)>>,
        pub sent: RefCell<Vec<Vec<u8>>>,
        /// Answer done to every set, but keep the old value.
        pub stuck: std::cell::Cell<bool>,
        last: RefCell<Vec<u8>>,
    }

    impl FakeEc {
        /// Answer `command`/`function` with done, the echo and `data` from byte 5.
        pub fn answer(&self, command: u16, function: u8, data: &[u8]) {
            let mut r = vec![0u8; REPORT_LEN];
            r[0] = REPORT_ID;
            r[1..3].copy_from_slice(&DONE.to_le_bytes());
            r[3..5].copy_from_slice(&command.to_le_bytes());
            r[5..5 + data.len()].copy_from_slice(data);
            self.answers.borrow_mut().push(((command, function), r));
        }

        /// A 0.6 EC with capability 5, three OC profiles, Balanced on.
        #[must_use]
        pub fn v06() -> FakeEc {
            let ec = FakeEc::default();
            ec.answer(CMD_STATUS, STATUS_VERSION, &[0, 0, 0, 6]);
            ec.answer(CMD_STATUS, STATUS_MODE_CAPABILITY, &[STATUS_MODE_CAPABILITY, 0, 5, 0]);
            ec.answer(CMD_STATUS, STATUS_OC_PROFILES, &[STATUS_OC_PROFILES, 0, 3, 0]);
            ec.answer(CMD_MODE, GET, &[2]);
            ec.answer(CMD_MODE, SET, &[]);
            ec
        }
    }

    impl Io for std::rc::Rc<FakeEc> {
        fn set_feature(&self, report: &[u8]) -> Result<()> {
            self.sent.borrow_mut().push(report.to_vec());
            let key = (word(report, 3).unwrap_or(0), report[5]);
            let found = self.answers.borrow().iter().find(|(k, _)| *k == key).map(|(_, r)| r.clone());
            // A done set changes what the matching get answers.
            let done = !self.stuck.get() && found.as_ref().is_some_and(|r| word(r, 1) == Some(DONE));
            let kept: Option<(u16, usize, &[u8])> = match key {
                (CMD_MODE, SET) => Some((CMD_MODE, 5, &report[6..7])),
                (CMD_BATTERY_BOUNDARY, SET) => Some((CMD_BATTERY_BOUNDARY, 7, &report[7..10])),
                _ => None,
            };
            if let (true, Some((command, at, data))) = (done, kept) {
                for (_, r) in self.answers.borrow_mut().iter_mut().filter(|(k, _)| *k == (command, GET)) {
                    r[at..at + data.len()].copy_from_slice(data);
                }
            }
            *self.last.borrow_mut() = found.ok_or_else(|| Error::Os(format!("unanswered {key:?}")))?;
            Ok(())
        }

        fn get_feature(&self, report: &mut [u8]) -> Result<()> {
            report.copy_from_slice(&self.last.borrow());
            Ok(())
        }

        fn write(&self, _report: &[u8]) -> Result<()> {
            Err(Error::Os("no output reports".into()))
        }
    }

    #[test]
    fn requests_follow_acer() {
        let r = request(CMD_MODE, SET, &[3]);
        assert_eq!((r.len(), &r[..8]), (65, &[0xA0, 0x00, 0xA0, 0x01, 0x00, 0x01, 0x03, 0x00][..]));
        assert_eq!(&request(CMD_BATTERY_BOUNDARY, GET, &[3])[..7], [0xA0, 0, 0xA0, 0x03, 0x0B, 2, 3]);
        assert_eq!(&backlight_request(100, 30)[..13], [0xA0, 0, 0xA0, 0x0A, 0, 1, 2, 1, 0, 100, 0, 30, 0]);
        assert_eq!(backlight_request(150, 0)[9], 100);
    }

    #[test]
    fn versions_and_status_layouts() {
        let mut r = vec![0u8; REPORT_LEN];
        r[5..9].copy_from_slice(&[0, 5, 0xFF, 0xFF]);
        let old = decode_version(&r).unwrap();
        assert_eq!((old, old.new_layout()), (Version { major: 0, minor: 5 }, false));
        r[5..9].copy_from_slice(&[0, 0, 0, 6]);
        let new = decode_version(&r).unwrap();
        assert_eq!((new, new.new_layout()), (Version { major: 0, minor: 6 }, true));
        r[5..9].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(decode_version(&r), None);

        let mut r = vec![0u8; REPORT_LEN];
        r[5..9].copy_from_slice(&[5, 0, 4, 0]);
        assert_eq!(decode_status(&r, 5, new), Some(4));
        assert_eq!(decode_status(&r, 6, new), None, "echo of another type");
        assert_eq!(decode_status(&r, 5, old), Some(5));
    }

    #[test]
    fn modes_count_down_from_turbo() {
        use OpMode::{Balanced, Eco, Performance, Quiet, Turbo};
        let all = modes(5);
        let values: Vec<_> = [Turbo, Performance, Balanced, Quiet, Eco].iter().map(|m| mode_value(&all, *m)).collect();
        assert_eq!(values, [Some(0), Some(1), Some(2), Some(3), Some(4)]);
        let three = modes(3);
        assert_eq!(mode_value(&three, Performance), Some(0));
        assert_eq!(mode_value(&three, Quiet), Some(2));
        assert_eq!(mode_value(&three, Turbo), None);
        assert_eq!(mode_from_value(&three, 1), Some(Balanced));
        assert_eq!(mode_from_value(&three, 3), None);
        assert_eq!(mode_from_value(&[], 0), None);
        assert_eq!(modes(2), []);
        assert_eq!(modes(4), [Quiet, Balanced, Performance, Turbo]);
        // Power: everything on AC or a strong USB-C adapter unless limited; on battery Eco, Quiet, Balanced.
        assert_eq!(allowed_modes(&all, true, false, false), all);
        assert_eq!(allowed_modes(&all, false, true, false), all);
        assert_eq!(allowed_modes(&all, true, false, true), [Quiet, Balanced]);
        assert_eq!(allowed_modes(&all, false, false, false), [Eco, Quiet, Balanced]);
        assert_eq!(allowed_modes(&all, false, false, true), [Eco, Quiet, Balanced]);
        assert_eq!(allowed_modes(&modes(4), false, false, false), [Quiet, Balanced]);
    }

    #[test]
    fn answers_decode() {
        let mut r = vec![0u8; REPORT_LEN];
        r[17] = 1;
        r[20..24].copy_from_slice(&[150, 0, 0x2C, 0x01]);
        let clocks = OcProfile { core_mhz: 150, memory_mhz: 300, whisper: true, ..OcProfile::default() };
        assert_eq!(decode_oc_profile(&r), Some(clocks));
        r[7..15].copy_from_slice(&[55, 0, 0, 0, 0xFF, 0xFF, 175, 0]);
        assert_eq!(decode_oc_profile(&r), Some(OcProfile { cpu_pl1_w: Some(55), gpu_max_w: Some(175), ..clocks }));
        r[7..10].copy_from_slice(&[1, 80, 50]);
        assert_eq!(decode_charge_window(&r), Some(ChargeWindow { on: true, upper: 80, lower: 50 }));
        let mut r = vec![0u8; REPORT_LEN];
        r[6] = 2;
        r[9..13].copy_from_slice(&[100, 0, 30, 0]);
        assert_eq!(decode_backlight(&r), Some((100, 30)));
        r[6] = 1;
        assert_eq!(decode_backlight(&r), None);
    }

    #[test]
    fn probe_mode_and_set_through_a_fake_ec() {
        let fake = std::rc::Rc::new(FakeEc::v06());
        let ec = EcHid::probe(Box::new(fake.clone())).unwrap();
        assert_eq!((ec.version, ec.oc_profiles), (Version { major: 0, minor: 6 }, 3));
        assert_eq!(ec.modes, modes(5));
        assert_eq!(ec.mode(), Some(OpMode::Balanced));
        fake.sent.borrow_mut().clear();
        ec.set_mode(OpMode::Turbo).unwrap();
        assert_eq!(&fake.sent.borrow()[0][3..7], [1, 0, 1, 0]);
        // A refused answer is an error.
        fake.answers.borrow_mut().retain(|(k, _)| *k != (CMD_MODE, SET));
        let mut refused = vec![0u8; REPORT_LEN];
        refused[0] = REPORT_ID;
        refused[1..5].copy_from_slice(&[0x01, 0xE0, 0x01, 0x00]);
        fake.answers.borrow_mut().push(((CMD_MODE, SET), refused));
        assert!(ec.set_mode(OpMode::Quiet).is_err());
    }

    #[test]
    fn the_mode_is_read_back() {
        let fake = std::rc::Rc::new(FakeEc::v06());
        let ec = EcHid::probe(Box::new(fake.clone())).unwrap();
        ec.set_mode(OpMode::Eco).unwrap();
        assert_eq!(ec.mode(), Some(OpMode::Eco));
        fake.stuck.set(true);
        fake.sent.borrow_mut().clear();
        assert!(ec.set_mode(OpMode::Turbo).is_err());
        assert_eq!(fake.sent.borrow().iter().filter(|r| is_mode_set(r)).count(), 1, "sent once");
    }

    #[test]
    fn charge_window_limits_and_readback() {
        let window = |on, upper, lower| ChargeWindow { on, upper, lower };
        let fake = std::rc::Rc::new(FakeEc::v06());
        fake.answer(CMD_BATTERY_BOUNDARY, SET, &[]);
        fake.answer(CMD_BATTERY_BOUNDARY, GET, &[0, 0, 0, 0, 0]);
        let mut ec = EcHid::probe(Box::new(fake.clone())).unwrap();
        for bad in [(54, 50), (101, 60), (80, 49), (100, 95), (60, 60)] {
            assert_eq!(ec.set_charge_window(window(true, bad.0, bad.1)), Err(Error::Range("Charge window")));
        }
        fake.sent.borrow_mut().clear();
        assert_eq!(ec.set_charge_window(window(true, 80, 50)), Ok(window(true, 80, 50)));
        assert_eq!(fake.sent.borrow()[0][..11], [0xA0, 0, 0xA0, 3, 0x0B, 1, 3, 1, 80, 50, 0]);
        assert_eq!(ec.set_charge_window(window(false, 80, 50)), Ok(window(false, 0, 0)));
        fake.stuck.set(true);
        assert!(ec.set_charge_window(window(true, 80, 50)).is_err(), "answered done, kept nothing");
        ec.version = Version { major: 0, minor: 3 };
        assert_eq!(ec.set_charge_window(window(false, 0, 0)), Err(Error::NotPresent("The charge window")));
    }

    #[test]
    fn a_stale_handle_is_opened_again() {
        /// A handle that fails every report.
        struct Stale;
        impl Io for Stale {
            fn set_feature(&self, _: &[u8]) -> Result<()> {
                Err(Error::Os("gone".into()))
            }
            fn get_feature(&self, _: &mut [u8]) -> Result<()> {
                Err(Error::Os("gone".into()))
            }
            fn write(&self, _: &[u8]) -> Result<()> {
                Err(Error::Os("gone".into()))
            }
        }
        let fake = std::rc::Rc::new(FakeEc::v06());
        let mut ec = EcHid::probe(Box::new(fake.clone())).unwrap();
        ec.io.replace(Box::new(Stale));
        assert_eq!(ec.mode(), None);
        let again = fake.clone();
        ec.open = Some(Box::new(move || Ok(Box::new(again.clone()))));
        assert_eq!(ec.mode(), Some(OpMode::Balanced));
        // A mode isn't sent twice, only read back.
        ec.io.replace(Box::new(Stale));
        fake.sent.borrow_mut().clear();
        assert!(ec.set_mode(OpMode::Turbo).is_err());
        assert!(!fake.sent.borrow().iter().any(|r| is_mode_set(r)));
    }

    #[test]
    fn reads_wait_for_a_busy_ec() {
        let fake = std::rc::Rc::new(FakeEc::v06());
        let ec = EcHid::probe(Box::new(fake.clone())).unwrap();
        let answer = |status: u16| {
            for (_, r) in fake.answers.borrow_mut().iter_mut().filter(|(k, _)| *k == (CMD_MODE, GET)) {
                r[1..3].copy_from_slice(&status.to_le_bytes());
            }
            fake.sent.borrow_mut().clear();
            assert_eq!(ec.mode(), None);
            fake.sent.borrow().len()
        };
        assert_eq!((answer(0xE002), answer(UNSUPPORTED)), (5, 1));
    }
}
