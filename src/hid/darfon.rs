//! Darfon lights of 2025+ models (VID `0x0D62`, usage page `0xFF01`): lid/cover logo, light bar
//! and InfiniteRing. Facts from Acer's `DarfonUSBController.dll` (PredatorSense 5.2.109),
//! matching OpenSense. Commands are 9-byte feature reports (`super::command`) after a one-time
//! 65-byte greeting.

use super::keyboard::Effect;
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

const fn fx(name: &'static str, value: u8, direction: bool) -> Effect {
    Effect { name, value, direction }
}

/// Logo effects (`RGBController_AcerUSBLogo` `0x180009a30`), as wire values: Acer translates
/// Snake 3 to 5, Wave 4 to 3 and Neon 5 to 8 in both reports.
const LOGO_EFFECTS: [Effect; 7] = [
    fx("Static", 1, false),
    fx("Breathing", 2, false),
    fx("Snake", 5, true),
    fx("Wave", 3, true),
    fx("Neon", 8, false),
    fx("Swiping", 7, true),
    fx("Light show", 0xEE, true),
];

/// Light-bar and InfiniteRing effects (`0x18000b060`, `0x18000cf90`); values pass unchanged.
const BAR_EFFECTS: [Effect; 14] = [
    fx("Static", 1, false),
    fx("Breathing", 2, false),
    fx("Dazzling", 0x0A, true),
    fx("Snake", 0x57, true),
    fx("Ripple", 0x58, true),
    fx("Raindrop", 0x59, true),
    fx("Fireball", 0x5B, true),
    fx("Row wave", 0x5D, true),
    fx("Racing", 0x5E, true),
    fx("Ping pong", 0x5F, true),
    fx("Swiping", 0x61, true),
    fx("Sprouting", 0x62, true),
    fx("Disco", 0x63, true),
    fx("Light show", 0xEE, true),
];

/// Speeds the Darfon lights take (wire `11 - 2 * speed`).
pub const SPEEDS: std::ops::RangeInclusive<u8> = 1..=5;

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

    /// The effects of this light, Off not included.
    #[must_use]
    pub fn effects(self) -> &'static [Effect] {
        if self == Light::Logo {
            &LOGO_EFFECTS
        } else {
            &BAR_EFFECTS
        }
    }

    /// Steps setting `effect` (`None` = off) in `color` at `brightness` % and `speed` (`SPEEDS`),
    /// moving right-to-left (`left`) or left-to-right where the effect has a direction.
    #[must_use]
    pub fn steps(self, effect: Option<Effect>, color: Rgb, brightness: u8, speed: u8, left: bool) -> Vec<Step> {
        let sub = self.sub();
        let mut steps = vec![Step::Output(greeting()), Step::Wait(20)];
        // Wave and Neon of the logo only have "random" colours, which the flag asks for; the logo also
        // needs a longer pause.
        let random = self == Light::Logo && effect.is_some_and(|e| matches!(e.value, 3 | 8));
        let (color, flag) = if random { (Rgb::new(0, 0, 0), 0x08) } else { (color, 0x00) };
        let gap = if self == Light::Logo { 50 } else { 20 };
        let (color_cmd, mode) = match effect {
            // Off: colour 0 with effect 1, then static at brightness 0.
            None => (command(&[0x14, 0x01, sub, 0, 0, 0, 0]), command(&[0x08, sub, 0x01, 0x01, 0x00, 0x01, 0x00])),
            Some(e) => {
                // `14 E sub R G B alpha`, then `08 sub E (11 - 2*speed) brightness random direction+1`
                // (OpenRGB direction left 0, right 1).
                let speed = 11 - 2 * speed.clamp(*SPEEDS.start(), *SPEEDS.end());
                let dir = if e.direction && !left { 2 } else { 1 };
                (
                    command(&[0x14, e.value, sub, color.r, color.g, color.b, 0]),
                    command(&[0x08, sub, e.value, speed, brightness.min(100), flag, dir]),
                )
            }
        };
        steps.extend([Step::Feature(color_cmd), Step::Wait(gap), Step::Feature(mode)]);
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
        let s = Light::Bar.steps(Some(BAR_EFFECTS[0]), Rgb::new(1, 2, 3), 100, 3, true);
        assert_eq!(s[0], Step::Output(greeting()));
        assert_eq!(s[2], Step::Feature(command(&[0x14, 1, 5, 1, 2, 3, 0])));
        assert_eq!(s[4], Step::Feature(command(&[0x08, 5, 1, 5, 100, 0, 1])));
        // Off: Acer's constants `14 01 05 .. E5`, `08 05 01 01 00 01 00 EF`; logo `.. EA`, `.. F4`.
        let off = Light::Bar.steps(None, Rgb::new(9, 9, 9), 50, 3, true);
        assert_eq!(
            (off[2].clone(), off[4].clone()),
            (Step::Feature(command(&[0x14, 1, 5])), Step::Feature(command(&[8, 5, 1, 1, 0, 1, 0])))
        );
        if let (Step::Feature(a), Step::Feature(b)) = (&off[2], &off[4]) {
            assert_eq!((a[8], b[8]), (0xE5, 0xEF));
        }
        let logo = Light::Logo.steps(None, Rgb::new(0, 0, 0), 0, 3, true);
        if let (Step::Feature(a), Step::Feature(b)) = (&logo[2], &logo[4]) {
            assert_eq!((a[8], b[8]), (0xEA, 0xF4));
        }
        assert_eq!(
            Light::Ring.steps(Some(BAR_EFFECTS[1]), Rgb::new(0, 0, 0), 30, 3, true)[4],
            Step::Feature(command(&[8, 0, 2, 5, 30, 0, 1]))
        );
        // Speed 1..5 as 11 - 2*speed; direction only where the effect has one.
        let snake = Light::Logo.steps(Some(LOGO_EFFECTS[2]), Rgb::new(0, 0, 0), 100, 5, false);
        assert_eq!(snake[2], Step::Feature(command(&[0x14, 5, 0, 0, 0, 0, 0])));
        assert_eq!(snake[4], Step::Feature(command(&[8, 0, 5, 1, 100, 0, 2])));
        // The logo's Wave and Neon take no colour and the random flag; its other effects keep both.
        let wave = Light::Logo.steps(Some(LOGO_EFFECTS[3]), Rgb::new(9, 9, 9), 100, 5, true);
        assert_eq!(wave[2..4], [Step::Feature(command(&[0x14, 3])), Step::Wait(50)]);
        assert_eq!(wave[4], Step::Feature(command(&[8, 0, 3, 1, 100, 8, 1])));
        let fast = Light::Bar.steps(Some(BAR_EFFECTS[1]), Rgb::new(0, 0, 0), 100, 9, false);
        assert_eq!(fast[4], Step::Feature(command(&[8, 5, 2, 1, 100, 0, 1])));
        assert_eq!(Light::Ring.effects().len(), 14);
        assert_eq!(Light::Logo.effects()[3].value, 3, "Wave goes out as 3");
    }
}
