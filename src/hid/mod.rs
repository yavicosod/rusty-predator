//! Acer's HID lighting devices on 2023+ laptops, next to the WMI interface: per-key USB keyboards
//! (Chicony, Sunrex), Darfon lights (logo, light bar, ring) and the EC's KYD100 zoned lighting.
//!
//! Every protocol here was confirmed in Acer's own PredatorSense 5.2.109 binaries
//! (`AcerUSBController.dll`, `SunrexUSBKeyboard.dll`, `DarfonUSBController.dll`,
//! `AcerECKeyboardController.dll`) and matches an independent tool (OpenSense / PreySense), but
//! none was tested on such hardware here, so every write needs `Settings::experimental`.
//!
//! Layers: `bus` finds and opens HID interfaces (Win32); the protocol modules are pure and only
//! build `Step` lists, which `run` sends through an `Io`.

pub mod bus;
pub mod darfon;
pub mod keyboard;
pub mod kyd100;

use crate::controller::{Error, Result};
use crate::protocol::Rgb;

/// One HID top-level collection found on the machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    /// Device interface path (opens the collection).
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub usage_page: u16,
    pub usage: u16,
    /// Feature and output report lengths, report ID byte included.
    pub feature_len: u16,
    pub output_len: u16,
}

/// Report I/O to one opened collection (`bus::Device`, or a recorder in tests).
pub trait Io {
    /// Send a feature report (byte 0 is the report ID).
    ///
    /// # Errors
    /// `Error::Os` when the device refuses it.
    fn set_feature(&self, report: &[u8]) -> Result<()>;
    /// Read a feature report into `report` (byte 0 set to the report ID by the caller).
    ///
    /// # Errors
    /// `Error::Os` when the device refuses it.
    fn get_feature(&self, report: &mut [u8]) -> Result<()>;
    /// Send an output report (byte 0 is the report ID).
    ///
    /// # Errors
    /// `Error::Os` when the write fails.
    fn write(&self, report: &[u8]) -> Result<()>;
}

/// One step of a device command sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Feature(Vec<u8>),
    Output(Vec<u8>),
    /// Pause, in milliseconds (the devices need time between some reports).
    Wait(u64),
}

/// Send `steps` in order; stops at the first failure.
///
/// # Errors
/// The first `Io` error.
pub fn run(io: &dyn Io, steps: &[Step]) -> Result<()> {
    for step in steps {
        match step {
            Step::Feature(r) => io.set_feature(r)?,
            Step::Output(r) => io.write(r)?,
            Step::Wait(ms) => std::thread::sleep(std::time::Duration::from_millis(*ms)),
        }
    }
    Ok(())
}

/// The Acer lighting devices among `infos`, one entry per device (its lighting collection).
#[must_use]
pub fn lighting_devices(infos: &[Info]) -> Vec<(Info, Kind)> {
    infos.iter().filter_map(|i| classify(i).map(|k| (i.clone(), k))).collect()
}

/// What an Acer lighting collection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Per-key USB keyboard (usage page `0xFF02`).
    Keyboard(keyboard::Model),
    /// Darfon light (usage page `0xFF01`).
    Darfon(darfon::Part),
    /// EC zoned lighting (usage page `0xFF5A`), lights listed by the device.
    Kyd100,
}

/// The kind of `info`, if it is one of Acer's lighting collections.
#[must_use]
pub fn classify(info: &Info) -> Option<Kind> {
    match info.usage_page {
        keyboard::USAGE_PAGE => keyboard::Model::from_ids(info.vid, info.pid).map(Kind::Keyboard),
        darfon::USAGE_PAGE if info.vid == darfon::VID => darfon::Part::from_pid(info.pid).map(Kind::Darfon),
        kyd100::USAGE_PAGE => Some(Kind::Kyd100),
        _ => None,
    }
}

/// One controllable light: a whole keyboard, a logo, a light bar, a key...
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Light {
    pub info: Info,
    pub target: Target,
}

