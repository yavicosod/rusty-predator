//! Per-key USB keyboards of 2023+ Predator and Nitro laptops: Chicony (VID `0x04F2`) and Sunrex
//! (VID `0x05AF`), on their lighting collection (usage page `0xFF02`). Facts from Acer's
//! `AcerUSBController.dll` (Chicony) and `SunrexUSBKeyboard.dll` (PredatorSense 5.2.109), matching
//! OpenSense. Also the Darfon keyboards (VID
//! `0x0D62`, usage page `0xFF01`) of the PH717-71 and PT917-71: facts from PredatorSense 3's
//! `PSAdminAgent.exe`, matching openhelios, which tested them on a PH717-71.
//!
//! Commands are 9-byte feature reports (`super::command`). Per-key colours go out as eight 64-byte
//! output reports of a colour buffer, between a "prepare" and a "commit" command. Each key's LED
//! index and, on Sunrex, its slot in the buffer come from Acer's tables (`tables/`).

use super::{command, Step};
use crate::protocol::Rgb;

/// Usage page of the keyboards' lighting collection.
pub const USAGE_PAGE: u16 = 0xFF02;
const CHICONY: u16 = 0x04F2;
const SUNREX: u16 = 0x05AF;
const DARFON: u16 = super::darfon::VID;
/// LEDs in a keyboard zone (both vendors).
pub const LEDS: usize = 126;
/// Speeds both vendors accept (wire value `10 - speed`).
pub const SPEEDS: std::ops::RangeInclusive<u8> = 1..=9;

/// Which keyboard it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub vendor: Vendor,
    pub pid: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Chicony,
    Sunrex,
    Darfon,
}

/// A hardware effect: its name and wire value, and whether it takes a direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effect {
    pub name: &'static str,
    pub value: u8,
    pub direction: bool,
}

const fn fx(name: &'static str, value: u8) -> Effect {
    Effect { name, value, direction: false }
}

/// Chicony effects (`AcerUSBController.dll` mode table `0x1800099c3`).
const CHICONY_EFFECTS: [Effect; 13] = [
    fx("Static", 1),
    fx("Breathing", 2),
    Effect { name: "Wave", value: 3, direction: true },
    fx("Snake", 5),
    fx("Ripple", 6),
    fx("Neon", 8),
    fx("Raindrop", 0x0A),
    fx("Lightning", 0x12),
    fx("Spot", 0x25),
    fx("Star", 0x26),
    fx("Fireball", 0x27),
    fx("Snow", 0x28),
    fx("Heartbeat", 0x29),
];

/// Sunrex effects (`SunrexUSBKeyboard.dll` mode table `0x1800069e3`).
const SUNREX_EFFECTS: [Effect; 20] = [
    fx("Static", 1),
    fx("Breathing", 2),
    Effect { name: "Wave", value: 3, direction: true },
    fx("Snake", 5),
    fx("Ripple", 6),
    fx("Neon", 8),
    fx("Raindrop", 0x0A),
    fx("Lightning", 0x12),
    fx("Fireball", 0x27),
    fx("Snow", 0x28),
    fx("Heartbeat", 0x29),
    fx("Dazzling", 0x2A),
    fx("Matrix", 0x2B),
    fx("Swiping", 0x2C),
    fx("Racing", 0x2D),
    fx("Sprouting", 0x2E),
    fx("Disco", 0x2F),
    fx("Ping pong", 0x30),
    fx("Row wave", 0x31),
    fx("Light show", 0x32),
];

/// "Static" of a Darfon keyboard: every key uploaded in one colour (0x33 is the mode the upload's
/// commit command shows).
const DARFON_STATIC: u8 = 0x33;

/// Darfon effects, by PredatorSense 3's names (`PSAdminAgent.exe` `0x14001ad2a`). Wave, Neon and
/// Colorful marquee ignore the colour.
const DARFON_EFFECTS: [Effect; 18] = [
    fx("Static", DARFON_STATIC),
    fx("Breathing", 2),
    Effect { name: "Wave", value: 3, direction: true },
    fx("Press to light", 4),
    fx("Marquee", 5),
    fx("Ripple", 6),
    fx("Neon", 8),
    fx("Colorful marquee", 9),
    fx("Raindrop", 0x0A),
    fx("Circular marquee", 0x0B),
    fx("Hedge", 0x0C),
    Effect { name: "Rotate", value: 0x0D, direction: true },
    fx("Filling", 0x11),
    fx("Lightning", 0x12),
    fx("Motion point", 0x13),
    fx("Shifting", 0x14),
    fx("Zoom", 0x15),
    fx("Water", 0x16),
];

