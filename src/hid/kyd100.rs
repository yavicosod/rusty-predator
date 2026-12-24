//! The EC's KYD100 zoned lighting on 2024+ models (usage page `0xFF5A`, any vendor): keyboard
//! zones, light bars, logos and the Turbo/Mode keys, each a "light" the device lists. Facts from
//! Acer's `AcerECKeyboardController.dll` / `AcerECLightbarController.dll` (PredatorSense 5.2.109),
//! matching OpenSense and PreySense.
//!
//! Feature report `A1` lists the lights (count, then ids); `A2` picks one and `A3` then describes it
//! (`Attributes`); `A4` updates one: id, mode, brightness, speed, direction, R, G, B, zone mask (u16). Acer packs the `A4` fields at the positions the HID
//! descriptor gives; this uses the layout PreySense sends on its ENE KB5130 (`EnekRgbClient`).
//! shortcut: fixed A4 layout, read field positions from the descriptor if a model disagrees.

use super::{Io, Look, Step};
use crate::protocol::{OpMode, Rgb};
use std::time::Duration;

/// Usage page of the KYD100 lighting collection.
pub const USAGE_PAGE: u16 = 0xFF5A;
const LIST: u8 = 0xA1;
const SELECT: u8 = 0xA2;
const DESCRIBE: u8 = 0xA3;
const UPDATE: u8 = 0xA4;

/// Name of light `id` (`AcerECLightbarController.dll` factories), or `None` for an unknown id.
#[must_use]
pub fn light_name(id: u8) -> Option<&'static str> {
    Some(match id {
        0x20 => "Light bar",
        0x21 => "Keyboard",
        0x22 => "Front light bar",
        0x23 => "Left light bar",
        0x24 => "Right light bar",
        0x25 => "Rear light bar",
        0x64 => "Turbo key",
        0x65 => "Mode key",
        0x80 => "Logo",
        0x83 => "Cover logo",
        0x84 => "Base logo",
        _ => return None,
    })
}

/// Modes (wire values, `AcerECKeyboardController.dll` `0x1800081a0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off = 1,
    Static = 2,
    Breathing = 4,
    Neon = 5,
    Wave = 7,
    Shifting = 8,
    Zoom = 9,
    Meteor = 10,
    Twinkling = 11,
    Combo = 12,
    Ripple = 13,
    Snake = 14,
    Disco = 15,
}

/// The keyboard's modes (`RGBController_AcerHIDKeyboard` `0x18000c970`), offered where the
/// device's capability word has them: a mode without its bit can freeze the keyboard.
const KEYBOARD_MODES: [Mode; 13] = [
    Mode::Off,
    Mode::Static,
    Mode::Breathing,
    Mode::Neon,
    Mode::Wave,
    Mode::Shifting,
    Mode::Zoom,
    Mode::Meteor,
    Mode::Twinkling,
    Mode::Combo,
    Mode::Ripple,
    Mode::Snake,
    Mode::Disco,
];

/// The same for light bars, and for logos and the Turbo/Mode keys (EC light-bar controllers).
const BAR_MODES: [Mode; 6] = [Mode::Off, Mode::Static, Mode::Breathing, Mode::Neon, Mode::Wave, Mode::Twinkling];
const LOGO_MODES: [Mode; 4] = [Mode::Off, Mode::Static, Mode::Breathing, Mode::Neon];

/// Capabilities assumed when a device doesn't describe a light (`Attributes`).
const KEYBOARD_FALLBACK: u32 = 0x758;
const LIGHT_FALLBACK: u32 = 0x8;

/// The keyboard light's id.
pub const KEYBOARD: u8 = 0x21;
/// The mode key's id.
pub const MODE_KEY: u8 = 0x65;
/// Most zones a zone mask holds.
const MAX_ZONES: u8 = 16;

/// What an `A3` answer says about a light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attributes {
    pub zones: u8,
    /// Bit n: wire mode n + 1.
    pub capability: u32,
}

/// The attributes of light `id` in an `A3` answer: zones at byte 4, capability at bytes 5-8.
#[must_use]
pub fn parse_attributes(id: u8, r: &[u8]) -> Option<Attributes> {
    let capability = u32::from_le_bytes(r.get(5..9)?.try_into().ok()?);
    (r[0] == DESCRIBE && r[1] == id).then_some(Attributes { zones: r[4], capability })
}