/// What a `Light` drives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Keyboard(keyboard::Model),
    Darfon(darfon::Light),
    /// A KYD100 light, by id.
    Kyd100(u8),
}

impl Light {
    /// Name shown in the window.
    #[must_use]
    pub fn name(&self) -> String {
        match self.target {
            Target::Keyboard(m) => m.name(),
            Target::Darfon(l) => l.label().to_string(),
            Target::Kyd100(id) => kyd100::light_name(id).unwrap_or("Light").to_string(),
        }
    }

    /// Effect names, in combo order; the first is always "Off".
    #[must_use]
    pub fn effects(&self) -> Vec<&'static str> {
        match self.target {
            Target::Keyboard(m) => std::iter::once("Off").chain(m.effects().iter().map(|e| e.name)).collect(),
            Target::Darfon(_) => darfon::Effect::ALL.iter().map(|e| e.label()).collect(),
            Target::Kyd100(_) => kyd100::Mode::ALL.iter().map(|m| m.label()).collect(),
        }
    }

    /// Steps applying effect `index` (of `effects`) in `color` at full brightness.
    #[must_use]
    pub fn effect_steps(&self, index: usize, color: Rgb) -> Vec<Step> {
        match self.target {
            Target::Keyboard(m) => match index.checked_sub(1).and_then(|i| m.effects().get(i)) {
                Some(&e) => m.effect_steps(e, color, 100, 5, true),
                None => m.off_steps(),
            },
            Target::Darfon(l) => {
                l.steps(darfon::Effect::ALL.get(index).copied().unwrap_or(darfon::Effect::Off), color, 100)
            }
            Target::Kyd100(id) => {
                let mode = kyd100::Mode::ALL.get(index).copied().unwrap_or(kyd100::Mode::Off);
                vec![kyd100::update(id, mode, color, 100, self.info.feature_len)]
            }
        }
    }

    /// The keys of a per-key keyboard (`None` for other lights or keyboards without a table).
    #[must_use]
    pub fn keys(&self) -> Option<Vec<keyboard::Key>> {
        match self.target {
            Target::Keyboard(m) => m.keys(),
            _ => None,
        }
    }

    /// Open the device and send effect `index` in `color`.
    ///
    /// # Errors
    /// `Error::Os` when the device can't be opened or refuses a report.
    pub fn apply(&self, index: usize, color: Rgb) -> Result<()> {
        run(&bus::Device::open(&self.info.path)?, &self.effect_steps(index, color))
    }

    /// Open the keyboard and send per-key `colors` (by LED index).
    ///
    /// # Errors
    /// `Error::NotPresent` for a light without keys, `Error::Os` from the device.
    pub fn apply_keys(&self, colors: &[Rgb]) -> Result<()> {
        let (Target::Keyboard(m), Some(keys)) = (self.target, self.keys()) else {
            return Err(Error::NotPresent("Per-key lighting"));
        };
        run(&bus::Device::open(&self.info.path)?, &m.per_key_steps(&keys, colors, 100, self.info.output_len))
    }
}

/// Every Acer light on this laptop. Read-only: lists the HID collections and asks each KYD100
/// device for its light list (a feature-report read).
#[must_use]
pub fn detect() -> Vec<Light> {
    let mut lights = Vec::new();
    for (info, kind) in lighting_devices(&bus::list()) {
        match kind {
            Kind::Keyboard(m) => lights.push(Light { info, target: Target::Keyboard(m) }),
            Kind::Darfon(part) => {
                lights.extend(part.lights().iter().map(|&l| Light { info: info.clone(), target: Target::Darfon(l) }));
            }
            Kind::Kyd100 => {
                let mut reply = kyd100::list_request(info.feature_len);
                let listed = bus::Device::open(&info.path).and_then(|d| d.get_feature(&mut reply)).is_ok();
                if listed {
                    lights.extend(
                        kyd100::parse_list(&reply)
                            .into_iter()
                            .map(|id| Light { info: info.clone(), target: Target::Kyd100(id) }),
                    );
                }
            }
        }
    }
    lights
}