/// The MagForce WASD module's effects, sent through a Sunrex keyboard (`SunrexUSBKeyboard.dll`
/// `MAG_*` modes, the ones PredatorSense 5 and OpenSense offer). Off is the effect `MAG_Off` (0x40).
pub const MAG_EFFECTS: [Effect; 11] = [
    fx("Static", 0x41),
    fx("Breathing", 0x42),
    Effect { name: "Wave", value: 0x43, direction: true },
    fx("Snake", 0x44),
    fx("Neon", 0x45),
    fx("Star", 0x47),
    fx("Rainbow", 0x48),
    fx("Slash", 0x49),
    fx("Blasting", 0x4A),
    fx("Row wave", 0x50),
    fx("Swiping", 0x51),
];
const MAG_OFF: u8 = 0x40;

/// Laptops whose Sunrex keyboard has the MagForce module, as Acer's UI names them (the module
/// itself can't be asked): Helios 16/18 of 2024 and 2025, two of them also spelled with an I.
const MAG_MODELS: [&str; 6] = ["PH16-72", "PH18-72", "PH16-73", "PH18-73", "PH18-I71", "PH18-I72"];

/// Sunrex PID families (`RGBDevice.ini`): 766 (2023), 666/866 (2024), 667/867/767 (2025),
/// 668/868 (2026); the last hex digit is a layout letter A-E.
const SUNREX_FAMILIES: [u16; 8] = [0x766, 0x666, 0x866, 0x667, 0x867, 0x767, 0x668, 0x868];

impl Model {
    /// The keyboard with these USB ids, if it is one of Acer's per-key keyboards.
    #[must_use]
    pub fn from_ids(vid: u16, pid: u16) -> Option<Model> {
        let vendor = match vid {
            CHICONY if matches!(pid, 0x0117 | 0x011A | 0x0119) => Vendor::Chicony,
            SUNREX if SUNREX_FAMILIES.contains(&(pid >> 4)) && (0xA..=0xE).contains(&(pid & 0xF)) => Vendor::Sunrex,
            // US, UK and (0ABC, 0ABD) other layouts.
            DARFON if matches!(pid, 0xFABC | 0xFABE | 0x0ABA..=0x0ABD | 0x6A0C | 0x6A0D | 0x6666 | 0x9A1A | 0x9A1B) => {
                Vendor::Darfon
            }
            _ => return None,
        };
        Some(Model { vendor, pid })
    }

    /// Name shown in the window.
    #[must_use]
    pub fn name(self) -> String {
        match self.vendor {
            Vendor::Chicony => format!("Keyboard (Chicony {:04X})", self.pid),
            Vendor::Sunrex => format!("Keyboard (Sunrex {:04X})", self.pid),
            Vendor::Darfon => format!("Keyboard (Darfon {:04X})", self.pid),
        }
    }

