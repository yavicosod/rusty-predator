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
pub mod ec_hid;
pub mod key_options;
pub mod keyboard;
pub mod kyd100;

use crate::controller::{Error, Result};
use crate::protocol::{OpMode, Rgb};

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
            Step::Feature(r) => {
                log_report("feature", r);
                io.set_feature(r)?;
            }
            Step::Output(r) => {
                log_report("output", r);
                io.write(r)?;
            }
            Step::Wait(ms) => std::thread::sleep(std::time::Duration::from_millis(*ms)),
        }
    }
    Ok(())
}

/// Log a report sent to a device: its first 16 bytes and its length.
fn log_report(kind: &str, r: &[u8]) {
    crate::log::line(&format!("HID {kind} {:02X?} ({} bytes)", &r[..r.len().min(16)], r.len()));
}

/// The Acer lighting devices among `infos`, one entry per device (its lighting collection).
#[must_use]
pub fn lighting_devices(infos: &[Info]) -> Vec<(Info, Kind)> {
    infos.iter().filter_map(|i| classify(i).map(|k| (i.clone(), k))).collect()
}

/// What an Acer lighting collection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Per-key USB keyboard (usage page `0xFF02`; Darfon `0xFF01`).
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
        keyboard::USAGE_PAGE if info.vid != darfon::VID => {
            keyboard::Model::from_ids(info.vid, info.pid).map(Kind::Keyboard)
        }
        darfon::USAGE_PAGE if info.vid == darfon::VID => {
            let keyboard = || keyboard::Model::from_ids(info.vid, info.pid).filter(|_| info.feature_len == 9);
            darfon::Part::from_pid(info.pid).map(Kind::Darfon).or_else(|| keyboard().map(Kind::Keyboard))
        }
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
    /// The MagForce WASD module, through its Sunrex keyboard.
    MagKeys(keyboard::Model),
    Darfon(darfon::Light),
    Kyd100(kyd100::Light),
}

/// Brightness (%), speed (1-9; lights with five speeds get half, rounded up) and direction,
/// shared by every HID light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub brightness: u8,
    pub speed: u8,
    /// Right to left (else left to right), for effects with a direction.
    pub left: bool,
}

impl Default for Look {
    fn default() -> Look {
        Look { brightness: 100, speed: 5, left: true }
    }
}

impl Look {
    /// The speed on a 1-5 scale.
    #[must_use]
    pub const fn speed5(self) -> u8 {
        let s = if self.speed < 1 {
            1
        } else if self.speed > 9 {
            9
        } else {
            self.speed
        };
        s.div_ceil(2)
    }
}

impl Light {
    /// Name shown in the window.
    #[must_use]
    pub fn name(&self) -> String {
        match self.target {
            Target::Keyboard(m) => m.name(),
            Target::MagKeys(_) => "MagForce keys (WASD)".to_string(),
            Target::Darfon(l) => l.label().to_string(),
            Target::Kyd100(l) => kyd100::light_name(l.id).unwrap_or("Light").to_string(),
        }
    }

    /// Name for the settings file: the same light has the same key after a restart, wherever it is
    /// in the list.
    #[must_use]
    pub fn key(&self) -> String {
        match self.target {
            Target::Keyboard(m) => format!("keyboard-{:04x}", m.pid),
            Target::MagKeys(_) => "magkeys".to_string(),
            Target::Darfon(darfon::Light::Logo) => "darfon-logo".to_string(),
            Target::Darfon(darfon::Light::Bar) => "darfon-bar".to_string(),
            Target::Darfon(darfon::Light::Ring) => "darfon-ring".to_string(),
            Target::Kyd100(l) => format!("kyd100-{:02x}", l.id),
        }
    }

    /// The KYD100 light id, for a light that is one.
    #[must_use]
    pub const fn kyd100_id(&self) -> Option<u8> {
        match self.target {
            Target::Kyd100(l) => Some(l.id),
            _ => None,
        }
    }