/// One light of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    pub id: u8,
    pub attributes: Option<Attributes>,
}

impl Light {
    /// Ask an open device to describe light `id` (reports of `len` bytes): up to 5 tries, 20 ms
    /// after each selection. Changes nothing: `A2` only selects what `A3` describes.
    #[must_use]
    pub fn read(io: &dyn Io, id: u8, len: u16) -> Light {
        let ask = || {
            let mut r = vec![0u8; usize::from(len).max(9)];
            r[..2].copy_from_slice(&[SELECT, id]);
            io.set_feature(&r).ok()?;
            std::thread::sleep(Duration::from_millis(20));
            r.fill(0);
            r[0] = DESCRIBE;
            io.get_feature(&mut r).ok()?;
            parse_attributes(id, &r)
        };
        Light { id, attributes: (0..5).find_map(|_| ask()) }
    }

    /// The modes this light offers, Off first.
    #[must_use]
    pub fn modes(self) -> Vec<Mode> {
        let (list, fallback) = match self.id {
            KEYBOARD => (&KEYBOARD_MODES[..], KEYBOARD_FALLBACK),
            0x20 | 0x22..=0x25 => (&BAR_MODES[..], LIGHT_FALLBACK),
            _ => (&LOGO_MODES[..], LIGHT_FALLBACK),
        };
        let capability = self.attributes.map_or(fallback, |a| a.capability);
        let has = |m: Mode| matches!(m, Mode::Off | Mode::Static) || capability >> (m as u8 - 1) & 1 != 0;
        list.iter().copied().filter(|m| has(*m)).collect()
    }

    /// Zones the light says it has, 1 to 16; `None` when it didn't say.
    fn zones(self) -> Option<u8> {
        self.attributes.map(|a| a.zones.min(MAX_ZONES)).filter(|&z| z > 0)
    }

    /// How many zones can have a colour of their own (0 = none: not a keyboard, or one zone).
    #[must_use]
    pub fn color_zones(self) -> usize {
        self.zones().filter(|&z| self.id == KEYBOARD && z > 1).map_or(0, usize::from)
    }

    /// Steps setting `mode` in `color` with `look`, on every zone. Reports are `len` bytes long.
    #[must_use]
    pub fn steps(self, mode: Mode, color: Rgb, look: Look, len: u16) -> Vec<Step> {
        if self.id == KEYBOARD {
            // Never mask 0, which the keyboard ignores.
            let mask = (1u32 << self.zones().unwrap_or(4)) - 1;
            return vec![update(self.id, mode, color, look, u16::try_from(mask).unwrap_or(u16::MAX), len)];
        }
        if mode != Mode::Static {
            return vec![update(self.id, mode, color, look, 0, len)];
        }
        // Static goes out LED by LED.
        let leds = usize::from(self.zones().unwrap_or(1));
        self.zone_steps(&vec![color; leds], look, len)
    }

    /// Steps setting zone i (0 = left) to `colors[i]`, Static.
    #[must_use]
    pub fn zone_steps(self, colors: &[Rgb], look: Look, len: u16) -> Vec<Step> {
        let mut steps = Vec::new();
        for (i, &c) in colors.iter().take(usize::from(self.zones().unwrap_or(1))).enumerate() {
            if i > 0 {
                steps.push(Step::Wait(20));
            }
            steps.push(update(self.id, Mode::Static, c, look, 1 << i, len));
        }
        steps
    }
}

/// The colour Acer's lighting service gives the mode key in operating mode `mode`.
const fn mode_color(mode: OpMode) -> Option<Rgb> {
    Some(match mode {
        OpMode::Eco => Rgb::new(0x10, 0xDC, 0x00),
        OpMode::Quiet => Rgb::new(0xFF, 0xFF, 0xFF),
        OpMode::Balanced => Rgb::new(0x00, 0xAE, 0xC7),
        OpMode::Performance => Rgb::new(0x2E, 0x09, 0xC7),
        OpMode::Turbo => Rgb::new(0xC7, 0x00, 0xFF),
        OpMode::CoolBoost => return None,
    })
}

