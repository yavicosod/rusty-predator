//! Acer's OEM SMBIOS structures, which the Acer apps use as a capability list next to the WMI
//! probes. Input is `MSSMBios_RawSMBiosTables.SMBiosData` (`Backend::smbios`): every structure
//! back to back, each a formatted area (`type`, `length`, `handle`, data) followed by its string
//! set, which ends with two zero bytes. Pure: parsing only.
//!
//! - Type `0xAC` (172): the gaming-interface version (byte 4 major, byte 5 minor, both plain
//!   numbers: 2.63 is `2, 63`) and `{u8 id, u16 value}` entries from byte 6. Known ids: `0x08`
//!   keyboard lighting area (0 per-key, 1 one zone, 3 three zones, 4 four zones), `0x0A`
//!   keyboard colour (1 single, 2 RGB), `0x0B` Max-Q, `0x0D` a boot picture of your own,
//!   `0x0E` adapters (bits 0-1 barrel, bits 2-3 USB-C), `0x0F` operating modes (1 = yes), `0x17`
//!   light-bar type (1 EC, 2 USB). Read by PredatorSense 3/5, NitroSense 3, Quick Access and Care Center.
//! - Type `0xAA` (170): hotkey table, 4-byte entries `[id, _, b2, b3]` from byte 14.
//! - Type `0xAB` (171): feature table, 5-byte entries from byte 4, first byte the id (`0x13` RGB
//!   keyboard, `0x16` Num Lock, `0x18` eSIM).

use crate::protocol::KB_TIMEOUT_SELECTOR;

/// Type of the gaming-interface structure.
pub const TYPE_GAMING: u8 = 0xAC;
/// Type of the hotkey table.
pub const TYPE_HOTKEYS: u8 = 0xAA;
/// Type of the feature table.
pub const TYPE_FEATURES: u8 = 0xAB;
/// `0xAC` entry: keyboard lighting area.
pub const ENTRY_KEYBOARD_AREA: u8 = 0x08;
/// `0xAC` entry: keyboard colour (1 single, 2 RGB).
pub const ENTRY_KEYBOARD_COLOR: u8 = 0x0A;
/// `0xAC` entry: the kinds of adapter the laptop takes.
pub const ENTRY_ADAPTERS: u8 = 0x0E;
/// `0xAC` entry: light-bar type.
pub const ENTRY_LIGHT_BAR: u8 = 0x17;

/// One SMBIOS structure: its type and formatted area (header included).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Structure<'a> {
    pub kind: u8,
    pub data: &'a [u8],
}

/// Every structure in `table`, in order; stops at the end-of-table type (127) or at the first
/// malformed structure.
#[must_use]
pub fn structures(table: &[u8]) -> Vec<Structure<'_>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= table.len() {
        let (kind, len) = (table[i], usize::from(table[i + 1]));
        if len < 4 || i + len > table.len() {
            break;
        }
        out.push(Structure { kind, data: &table[i..i + len] });
        if kind == 127 {
            break;
        }
        // The string set ends with two zero bytes (just "00 00" when there are no strings).
        let strings = i + len;
        match table[strings..].windows(2).position(|w| w == [0, 0]) {
            Some(end) => i = strings + end + 2,
            None => break,
        }
    }
    out
}

/// What the Acer OEM structures say about this laptop. Empty when the table can't be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AcerSmbios {
    /// Gaming-interface version (`0xAC` bytes 4/5), e.g. `(2, 63)`.
    pub version: Option<(u8, u8)>,
    /// `0xAC` `{id, value}` entries.
    pub entries: Vec<(u8, u16)>,
    /// `0xAA` hotkey entries.
    pub hotkeys: Vec<[u8; 4]>,
    /// `0xAB` feature ids.
    pub features: Vec<u8>,
}