    /// The effects this keyboard has.
    #[must_use]
    pub fn effects(self) -> &'static [Effect] {
        match self.vendor {
            Vendor::Chicony => &CHICONY_EFFECTS,
            Vendor::Sunrex => &SUNREX_EFFECTS,
            Vendor::Darfon => &DARFON_EFFECTS,
        }
    }

    /// The 766 family takes every effect sequence twice (`0x18000c374`).
    fn repeats(self) -> bool {
        self.vendor == Vendor::Sunrex && self.pid >> 4 == 0x766
    }

    /// Steps setting `effect` in `color` at `brightness` % and `speed` (`SPEEDS`), moving
    /// right-to-left (`left` = true) or left-to-right where the effect has a direction.
    #[must_use]
    pub fn effect_steps(self, effect: Effect, color: Rgb, brightness: u8, speed: u8, left: bool) -> Vec<Step> {
        match self.vendor {
            Vendor::Sunrex => self.sunrex_steps(effect, color, brightness, speed, left, 0),
            // Prepare, colour, effect (colour flag always 1, direction always sent).
            Vendor::Chicony => spaced(
                &[
                    command(&[0xB1]),
                    command(&[0x14, 0x00, 0x00, color.r, color.g, color.b, 0x00]),
                    command(&[
                        0x08,
                        0x02,
                        effect.value,
                        wire_speed(speed),
                        wire_brightness(brightness),
                        0x01,
                        dir(left),
                    ]),
                ],
                15,
            ),
            // All 126 indexes, so keys with several LEDs are lit whole.
            Vendor::Darfon if effect.value == DARFON_STATIC => {
                self.upload_steps((0..LEDS).map(|slot| (slot, color)), brightness, 65)
            }
            Vendor::Darfon => {
                let d = if effect.direction { dir(left) } else { 0 };
                let flag = if effect.value == 9 { 8 } else { 1 };
                let mut steps = spaced(
                    &[
                        command(&[0x08, 0x02]),
                        command(&[0x14, 0x00, 0x00, color.r, color.g, color.b, 0x00]),
                        command(&[0x08, 0x00, effect.value, wire_speed(speed), wire_brightness(brightness), flag, d]),
                    ],
                    20,
                );
                steps.push(Step::Wait(100));
                steps
            }
        }
    }

    /// Whether this keyboard has the MagForce module, from the laptop's model name (Sunrex only).
    #[must_use]
    pub fn has_mag_keys(self, product: &str) -> bool {
        let product = product.to_ascii_uppercase();
        self.vendor == Vendor::Sunrex && MAG_MODELS.iter().any(|m| product.contains(m))
    }

    /// Steps setting a MagForce effect (`MAG_EFFECTS`; `None` = off): the Sunrex sequence with the
    /// colour in slot 1, and `MAG_Slash` sent as 0x4C (`SunrexUSBKeyboard.dll` `0x1800017c0`).
    #[must_use]
    pub fn mag_steps(self, effect: Option<Effect>, color: Rgb, brightness: u8, speed: u8, left: bool) -> Vec<Step> {
        let mut e = effect.unwrap_or(fx("Off", MAG_OFF));
        if e.value == 0x49 {
            e.value = 0x4C;
        }
        let slot = u8::from((0x40..=0x4F).contains(&e.value));
        self.sunrex_steps(e, color, brightness, speed, left, slot)
    }

    /// Sunrex: prepare, clear, effect (colour flag 0 = the chosen colour), colour in `slot`; the
    /// 766 family takes it twice.
    fn sunrex_steps(self, effect: Effect, color: Rgb, brightness: u8, speed: u8, left: bool, slot: u8) -> Vec<Step> {
        let d = if effect.direction { dir(left) } else { 0 };
        let mut steps = spaced(
            &[
                command(&[0xB1]),
                command(&[0x08, 0x02]),
                command(&[0x08, 0x02, effect.value, wire_speed(speed), wire_brightness(brightness), 0x00, d]),
                command(&[0x14, 0x00, slot, color.r, color.g, color.b, 0x00]),
            ],
            15,
        );
        if self.repeats() {
            let again = steps.clone();
            steps.push(Step::Wait(15));
            steps.extend(again);
        }
        steps
    }

    /// Steps switching the lighting off: Sunrex `08 01`; Chicony static and Darfon the per-key
    /// colours at brightness 0.
    #[must_use]
    pub fn off_steps(self) -> Vec<Step> {
        match self.vendor {
            Vendor::Sunrex => vec![Step::Feature(command(&[0x08, 0x01]))],
            Vendor::Darfon => vec![commit(0)],
            Vendor::Chicony => spaced(
                &[
                    command(&[0xB1]),
                    command(&[0x08, 0x02]),
                    command(&[0x14, 0, 0, 0, 0, 0, 0]),
                    command(&[0x08, 0x02, 0x01, 0x01, 0x00, 0x01, 0x00]),
                ],
                15,
            ),
        }
    }

    /// The keys of this keyboard (LED index, Acer's key name, buffer slot), or `None` when Acer's
    /// tables don't cover its PID (then only effects work).
    #[must_use]
    pub fn keys(self) -> Option<Vec<Key>> {
        match self.vendor {
            Vendor::Chicony => Some(parse_identity(CHICONY_TABLE)),
            Vendor::Sunrex => sunrex_table(self.pid).map(parse_slots),
            // shortcut: no single keys, Acer's tables go by laptop model and not by PID; add them
            // when someone with a PH717-71 or PT917-71 can check them.
            Vendor::Darfon => None,
        }
    }

    /// Steps setting every key's colour: `colors[i]` for LED index i (missing = black), at
    /// `brightness` %. Chicony: 512-byte buffer in LED order; Sunrex: 504 bytes by slot.
    #[must_use]
    pub fn per_key_steps(self, keys: &[Key], colors: &[Rgb], brightness: u8, output_len: u16) -> Vec<Step> {
        let color = |k: &Key| colors.get(k.led).copied().unwrap_or(Rgb::new(0, 0, 0));
        self.upload_steps(keys.iter().map(|k| (k.slot, color(k))), brightness, output_len)
    }

    /// Steps sending a colour buffer (`00 R G B` per slot) and showing it at `brightness` %.
    fn upload_steps(self, slots: impl Iterator<Item = (usize, Rgb)>, brightness: u8, output_len: u16) -> Vec<Step> {
        // Buffer length, pause around the upload and between its reports (ms).
        let (len, wait, gap) = match self.vendor {
            Vendor::Chicony => (512, 20, 2),
            Vendor::Sunrex => (504, 15, 2),
            Vendor::Darfon => (512, 100, 5),
        };
        let mut buf = vec![0u8; len];
        for (slot, c) in slots {
            let at = 4 * slot;
            if at + 3 < buf.len() {
                buf[at + 1..at + 4].copy_from_slice(&[c.r, c.g, c.b]);
            }
        }
        let report_len = usize::from(output_len).max(65);
        let mut steps = vec![Step::Feature(command(&[0x12, 0x00, 0x00, 0x08])), Step::Wait(wait)];
        for (i, chunk) in buf.chunks(64).enumerate() {
            if i > 0 {
                steps.push(Step::Wait(gap));
            }
            let mut report = vec![0u8; report_len];
            report[1..=chunk.len()].copy_from_slice(chunk);
            steps.push(Step::Output(report));
        }
        steps.push(Step::Wait(wait));
        steps.push(commit(brightness));
        steps
    }
}