    /// Effect names, in combo order; the first is always "Off".
    #[must_use]
    pub fn effects(&self) -> Vec<&'static str> {
        match self.target {
            Target::Kyd100(l) => l.modes().iter().map(|m| m.label()).collect(),
            _ => std::iter::once("Off").chain(self.usb_effects().iter().map(|e| e.name)).collect(),
        }
    }

    /// The effects of a USB light, Off not included (empty for a KYD100 light, which has modes).
    fn usb_effects(&self) -> &'static [keyboard::Effect] {
        match self.target {
            Target::Keyboard(m) => m.effects(),
            Target::MagKeys(_) => &keyboard::MAG_EFFECTS,
            Target::Darfon(l) => l.effects(),
            Target::Kyd100(_) => &[],
        }
    }

    /// The wire values of `effects`, in the same order (Off is 0, KYD100's 1). Saved instead of
    /// the index, which changes with the light's capabilities.
    #[must_use]
    pub fn effect_values(&self) -> Vec<u8> {
        match self.target {
            Target::Kyd100(l) => l.modes().iter().map(|m| *m as u8).collect(),
            _ => std::iter::once(0).chain(self.usb_effects().iter().map(|e| e.value)).collect(),
        }
    }

    /// Steps applying effect `index` (of `effects`; 0 is Off) in `color` with `look`.
    #[must_use]
    pub fn effect_steps(&self, index: usize, color: Rgb, look: Look) -> Vec<Step> {
        let effect = index.checked_sub(1).and_then(|i| self.usb_effects().get(i)).copied();
        match self.target {
            Target::Keyboard(m) => match effect {
                Some(e) => m.effect_steps(e, color, look.brightness, look.speed, look.left),
                None => m.off_steps(),
            },
            Target::MagKeys(m) => m.mag_steps(effect, color, look.brightness, look.speed, look.left),
            Target::Darfon(l) => l.steps(effect, color, look.brightness, look.speed5(), look.left),
            Target::Kyd100(l) => {
                let mode = l.modes().get(index).copied().unwrap_or(kyd100::Mode::Off);
                l.steps(mode, color, look, self.info.feature_len)
            }
        }
    }

    /// How many zones of this light can have a colour of their own (0 = none, `apply_zones`).
    #[must_use]
    pub fn color_zones(&self) -> usize {
        match self.target {
            Target::Kyd100(l) => l.color_zones(),
            _ => 0,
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
    pub fn apply(&self, index: usize, color: Rgb, look: Look) -> Result<()> {
        run(&bus::Device::open(&self.info.path)?, &self.effect_steps(index, color, look))
    }

    /// Open the device and give zone i (0 = left) `colors[i]`, Static.
    ///
    /// # Errors
    /// `Error::NotPresent` for a light without zones, `Error::Os` from the device.
    pub fn apply_zones(&self, colors: &[Rgb], look: Look) -> Result<()> {
        match self.target {
            Target::Kyd100(l) if l.color_zones() > 0 => {
                run(&bus::Device::open(&self.info.path)?, &l.zone_steps(colors, look, self.info.feature_len))
            }
            _ => Err(Error::NotPresent("Zone colours")),
        }
    }

    /// Open the device and show the colour of operating mode `mode` on the mode key; does nothing
    /// for a mode without a colour.
    ///
    /// # Errors
    /// `Error::NotPresent` for a light other than the mode key, `Error::Os` from the device.
    pub fn show_mode(&self, mode: OpMode) -> Result<()> {
        if self.kyd100_id() != Some(kyd100::MODE_KEY) {
            return Err(Error::NotPresent("The mode key light"));
        }
        match kyd100::mode_key_step(mode, self.info.feature_len) {
            Some(step) => run(&bus::Device::open(&self.info.path)?, &[step]),
            None => Ok(()),
        }
    }

    /// Open the keyboard and send per-key `colors` (by LED index) at the brightness of `look`.
    ///
    /// # Errors
    /// `Error::NotPresent` for a light without keys, `Error::Os` from the device.
    pub fn apply_keys(&self, colors: &[Rgb], look: Look) -> Result<()> {
        let (Target::Keyboard(m), Some(keys)) = (self.target, self.keys()) else {
            return Err(Error::NotPresent("Per-key lighting"));
        };
        let steps = m.per_key_steps(&keys, colors, look.brightness, self.info.output_len);
        run(&bus::Device::open(&self.info.path)?, &steps)
    }
}

/// Every Acer light on this laptop (`product` is its model name, which tells whether a Sunrex
/// keyboard has the MagForce module). Read-only: lists the HID collections and asks each KYD100
/// device for its light list and what each light can do (feature-report reads).
#[must_use]
pub fn detect(product: &str) -> Vec<Light> {
    let mut lights = Vec::new();
    for (info, kind) in lighting_devices(&bus::list()) {
        match kind {
            Kind::Keyboard(m) => {
                lights.push(Light { info: info.clone(), target: Target::Keyboard(m) });
                if m.has_mag_keys(product) {
                    lights.push(Light { info, target: Target::MagKeys(m) });
                }
            }
            Kind::Darfon(part) => {
                lights.extend(part.lights().iter().map(|&l| Light { info: info.clone(), target: Target::Darfon(l) }));
            }
            Kind::Kyd100 => {
                let Ok(device) = bus::Device::open(&info.path) else { continue };
                let mut reply = kyd100::list_request(info.feature_len);
                if device.get_feature(&mut reply).is_ok() {
                    lights.extend(kyd100::parse_list(&reply).into_iter().map(|id| {
                        let mut light = kyd100::Light::read(&device, id, info.feature_len);
                        // ENE's KB5130 flashes random zones in Shifting.
                        if let (0x0CF2, 0x5130, Some(a)) = (info.vid, info.pid, &mut light.attributes) {
                            a.capability &= !0x80;
                        }
                        Light { info: info.clone(), target: Target::Kyd100(light) }
                    }));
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
        assert!(matches!(classify(&info(0x0D62, 0x9A1B, 0xFF01)), Some(Kind::Keyboard(_))), "Darfon keyboard");
        assert_eq!(classify(&Info { feature_len: 65, ..info(0x0D62, 0x9A1B, 0xFF01) }), None);
        assert_eq!(classify(&info(0x0D62, 0x9A1B, 0xFF02)), None);
        assert_eq!(classify(&info(0x048D, 0xC985, 0xFF5A)), Some(Kind::Kyd100));
        assert_eq!(classify(&info(0x1025, 0x174B, 0xFF05)), None);
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;

    fn info() -> Info {
        Info {
            path: String::new(),
            vid: 0x05AF,
            pid: 0x667A,
            usage_page: 0xFF02,
            usage: 0,
            feature_len: 9,
            output_len: 65,
        }
    }

    #[test]
    fn look_and_mag_keys_reach_the_devices() {
        assert_eq!([1, 2, 3, 9, 0, 12].map(|speed| Look { speed, ..Look::default() }.speed5()), [1, 1, 2, 5, 1, 5]);
        let m = keyboard::Model::from_ids(0x05AF, 0x667A).unwrap();
        let mag = Light { info: info(), target: Target::MagKeys(m) };
        assert_eq!(mag.effects()[..2], ["Off", "Static"]);
        let look = Look { brightness: 40, speed: 9, left: true };
        assert_eq!(
            mag.effect_steps(1, Rgb::new(1, 2, 3), look),
            m.mag_steps(Some(keyboard::MAG_EFFECTS[0]), Rgb::new(1, 2, 3), 40, 9, true)
        );
        assert_eq!(mag.effect_steps(0, Rgb::new(1, 2, 3), look), m.mag_steps(None, Rgb::new(1, 2, 3), 40, 9, true));
        // A KYD100 light bar gets the 1-5 speed, the keyboard the 1-9 one.
        let kyd = |id| Light { info: info(), target: Target::Kyd100(kyd100::Light { id, attributes: None }) };
        let (bar, kb) = (kyd(0x22), kyd(0x21));
        let speed_of = |l: &Light| match &l.effect_steps(1, Rgb::new(0, 0, 0), look)[0] {
            Step::Feature(r) => r[4],
            _ => 0,
        };
        assert_eq!((speed_of(&bar), speed_of(&kb)), (5, 9));
    }

    #[test]
    fn lights_have_stable_keys_and_effect_values() {
        let light = |target| Light { info: info(), target };
        let sunrex = keyboard::Model::from_ids(0x05AF, 0x667A).unwrap();
        let kyd = |id| Target::Kyd100(kyd100::Light { id, attributes: None });
        let all = [
            Target::Keyboard(sunrex),
            Target::MagKeys(sunrex),
            Target::Darfon(darfon::Light::Logo),
            Target::Darfon(darfon::Light::Bar),
            Target::Darfon(darfon::Light::Ring),
            kyd(0x21),
            kyd(0x65),
        ]
        .map(light);
        let mut keys: Vec<String> = all.iter().map(Light::key).collect();
        assert_eq!((keys[0].as_str(), keys[6].as_str()), ("keyboard-667a", "kyd100-65"));
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), all.len());
        for l in &all {
            let mut values = l.effect_values();
            assert_eq!(values.len(), l.effects().len());
            values.sort_unstable();
            values.dedup();
            assert_eq!(values.len(), l.effects().len(), "{}", l.key());
        }
        assert_eq!((all[5].effect_values()[..3].to_vec(), all[0].effect_values()[1]), (vec![1, 2, 4], 1));
        assert_eq!(all[6].kyd100_id(), Some(0x65));
        assert_eq!(all[5].show_mode(OpMode::Turbo), Err(Error::NotPresent("The mode key light")));
        assert_eq!(all[0].apply_zones(&[], Look::default()), Err(Error::NotPresent("Zone colours")));
    }
}