/// Step showing `mode`'s colour on the mode key. Static on purpose: Acer's own effect 6 also
/// flashes the keyboard and freezes the logo in that colour.
#[must_use]
pub fn mode_key_step(mode: OpMode, len: u16) -> Option<Step> {
    let look = Look { brightness: 100, speed: 1, left: false };
    mode_color(mode).map(|c| update(MODE_KEY, Mode::Static, c, look, 0, len))
}

impl Mode {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::Static => "Static",
            Mode::Breathing => "Breathing",
            Mode::Neon => "Neon",
            Mode::Wave => "Wave",
            Mode::Shifting => "Shifting",
            Mode::Zoom => "Zoom",
            Mode::Meteor => "Meteor",
            Mode::Twinkling => "Twinkling",
            Mode::Combo => "Combo",
            Mode::Ripple => "Ripple",
            Mode::Snake => "Snake",
            Mode::Disco => "Disco",
        }
    }
}

/// An empty `A1` report of `len` bytes to read the light list into.
#[must_use]
pub fn list_request(len: u16) -> Vec<u8> {
    let mut r = vec![0u8; usize::from(len).max(2)];
    r[0] = LIST;
    r
}

/// The known light ids in an `A1` answer: count at byte 1, ids after it.
#[must_use]
pub fn parse_list(reply: &[u8]) -> Vec<u8> {
    let count = usize::from(*reply.get(1).unwrap_or(&0));
    reply.iter().skip(2).take(count).copied().filter(|id| light_name(*id).is_some()).collect()
}