/// The command showing the uploaded per-key colours at `brightness` %.
fn commit(brightness: u8) -> Step {
    Step::Feature(command(&[0x08, 0x02, 0x33, 0x05, wire_brightness(brightness), 0x08, 0x01]))
}

/// One key: its LED index, Acer's name for it, and its slot in the colour buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub led: usize,
    pub name: String,
    pub slot: usize,
}

/// Brightness % (0..=100) to the wire's 0..=50 (both vendors' maximum).
fn wire_brightness(pct: u8) -> u8 {
    pct.min(100) / 2
}

/// Speed (`SPEEDS`) to the wire's `10 - speed`.
fn wire_speed(speed: u8) -> u8 {
    10 - speed.clamp(*SPEEDS.start(), *SPEEDS.end())
}

/// OpenRGB direction (left 0, right 1) + 1, as both vendors send it.
fn dir(left: bool) -> u8 {
    if left {
        1
    } else {
        2
    }
}

/// The commands as feature-report steps, `ms` apart.
fn spaced(commands: &[Vec<u8>], ms: u64) -> Vec<Step> {
    let mut steps = Vec::new();
    for (i, c) in commands.iter().enumerate() {
        if i > 0 {
            steps.push(Step::Wait(ms));
        }
        steps.push(Step::Feature(c.clone()));
    }
    steps
}

const CHICONY_TABLE: &str = include_str!("tables/chicony_04F2_0117_011A_0119.txt");

/// Acer's Sunrex table for `pid` (files named after the PIDs they cover).
fn sunrex_table(pid: u16) -> Option<&'static str> {
    let tables: [(&str, &str); 15] = [
        ("766A 766E", include_str!("tables/sunrex_766A_766E.txt")),
        ("766B", include_str!("tables/sunrex_766B.txt")),
        ("766C 766D", include_str!("tables/sunrex_766C_766D.txt")),
        ("767A 767D", include_str!("tables/sunrex_767A_767D.txt")),
        ("767B 767E", include_str!("tables/sunrex_767B_767E.txt")),
        ("666A 866A 667A 867A", include_str!("tables/sunrex_666A_866A_667A_867A.txt")),
        ("666B 866B 667B 867B", include_str!("tables/sunrex_666B_866B_667B_867B.txt")),
        ("666C 866C 667C 867C", include_str!("tables/sunrex_666C_866C_667C_867C.txt")),
        ("666D 866D 667D 867D", include_str!("tables/sunrex_666D_866D_667D_867D.txt")),
        ("666E 866E 667E 867E", include_str!("tables/sunrex_666E_866E_667E_867E.txt")),
        ("668A 868A", include_str!("tables/sunrex_668A_868A.txt")),
        ("668B 868B", include_str!("tables/sunrex_668B_868B.txt")),
        ("668C 868C", include_str!("tables/sunrex_668C_868C.txt")),
        ("668D 868D", include_str!("tables/sunrex_668D_868D.txt")),
        ("668E 868E", include_str!("tables/sunrex_668E_868E.txt")),
    ];
    let id = format!("{pid:04X}");
    tables.iter().find(|(pids, _)| pids.split(' ').any(|p| p == id)).map(|(_, t)| *t)
}

