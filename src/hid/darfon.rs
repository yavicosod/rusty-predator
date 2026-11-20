//! Darfon lights of 2025+ models (VID `0x0D62`, usage page `0xFF01`): lid/cover logo, light bar
//! and InfiniteRing. Facts from Acer's `DarfonUSBController.dll` (PredatorSense 5.2.109),
//! matching OpenSense. Commands are 9-byte feature reports (`super::command`) after a one-time
//! 65-byte greeting.

use super::{command, Step};
use crate::protocol::Rgb;

/// Usage page of the Darfon lighting collection.
pub const USAGE_PAGE: u16 = 0xFF01;
/// Darfon's USB vendor id.
pub const VID: u16 = 0x0D62;

/// Which lights a Darfon device carries (`DarfonUSBController.dll` factories `0x180001220`,
/// `0x180001400`, `0x1800015e0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Cover logo only (BA51).
    Logo,
    /// Logo and light bar (A00A, A01A, A54A, A56A).
    LogoAndBar,
    /// InfiniteRing (A20A, A21A, A55A).
    Ring,
}

impl Part {
    /// The part with this product id.
    #[must_use]
    pub fn from_pid(pid: u16) -> Option<Part> {
        match pid {
            0xBA51 => Some(Part::Logo),
            0xA00A | 0xA01A | 0xA54A | 0xA56A => Some(Part::LogoAndBar),
            0xA20A | 0xA21A | 0xA55A => Some(Part::Ring),
            _ => None,
        }
    }

    /// The lights of this part.
    #[must_use]
    pub fn lights(self) -> &'static [Light] {
        match self {
            Part::Logo => &[Light::Logo],
            Part::LogoAndBar => &[Light::Logo, Light::Bar],
            Part::Ring => &[Light::Ring],
        }
    }
}

/// One Darfon light.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    Logo,
    Bar,
    Ring,
}

/// Darfon effects offered: wire values `STATIC 1`, `BREATHING 2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Off,
    Static,
    Breathing,
}

impl Effect {
    pub const ALL: [Effect; 3] = [Effect::Off, Effect::Static, Effect::Breathing];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Effect::Off => "Off",
            Effect::Static => "Static",
            Effect::Breathing => "Breathing",
        }
    }
}

impl Light {
    /// Name shown in the window.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Light::Logo => "Logo",
            Light::Bar => "Light bar",
            Light::Ring => "InfiniteRing",
        }
    }

    /// The sub-id the light's commands carry: 5 for the light bar, 0 for logo and ring.
    const fn sub(self) -> u8 {
        if matches!(self, Light::Bar) {
            5
        } else {
            0
        }
    }

    /// Steps setting `effect` in `color` at `brightness` % (speed 3 of 1..5, the default).
    #[must_use]
    pub fn steps(self, effect: Effect, color: Rgb, brightness: u8) -> Vec<Step> {
        let sub = self.sub();
        let mut steps = vec![Step::Output(greeting()), Step::Wait(20)];
        let (color_cmd, mode) = match effect {
            // Off: colour 0 with effect 1, then static at brightness 0.
            Effect::Off => {
                (command(&[0x14, 0x01, sub, 0, 0, 0, 0]), command(&[0x08, sub, 0x01, 0x01, 0x00, 0x01, 0x00]))
            }
            Effect::Static | Effect::Breathing => {
                let value = if effect == Effect::Static { 1 } else { 2 };
                // `14 E sub R G B alpha`, then `08 sub E (11 - 2*speed) brightness random(0) direction+1`.
                let speed = 11 - 2 * 3;
                (
                    command(&[0x14, value, sub, color.r, color.g, color.b, 0]),
                    command(&[0x08, sub, value, speed, brightness.min(100), 0x00, 0x01]),
                )
            }
        };
        steps.extend([Step::Feature(color_cmd), Step::Wait(20), Step::Feature(mode)]);
        steps
    }
}

/// The 65-byte output report every Darfon controller is greeted with before use.
fn greeting() -> Vec<u8> {
    let mut r = vec![0u8; 65];
    r[1] = 0x41;
    r[2] = 0x01;
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_and_lights() {
        assert_eq!(Part::from_pid(0xBA51), Some(Part::Logo));
        assert_eq!(Part::from_pid(0xA56A).map(Part::lights), Some(&[Light::Logo, Light::Bar][..]));
        assert_eq!(Part::from_pid(0xA55A), Some(Part::Ring));
        assert_eq!(Part::from_pid(0x9A1B), None);
    }

    #[test]
    fn sequences_match_acer_code() {
        let s = Light::Bar.steps(Effect::Static, Rgb::new(1, 2, 3), 100);
        assert_eq!(s[0], Step::Output(greeting()));
        assert_eq!(s[2], Step::Feature(command(&[0x14, 1, 5, 1, 2, 3, 0])));
        assert_eq!(s[4], Step::Feature(command(&[0x08, 5, 1, 5, 100, 0, 1])));
        // Off: Acer's constants `14 01 05 .. E5`, `08 05 01 01 00 01 00 EF`; logo `.. EA`, `.. F4`.
        let off = Light::Bar.steps(Effect::Off, Rgb::new(9, 9, 9), 50);
        assert_eq!(
            (off[2].clone(), off[4].clone()),
            (Step::Feature(command(&[0x14, 1, 5])), Step::Feature(command(&[8, 5, 1, 1, 0, 1, 0])))
        );
        if let (Step::Feature(a), Step::Feature(b)) = (&off[2], &off[4]) {
            assert_eq!((a[8], b[8]), (0xE5, 0xEF));
        }
        let logo = Light::Logo.steps(Effect::Off, Rgb::new(0, 0, 0), 0);
        if let (Step::Feature(a), Step::Feature(b)) = (&logo[2], &logo[4]) {
            assert_eq!((a[8], b[8]), (0xEA, 0xF4));
        }
        assert_eq!(
            Light::Ring.steps(Effect::Breathing, Rgb::new(0, 0, 0), 30)[4],
            Step::Feature(command(&[8, 0, 2, 5, 30, 0, 1]))
        );
    }
}