/// Step updating light `id`: `mode` in `color` with `look` (speed 1-9 on the keyboard, 1-5 on other
/// lights; direction 2 = right to left, 1 = left to right) on the zones of `mask`, padded to the
/// device's feature-report length `len`. Neon and Wave take no colour.
#[must_use]
pub fn update(id: u8, mode: Mode, color: Rgb, look: Look, mask: u16, len: u16) -> Step {
    let c = if matches!(mode, Mode::Neon | Mode::Wave) { Rgb::new(0, 0, 0) } else { color };
    let speed = if id == KEYBOARD { look.speed.clamp(1, 9) } else { look.speed5() };
    let [lo, hi] = mask.to_le_bytes();
    let mut r = vec![0u8; usize::from(len).max(11)];
    r[..11].copy_from_slice(&[
        UPDATE,
        id,
        mode as u8,
        look.brightness.min(100),
        speed,
        if look.left { 2 } else { 1 },
        c.r,
        c.g,
        c.b,
        lo,
        hi,
    ]);
    Step::Feature(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::test_io::Recorder;

    const RED: Rgb = Rgb::new(1, 2, 3);
    const LOOK: Look = Look { brightness: 100, speed: 9, left: true };

    fn light(id: u8, zones: u8, capability: u32) -> Light {
        Light { id, attributes: Some(Attributes { zones, capability }) }
    }

    fn reports(steps: &[Step]) -> Vec<&[u8]> {
        steps.iter().filter_map(|s| if let Step::Feature(r) = s { Some(&r[..11]) } else { None }).collect()
    }

    #[test]
    fn list_and_update_reports() {
        assert_eq!(list_request(16)[..2], [0xA1, 0]);
        assert_eq!(list_request(0).len(), 2);
        // Unknown ids are dropped, the count limits the list.
        assert_eq!(parse_list(&[0xA1, 3, 0x21, 0x99, 0x80, 0x22]), [0x21, 0x80]);
        assert_eq!(parse_list(&[0xA1]), Vec::<u8>::new());
        let look = Look { brightness: 150, ..LOOK };
        let Step::Feature(r) = update(0x21, Mode::Static, RED, look, 0x010F, 16) else { panic!() };
        assert_eq!(r.len(), 16);
        assert_eq!(r[..11], [0xA4, 0x21, 2, 100, 9, 2, 1, 2, 3, 0x0F, 0x01]);
        // Other lights top out at speed 5; left to right is 1; Neon and Wave have no colour.
        let look = Look { brightness: 50, speed: 9, left: false };
        let Step::Feature(r) = update(0x22, Mode::Wave, RED, look, 0, 11) else { panic!() };
        assert_eq!(r[2..9], [7, 50, 5, 1, 0, 0, 0]);
        assert!(light_name(0x65).is_some() && light_name(0x30).is_none());
    }

    #[test]
    fn attributes_choose_the_modes() {
        use Mode::{Breathing, Combo, Meteor, Neon, Off, Static, Twinkling, Wave, Zoom};
        let mut a3 = vec![0xA3, 0x21, 0, 9, 4, 0x58, 0x07, 0, 0, 0, 0];
        assert_eq!(parse_attributes(0x21, &a3), Some(Attributes { zones: 4, capability: 0x758 }));
        assert_eq!(parse_attributes(0x22, &a3), None, "another light's answer");
        assert_eq!(parse_attributes(0x21, &a3[..8]), None);
        let io = Recorder { feature_reply: a3.clone().into(), ..Recorder::default() };
        assert_eq!(Light::read(&io, 0x21, 11), light(0x21, 4, 0x758));
        assert_eq!(io.sent.borrow().len(), 1);
        a3[0] = 0;
        io.feature_reply.replace(a3);
        assert_eq!(Light::read(&io, 0x21, 11).attributes, None);
        assert_eq!(io.sent.borrow().len(), 1 + 5, "five tries");

        let silent = |id| Light { id, attributes: None }.modes();
        assert_eq!(silent(0x21), [Off, Static, Breathing, Neon, Wave, Zoom, Meteor, Twinkling]);
        assert_eq!(silent(0x22), [Off, Static, Breathing]);
        assert_eq!(light(0x21, 4, 0x808).modes(), [Off, Static, Breathing, Combo]);
        assert_eq!(light(0x21, 4, 0).modes(), [Off, Static]);
        // Bars and logos: their own list and the capability word both have to have it.
        assert_eq!(light(0x25, 1, 0xFFFF).modes(), [Off, Static, Breathing, Neon, Wave, Twinkling]);
        assert_eq!(light(0x83, 1, 0xFFFF).modes(), [Off, Static, Breathing, Neon]);
        assert_eq!(light(0x65, 1, 0x8).modes(), [Off, Static, Breathing]);
    }

    #[test]
    fn zone_masks() {
        let mask = |s: &[Step]| reports(s).iter().map(|r| u16::from_le_bytes([r[9], r[10]])).collect::<Vec<_>>();
        // The keyboard: all its zones at once, four when unknown, never none.
        for (l, expected) in
            [(light(0x21, 3, 0), 7), (light(0x21, 0, 0), 15), (Light { id: 0x21, attributes: None }, 15)]
        {
            assert_eq!(mask(&l.steps(Mode::Static, RED, LOOK, 11)), [expected]);
        }
        assert_eq!(mask(&light(0x21, 16, 0).steps(Mode::Off, RED, LOOK, 11)), [0xFFFF]);
        // Other lights: mask 0, but Static LED by LED.
        let bar = light(0x22, 3, 0x8);
        assert_eq!(mask(&bar.steps(Mode::Breathing, RED, LOOK, 11)), [0]);
        assert_eq!(mask(&bar.steps(Mode::Static, RED, LOOK, 11)), [1, 2, 4]);
        assert_eq!(bar.steps(Mode::Static, RED, LOOK, 11)[1], Step::Wait(20));
        // Keyboard zone colours.
        let kb = light(0x21, 4, 0);
        assert_eq!((kb.color_zones(), light(0x21, 1, 0).color_zones(), bar.color_zones()), (4, 0, 0));
        let s = kb.zone_steps(&[RED, Rgb::new(9, 9, 9)], LOOK, 11);
        assert_eq!(reports(&s)[1], [0xA4, 0x21, 2, 100, 9, 2, 9, 9, 9, 2, 0]);
        assert_eq!(kb.zone_steps(&[RED; 9], LOOK, 11).len(), 4 + 3, "no more zones than it has");
    }

    #[test]
    fn mode_key_shows_the_mode() {
        let Some(Step::Feature(r)) = mode_key_step(OpMode::Turbo, 11) else { panic!() };
        assert_eq!(r, [0xA4, 0x65, 2, 0x64, 1, 1, 0xC7, 0, 0xFF, 0, 0]);
        assert_eq!(mode_key_step(OpMode::CoolBoost, 11), None);
    }
}