impl AcerSmbios {
    /// Parse the raw table; unknown or malformed parts are skipped.
    #[must_use]
    pub fn parse(table: &[u8]) -> AcerSmbios {
        let mut s = AcerSmbios::default();
        for st in structures(table) {
            let d = st.data;
            match st.kind {
                TYPE_GAMING if d.len() >= 6 => {
                    s.version = Some((d[4], d[5]));
                    s.entries
                        .extend(d[6..].as_chunks::<3>().0.iter().map(|e| (e[0], u16::from_le_bytes([e[1], e[2]]))));
                }
                TYPE_HOTKEYS if d.len() > 14 => s.hotkeys.extend(d[14..].as_chunks::<4>().0.iter().copied()),
                TYPE_FEATURES if d.len() > 4 => s.features.extend(d[4..].as_chunks::<5>().0.iter().map(|e| e[0])),
                _ => {}
            }
        }
        s
    }

    /// Value of `0xAC` entry `id`.
    #[must_use]
    pub fn entry(&self, id: u8) -> Option<u16> {
        self.entries.iter().find(|(i, _)| *i == id).map(|(_, v)| *v)
    }

    /// The gaming-interface version is at least `major.minor` (`false` when unknown).
    #[must_use]
    pub fn at_least(&self, major: u8, minor: u8) -> bool {
        self.version.is_some_and(|v| v >= (major, minor))
    }

    /// Keyboard lighting area: 0 per-key, 1 one zone, 3 or 4 zones.
    #[must_use]
    pub fn keyboard_area(&self) -> Option<u16> {
        self.entry(ENTRY_KEYBOARD_AREA)
    }

    /// The laptop charges over USB-C and can tell which adapter is in (`APGeAction` function 0x0A).
    /// Elsewhere that call must not be sent: on the PT515-51 it makes the firmware write to memory
    /// address 0.
    #[must_use]
    pub fn reports_adapter(&self) -> bool {
        self.entry(ENTRY_ADAPTERS).is_some_and(|v| v & 0xFF != 0xFF && v & 0x0C != 0)
    }

    /// Length of the byte array `SetGamingLED` takes: 12 from interface 2.86, 16 from 2.91; `None`
    /// before, where it takes an integer.
    #[must_use]
    pub fn led_array_len(&self) -> Option<usize> {
        if self.at_least(2, 91) {
            Some(16)
        } else {
            self.at_least(2, 86).then_some(12)
        }
    }

    /// `APGeAction` selector of the keyboard backlight timeout: the hotkey-table entry in
    /// `0x81..=0x9F` whose value is 8 (`0x84` on the PT515-51). Without one it is `0x84`, unless the
    /// table gives that id another meaning.
    #[must_use]
    pub fn backlight_selector(&self) -> Option<u8> {
        let listed = self.hotkeys.iter().rfind(|h| (0x81..=0x9F).contains(&h[0]) && h[2..] == [8, 0]);
        match listed {
            Some(h) => Some(h[0]),
            None => (!self.hotkeys.iter().any(|h| h[0] == KB_TIMEOUT_SELECTOR)).then_some(KB_TIMEOUT_SELECTOR),
        }
    }