/// Chicony table: one name per line in LED order, `.` = no key; slot = LED index.
fn parse_identity(table: &str) -> Vec<Key> {
    table
        .lines()
        .filter(|l| !l.starts_with('#'))
        .enumerate()
        .filter(|(_, name)| *name != ".")
        .map(|(led, name)| Key { led, name: name.to_string(), slot: led })
        .collect()
}

/// Sunrex table: `led slot name [| name]` per line (`.` = no key, slot -1 = not sent). Where a
/// second name is given (the 666/866/667/867 tables), it is the one that fits the slot map.
fn parse_slots(table: &str) -> Vec<Key> {
    table
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|line| {
            let mut parts = line.splitn(3, ' ');
            let led = parts.next()?.parse().ok()?;
            let slot = usize::try_from(parts.next()?.parse::<i32>().ok()?).ok()?;
            let rest = parts.next()?;
            let name = rest.split(" | ").last()?.trim();
            // Acer sends 504 bytes (slots 0..126); a key mapped past them (666C's JP "Right
            // Space" at 130) never lights, so it isn't offered.
            (name != "." && slot < LEDS).then(|| Key { led, name: name.to_string(), slot })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn features(steps: &[Step]) -> Vec<Vec<u8>> {
        steps.iter().filter_map(|s| if let Step::Feature(r) = s { Some(r.clone()) } else { None }).collect()
    }

    #[test]
    fn identifies_the_keyboards_acer_ships() {
        assert_eq!(Model::from_ids(0x04F2, 0x0117), Some(Model { vendor: Vendor::Chicony, pid: 0x0117 }));
        assert!(Model::from_ids(0x04F2, 0x0118).is_none());
        for pid in [0x766A, 0x766E, 0x666C, 0x867D, 0x668A, 0x868E] {
            assert_eq!(Model::from_ids(0x05AF, pid).map(|m| m.vendor), Some(Vendor::Sunrex), "{pid:04X}");
        }
        for pid in [0x766F, 0x7669, 0x999A, 0x0117] {
            assert!(Model::from_ids(0x05AF, pid).is_none(), "{pid:04X}");
        }
    }

    #[test]
    fn effect_sequences_match_acer_code() {
        let red = Rgb::new(0xFF, 0, 0);
        let sunrex = Model::from_ids(0x05AF, 0x668A).unwrap();
        let s = features(&sunrex.effect_steps(SUNREX_EFFECTS[1], red, 100, 5, false));
        assert_eq!(s.len(), 4);
        assert_eq!(s[0], command(&[0xB1]));
        assert_eq!(s[1], command(&[0x08, 0x02]));
        // Breathing, speed 10-5, brightness 50, colour flag 0, no direction.
        assert_eq!(s[2], command(&[0x08, 0x02, 0x02, 5, 50, 0x00, 0]));
        assert_eq!(s[3], command(&[0x14, 0, 0, 0xFF, 0, 0, 0]));
        // The 766 family sends it all twice.
        let old = Model::from_ids(0x05AF, 0x766A).unwrap();
        let twice = old.effect_steps(SUNREX_EFFECTS[0], red, 100, 5, false);
        assert_eq!(features(&twice).len(), 8);
        assert!(twice.chunks(2).all(|c| c.len() == 1 || c[1] == Step::Wait(15)), "15 ms between all of them");
        // Chicony: prepare, colour, effect with colour flag 1 and direction + 1 always.
        let chicony = Model::from_ids(0x04F2, 0x011A).unwrap();
        let wave = CHICONY_EFFECTS[2];
        let c = features(&chicony.effect_steps(wave, red, 40, 9, true));
        assert_eq!(
            c,
            [command(&[0xB1]), command(&[0x14, 0, 0, 0xFF, 0, 0, 0]), command(&[0x08, 0x02, 3, 1, 20, 1, 1])]
        );
        // Speed is clamped to 1..=9.
        assert_eq!(features(&chicony.effect_steps(wave, red, 100, 0, false))[2][4], 9);
        // Sunrex Wave carries the direction.
        assert_eq!(SUNREX_EFFECTS[2].value, 3);
        assert_eq!(features(&sunrex.effect_steps(SUNREX_EFFECTS[2], red, 100, 5, false))[2][7], 2);
    }

    #[test]
    fn mag_keys_follow_sunrex() {
        let red = Rgb::new(0xFF, 0, 0);
        let sunrex = Model::from_ids(0x05AF, 0x667A).unwrap();
        assert!(sunrex.has_mag_keys("Predator PH18-I72"));
        assert!(sunrex.has_mag_keys("Predator PH16-73") && !sunrex.has_mag_keys("Predator PHN16-72"));
        let chicony = Model::from_ids(0x04F2, 0x011A).unwrap();
        assert!(!chicony.has_mag_keys("Predator PH16-73"));
        // Static: effect 0x41, colour in slot 1.
        let s = features(&sunrex.mag_steps(Some(MAG_EFFECTS[0]), red, 60, 5, true));
        assert_eq!(s[2], command(&[0x08, 0x02, 0x41, 5, 30, 0x00, 0]));
        assert_eq!(s[3], command(&[0x14, 0, 1, 0xFF, 0, 0, 0]));
        // Wave takes the direction; Slash goes out as 0x4C; Off is MAG_Off.
        assert_eq!(features(&sunrex.mag_steps(Some(MAG_EFFECTS[2]), red, 60, 5, true))[2][7], 1);
        let slash = MAG_EFFECTS.iter().find(|e| e.name == "Slash").copied();
        assert_eq!(features(&sunrex.mag_steps(slash, red, 60, 5, true))[2][3], 0x4C);
        assert_eq!(features(&sunrex.mag_steps(None, red, 60, 5, true))[2][3], 0x40);
        // Row wave (0x50) is outside the slot-1 range.
        let row = MAG_EFFECTS.iter().find(|e| e.value == 0x50).copied();
        assert_eq!(features(&sunrex.mag_steps(row, red, 60, 5, true))[3][3], 0);
    }

    #[test]
    fn darfon_keyboards_follow_predatorsense_3() {
        let m = Model::from_ids(0x0D62, 0x9A1B).unwrap();
        assert_eq!((m.vendor, m.keys()), (Vendor::Darfon, None));
        assert!(Model::from_ids(0x0D62, 0xBA51).is_none(), "the cover logo");
        let red = Rgb::new(0xFF, 0, 0);
        let named = |name| *DARFON_EFFECTS.iter().find(|e| e.name == name).unwrap();
        let s = m.effect_steps(named("Breathing"), red, 100, 9, true);
        assert_eq!(
            features(&s),
            [command(&[0x08, 0x02]), command(&[0x14, 0, 0, 0xFF]), command(&[0x08, 0, 2, 1, 50, 1, 0])]
        );
        assert_eq!(s.last(), Some(&Step::Wait(100)));
        // Colorful marquee has flag 8, Wave a direction.
        assert_eq!(features(&m.effect_steps(named("Colorful marquee"), red, 100, 5, true))[2][6..8], [8, 0]);
        assert_eq!(features(&m.effect_steps(named("Wave"), red, 100, 5, false))[2][6..8], [1, 2]);
        // Static uploads one colour to all 126 indexes and nothing behind them.
        let s = m.effect_steps(named("Static"), red, 40, 5, true);
        assert_eq!(s[..2], [Step::Feature(command(&[0x12, 0, 0, 0x08])), Step::Wait(100)]);
        let buf: Vec<u8> = s
            .iter()
            .filter_map(|s| if let Step::Output(r) = s { Some(&r[1..]) } else { None })
            .flatten()
            .copied()
            .collect();
        assert_eq!(buf.len(), 512);
        assert!(buf[..504].chunks(4).all(|c| c == [0, 0xFF, 0, 0]) && buf[504..].iter().all(|&b| b == 0));
        assert_eq!(s.iter().filter(|s| **s == Step::Wait(5)).count(), 7);
        assert_eq!(s.last(), Some(&Step::Feature(command(&[0x08, 0x02, 0x33, 0x05, 20, 0x08, 0x01]))));
        assert_eq!(features(&m.off_steps()), [command(&[0x08, 0x02, 0x33, 0x05, 0, 0x08, 0x01])]);
    }

    #[test]
    fn off_sequences() {
        let sunrex = Model::from_ids(0x05AF, 0x667B).unwrap();
        assert_eq!(features(&sunrex.off_steps()), [command(&[0x08, 0x01])]);
        let chicony = Model::from_ids(0x04F2, 0x0119).unwrap();
        let off = features(&chicony.off_steps());
        assert_eq!(off.last(), Some(&command(&[0x08, 0x02, 0x01, 0x01, 0x00, 0x01, 0x00])));
        assert_eq!(off.last().unwrap()[8], 0xF2, "Acer's constant");
    }

    #[test]
    fn every_table_parses_into_unique_slots() {
        let chicony = Model::from_ids(0x04F2, 0x0117).unwrap().keys().unwrap();
        assert!((90..=126).contains(&chicony.len()), "{}", chicony.len());
        assert!(chicony.iter().all(|k| k.slot == k.led));
        for family in SUNREX_FAMILIES {
            for letter in 0xA..=0xE {
                let model = Model::from_ids(0x05AF, (family << 4) | letter).unwrap();
                let Some(keys) = model.keys() else { continue };
                let mut slots: Vec<usize> = keys.iter().map(|k| k.slot).collect();
                slots.sort_unstable();
                slots.dedup();
                assert_eq!(slots.len(), keys.len(), "duplicate slot in {:04X}", model.pid);
                assert!(keys.iter().all(|k| k.slot < 126 && k.led < LEDS), "{:04X}", model.pid);
                assert!(keys.iter().any(|k| k.name == "Escape"), "{:04X}", model.pid);
            }
        }
        // 767C has no Acer table: effects only.
        assert!(Model::from_ids(0x05AF, 0x767C).unwrap().keys().is_none());
    }

    #[test]
    fn per_key_buffers_follow_the_slot_maps() {
        let red = Rgb::new(0x10, 0x20, 0x30);
        let chicony = Model::from_ids(0x04F2, 0x0117).unwrap();
        let keys = chicony.keys().unwrap();
        let esc = keys.iter().find(|k| k.name == "Escape").unwrap().led;
        let mut colors = vec![Rgb::new(0, 0, 0); LEDS];
        colors[esc] = red;
        let steps = chicony.per_key_steps(&keys, &colors, 100, 65);
        assert_eq!(steps[0], Step::Feature(command(&[0x12, 0, 0, 0x08])));
        assert_eq!(steps.iter().filter(|s| **s == Step::Wait(2)).count(), 7, "a gap between the reports");
        let outputs: Vec<&Vec<u8>> =
            steps.iter().filter_map(|s| if let Step::Output(r) = s { Some(r) } else { None }).collect();
        assert_eq!(outputs.len(), 8);
        assert!(outputs.iter().all(|r| r.len() == 65 && r[0] == 0));
        // Escape is LED 5: bytes 4*5+1.. of the buffer, i.e. report 0 bytes 22..25.
        assert_eq!(outputs[0][21..25], [0, 0x10, 0x20, 0x30]);
        assert_eq!(steps.last(), Some(&Step::Feature(command(&[0x08, 0x02, 0x33, 0x05, 50, 0x08, 0x01]))));
        // Sunrex: 504 bytes (8th report carries 56), Escape at its slot.
        let sunrex = Model::from_ids(0x05AF, 0x668A).unwrap();
        let keys = sunrex.keys().unwrap();
        let k = keys.iter().find(|k| k.name == "Escape").unwrap();
        let mut colors = vec![Rgb::new(0, 0, 0); LEDS];
        colors[k.led] = red;
        let steps = sunrex.per_key_steps(&keys, &colors, 50, 65);
        let mut buf = Vec::new();
        for s in &steps {
            if let Step::Output(r) = s {
                buf.extend_from_slice(&r[1..65]);
            }
        }
        assert_eq!(buf[4 * k.slot + 1..4 * k.slot + 4], [0x10, 0x20, 0x30]);
        assert!(buf[504..].iter().all(|&b| b == 0), "padding after the 504 bytes");
    }
}