/// The 9-byte command feature report the keyboards and Darfon lights use: report ID 0, seven
/// command bytes, and `0xFF - sum(command bytes)` (Acer computes `!sum`).
#[must_use]
pub fn command(bytes: &[u8]) -> Vec<u8> {
    let mut r = vec![0u8; 9];
    for (dst, b) in r[1..8].iter_mut().zip(bytes) {
        *dst = *b;
    }
    let sum = r[1..8].iter().fold(0u8, |s, &b| s.wrapping_add(b));
    r[8] = 0xFF - sum;
    r
}

#[cfg(test)]
pub(crate) mod test_io {
    use super::{Io, Result, Step};
    use std::cell::RefCell;

    /// Records the reports sent, as `Step`s (no waits).
    #[derive(Default)]
    pub struct Recorder {
        pub sent: RefCell<Vec<Step>>,
        /// Answer for `get_feature` (copied into the caller's buffer).
        pub feature_reply: RefCell<Vec<u8>>,
    }

    impl Io for Recorder {
        fn set_feature(&self, report: &[u8]) -> Result<()> {
            self.sent.borrow_mut().push(Step::Feature(report.to_vec()));
            Ok(())
        }
        fn get_feature(&self, report: &mut [u8]) -> Result<()> {
            let reply = self.feature_reply.borrow();
            let n = report.len().min(reply.len());
            report[..n].copy_from_slice(&reply[..n]);
            Ok(())
        }
        fn write(&self, report: &[u8]) -> Result<()> {
            self.sent.borrow_mut().push(Step::Output(report.to_vec()));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_checksum_matches_acer_constants() {
        // From Acer's code: `B1 .. 4E`, `08 02 .. F5`, `12 00 00 08 .. E5`, `88 .. 77`.
        assert_eq!(command(&[0xB1]), [0, 0xB1, 0, 0, 0, 0, 0, 0, 0x4E]);
        assert_eq!(command(&[0x08, 0x02]), [0, 8, 2, 0, 0, 0, 0, 0, 0xF5]);
        assert_eq!(command(&[0x12, 0, 0, 0x08]), [0, 0x12, 0, 0, 8, 0, 0, 0, 0xE5]);
        assert_eq!(command(&[0x88])[8], 0x77);
        // Wrapping sum, extra bytes ignored.
        assert_eq!(command(&[0xFF, 0xFF, 0, 0, 0, 0, 0, 0xAA])[8], 0x01);
    }

    #[test]
    fn steps_run_in_order_and_stop_at_failure() {
        let rec = test_io::Recorder::default();
        let steps = [Step::Feature(vec![0, 1]), Step::Wait(0), Step::Output(vec![0, 2])];
        run(&rec, &steps).unwrap();
        assert_eq!(*rec.sent.borrow(), [Step::Feature(vec![0, 1]), Step::Output(vec![0, 2])]);
    }

    #[test]
    fn classifies_only_acer_lighting_collections() {
        let info = |vid, pid, usage_page| Info {
            path: String::new(),
            vid,
            pid,
            usage_page,
            usage: 1,
            feature_len: 9,
            output_len: 65,
        };
        assert!(matches!(classify(&info(0x04F2, 0x0117, 0xFF02)), Some(Kind::Keyboard(_))));
        assert!(matches!(classify(&info(0x05AF, 0x668A, 0xFF02)), Some(Kind::Keyboard(_))));
        assert_eq!(classify(&info(0x05AF, 0x668A, 0x0001)), None, "the keyboard's typing collection");
        assert_eq!(classify(&info(0x1234, 0x0117, 0xFF02)), None);
        assert!(matches!(classify(&info(0x0D62, 0xBA51, 0xFF01)), Some(Kind::Darfon(_))));
        assert_eq!(classify(&info(0x0D62, 0x9A1B, 0xFF01)), None, "Darfon keyboard: no per-key support");
        assert_eq!(classify(&info(0x048D, 0xC985, 0xFF5A)), Some(Kind::Kyd100));
        assert_eq!(classify(&info(0x1025, 0x174B, 0xFF05)), None);
    }
}