    /// Version as text (`2.63`), or `unknown`.
    #[must_use]
    pub fn version_text(&self) -> String {
        self.version.map_or_else(|| "unknown".into(), |(a, b)| format!("{a}.{b:02}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A structure of `kind` with `body` after the 4-byte header and no strings.
    fn st(kind: u8, body: &[u8]) -> Vec<u8> {
        let len = u8::try_from(4 + body.len()).unwrap();
        let mut v = vec![kind, len, 0x34, 0x12];
        v.extend_from_slice(body);
        v.extend_from_slice(&[0, 0]);
        v
    }

    #[test]
    fn walks_structures_and_their_string_sets() {
        // Type 0 with two strings, then 0xAC, then end of table.
        let mut t = vec![0, 6, 0, 0, 1, 2];
        t.extend_from_slice(b"Acer\0V1.13\0\0");
        t.extend(st(TYPE_GAMING, &[2, 63, 0x08, 3, 0]));
        t.extend(st(127, &[]));
        let s = structures(&t);
        assert_eq!(s.iter().map(|x| x.kind).collect::<Vec<_>>(), [0, TYPE_GAMING, 127]);
        assert_eq!(s[1].data, [TYPE_GAMING, 9, 0x34, 0x12, 2, 63, 0x08, 3, 0]);
    }

    #[test]
    fn decodes_the_acer_structures() {
        let mut t = st(TYPE_GAMING, &[2, 63, 0x08, 3, 0, 0x0B, 2, 0, 0x17, 1, 0]);
        t.extend(st(
            TYPE_HOTKEYS,
            &[0; 10].iter().chain(&[0x21, 0, 4, 0, 0x81, 0, 0, 0x10]).copied().collect::<Vec<_>>(),
        ));
        t.extend(st(TYPE_FEATURES, &[0x13, 1, 0, 0, 0, 0x16, 1, 0, 0, 0]));
        let a = AcerSmbios::parse(&t);
        assert_eq!(a.version, Some((2, 63)));
        assert_eq!(a.version_text(), "2.63");
        assert_eq!(a.keyboard_area(), Some(3));
        assert_eq!(a.entry(0x0B), Some(2));
        assert_eq!(a.entry(ENTRY_LIGHT_BAR), Some(1));
        assert_eq!(a.entry(0x99), None);
        assert_eq!(a.hotkeys, [[0x21, 0, 4, 0], [0x81, 0, 0, 0x10]]);
        assert_eq!(a.features, [0x13, 0x16]);
        assert!(a.at_least(2, 62) && a.at_least(2, 63) && !a.at_least(2, 64) && !a.at_least(3, 0));
    }

    #[test]
    fn led_array_and_backlight_selector_follow_the_tables() {
        let v = |major, minor| AcerSmbios { version: Some((major, minor)), ..AcerSmbios::default() };
        let lens = [v(2, 63), v(2, 86), v(2, 90), v(2, 91), v(3, 0)].map(|s| s.led_array_len());
        assert_eq!(lens, [None, Some(12), Some(12), Some(16), Some(16)]);
        assert_eq!(AcerSmbios::default().led_array_len(), None);

        let keys = |hotkeys: &[[u8; 4]]| {
            AcerSmbios { hotkeys: hotkeys.to_vec(), ..AcerSmbios::default() }.backlight_selector()
        };
        // The PT515-51's table, no table, another id, and an 0x84 that is something else (NL16-71G).
        assert_eq!(keys(&[[0x82, 0, 2, 0], [0x83, 0, 4, 0], [0x84, 0, 8, 0], [0x86, 0, 0, 0x10]]), Some(0x84));
        assert_eq!(keys(&[]), Some(0x84));
        assert_eq!(keys(&[[0x88, 0, 8, 0]]), Some(0x88));
        assert_eq!(keys(&[[0x84, 0, 0, 0x10]]), None);
        // Value 8 on an id of another kind doesn't count.
        assert_eq!(keys(&[[0x21, 0, 8, 0]]), Some(0x84));
    }

    #[test]
    fn bad_input_gives_empty_or_partial_results() {
        assert_eq!(AcerSmbios::parse(&[]), AcerSmbios::default());
        assert_eq!(AcerSmbios::default().version_text(), "unknown");
        assert!(!AcerSmbios::default().at_least(0, 0));
        // Length shorter than the header, length past the end, missing string terminator.
        assert_eq!(structures(&[TYPE_GAMING, 2, 0, 0]), []);
        assert_eq!(structures(&[TYPE_GAMING, 40, 0, 0, 1]), []);
        assert_eq!(structures(&[TYPE_GAMING, 6, 0, 0, 2, 63, 1]).len(), 1);
        // A truncated 0xAC keeps its version and drops the incomplete entry.
        let a = AcerSmbios::parse(&st(TYPE_GAMING, &[2, 76, 0x08, 4]));
        assert_eq!((a.version, a.entries.len()), (Some((2, 76)), 0));
    }
}
