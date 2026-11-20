//! Per-key USB keyboards of 2023+ Predator and Nitro laptops: Chicony (VID `0x04F2`) and Sunrex
//! (VID `0x05AF`), on their lighting collection (usage page `0xFF02`). Facts from Acer's
//! `AcerUSBController.dll` (Chicony) and `SunrexUSBKeyboard.dll` (PredatorSense 5.2.109), matching
//! OpenSense; see `analysis/acer_sw/reports/hid_protocols.md`.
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

/// Sunrex effects (`SunrexUSBKeyboard.dll` mode table `0x1800069e3`; it has no Wave).
const SUNREX_EFFECTS: [Effect; 19] = [
    fx("Static", 1),
    fx("Breathing", 2),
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
        }
    }

    /// The effects this keyboard has.
    #[must_use]
    pub fn effects(self) -> &'static [Effect] {
        match self.vendor {
            Vendor::Chicony => &CHICONY_EFFECTS,
            Vendor::Sunrex => &SUNREX_EFFECTS,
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
        let bri = wire_brightness(brightness);
        let speed = 10 - speed.clamp(*SPEEDS.start(), *SPEEDS.end());
        // OpenRGB direction (left 0, right 1) + 1, as both vendors send it.
        let dir = if left { 1 } else { 2 };
        let color_cmd = [0x14, 0x00, 0x00, color.r, color.g, color.b, 0x00];
        let mut steps = match self.vendor {
            // Prepare, clear, effect (colour flag 0 = the chosen colour), colour.
            Vendor::Sunrex => {
                let d = if effect.direction { dir } else { 0 };
                spaced(
                    &[
                        command(&[0xB1]),
                        command(&[0x08, 0x02]),
                        command(&[0x08, 0x02, effect.value, speed, bri, 0x00, d]),
                        command(&color_cmd),
                    ],
                    15,
                )
            }
            // Prepare, colour, effect (colour flag always 1).
            Vendor::Chicony => spaced(
                &[command(&[0xB1]), command(&color_cmd), command(&[0x08, 0x02, effect.value, speed, bri, 0x01, dir])],
                15,
            ),
        };
        if self.repeats() {
            steps.extend(steps.clone());
        }
        steps
    }

    /// Steps switching the lighting off: Sunrex `08 01`; Chicony static at brightness 0.
    #[must_use]
    pub fn off_steps(self) -> Vec<Step> {
        match self.vendor {
            Vendor::Sunrex => vec![Step::Feature(command(&[0x08, 0x01]))],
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
        }
    }

    /// Steps setting every key's colour: `colors[i]` for LED index i (missing = black), at
    /// `brightness` %. Chicony: 512-byte buffer in LED order; Sunrex: 504 bytes by slot.
    #[must_use]
    pub fn per_key_steps(self, keys: &[Key], colors: &[Rgb], brightness: u8, output_len: u16) -> Vec<Step> {
        let mut buf = vec![0u8; if self.vendor == Vendor::Chicony { 512 } else { 504 }];
        for k in keys {
            let c = colors.get(k.led).copied().unwrap_or(Rgb::new(0, 0, 0));
            let at = 4 * k.slot;
            if at + 3 < buf.len() {
                buf[at + 1..at + 4].copy_from_slice(&[c.r, c.g, c.b]);
            }
        }
        let wait = if self.vendor == Vendor::Chicony { 20 } else { 15 };
        let report_len = usize::from(output_len).max(65);
        let mut steps = vec![Step::Feature(command(&[0x12, 0x00, 0x00, 0x08])), Step::Wait(wait)];
        for chunk in buf.chunks(64) {
            let mut report = vec![0u8; report_len];
            report[1..=chunk.len()].copy_from_slice(chunk);
            steps.push(Step::Output(report));
        }
        steps.push(Step::Wait(wait));
        steps.push(Step::Feature(command(&[0x08, 0x02, 0x33, 0x05, wire_brightness(brightness), 0x08, 0x01])));
        steps
    }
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
        assert_eq!(features(&old.effect_steps(SUNREX_EFFECTS[0], red, 100, 5, false)).len(), 8);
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
