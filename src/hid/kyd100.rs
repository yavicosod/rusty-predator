//! The EC's KYD100 zoned lighting on 2024+ models (usage page `0xFF5A`, any vendor): keyboard
//! zones, light bars, logos and the Turbo/Mode keys, each a "light" the device lists. Facts from
//! Acer's `AcerECKeyboardController.dll` / `AcerECLightbarController.dll` (PredatorSense 5.2.109),
//! matching OpenSense and PreySense.
//!
//! Feature report `A1` lists the lights (count, then ids); `A4` updates one: id, mode, brightness,
//! speed, direction, R, G, B, zone mask (u16). Acer packs the `A4` fields at the positions the HID
//! descriptor gives; this uses the layout PreySense sends on its ENE KB5130 (`EnekRgbClient`).
//! shortcut: fixed A4 layout, read field positions from the descriptor if a model disagrees.

use super::Step;
use crate::protocol::Rgb;

/// Usage page of the KYD100 lighting collection.
pub const USAGE_PAGE: u16 = 0xFF5A;
const LIST: u8 = 0xA1;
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

/// Modes offered (wire values, `AcerECKeyboardController.dll` `0x1800081a0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Off = 1,
    Static = 2,
    Breathing = 4,
    Neon = 5,
    Wave = 7,
}

impl Mode {
    pub const ALL: [Mode; 5] = [Mode::Off, Mode::Static, Mode::Breathing, Mode::Neon, Mode::Wave];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::Static => "Static",
            Mode::Breathing => "Breathing",
            Mode::Neon => "Neon",
            Mode::Wave => "Wave",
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

/// Step updating light `id`: `mode` in `color` at `brightness` % (speed 3, direction 1, every
/// zone of the light), padded to the device's feature-report length `len`.
#[must_use]
pub fn update(id: u8, mode: Mode, color: Rgb, brightness: u8, len: u16) -> Step {
    let mut r = vec![0u8; usize::from(len).max(11)];
    r[..11].copy_from_slice(&[
        UPDATE,
        id,
        mode as u8,
        brightness.min(100),
        3,
        1,
        color.r,
        color.g,
        color.b,
        0xFF,
        0xFF,
    ]);
    Step::Feature(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_update_reports() {
        assert_eq!(list_request(16)[..2], [0xA1, 0]);
        assert_eq!(list_request(0).len(), 2);
        // Unknown ids are dropped, the count limits the list.
        assert_eq!(parse_list(&[0xA1, 3, 0x21, 0x99, 0x80, 0x22]), [0x21, 0x80]);
        assert_eq!(parse_list(&[0xA1]), Vec::<u8>::new());
        let Step::Feature(r) = update(0x21, Mode::Static, Rgb::new(1, 2, 3), 150, 16) else { panic!() };
        assert_eq!(r.len(), 16);
        assert_eq!(r[..11], [0xA4, 0x21, 2, 100, 3, 1, 1, 2, 3, 0xFF, 0xFF]);
        assert!(light_name(0x65).is_some() && light_name(0x30).is_none());
    }
}
