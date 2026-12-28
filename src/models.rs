//! The Acer laptops this app knows by name, and what their firmware's own answers get wrong.
//!
//! Features are detected by asking the firmware (`controller::Capabilities::detect`), so a laptop
//! that isn't listed here still works. This table only holds what asking can't tell: functions that
//! answer although nothing is behind them, and models that need another encoding or order of calls.
//!
//! Facts come from Acer's own per-model files (PredatorSense 3 and 5, NitroSense 3 and 5), from
//! BIOS images, and from tools whose users reported results: the Linux `acer-wmi` driver and its
//! Linuwu-Sense forks, OpenSense and PreySense. No code was taken from any of them.
//!
//! A quirk that hides or limits something needs one source. One that makes the app write something
//! new follows the project's rule: Acer's code and an independent tool agree, and it stays behind
//! Experimental features.

use crate::protocol::{KbLayout, OpMode};

/// How well a model is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    /// This app was used on it.
    Tested,
    /// Its BIOS was read (by this project or OpenSense).
    Reviewed,
    /// Users of another tool reported that its firmware interface works.
    Reported,
    /// Only named in Acer's own software.
    Listed,
    /// Not in the table.
    Unknown,
}

impl Evidence {
    /// Text for the window and the reports.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Evidence::Tested => "tested",
            Evidence::Reviewed => "known from its BIOS, not tested",
            Evidence::Reported => "known from other tools, not tested",
            Evidence::Listed => "known from Acer's software, not tested",
            Evidence::Unknown => "not a known model, using what its firmware reports",
        }
    }
}

/// One thing a model does differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quirk {
    /// `APGeAction` function 7 (`CoolBoost`, or operating modes) answers, but nothing acts on it.
    NoFunction7,
    /// Misc settings 10 and 11 (operating modes) answer or refuse, with nothing behind them.
    NoMiscModes,
    /// The only operating modes that do something, whatever misc 10 lists.
    OnlyModes(&'static [OpMode]),
    /// The firmware stores a mode as is. Elsewhere it may step from the current one, so a mode is
    /// set from Balanced (`Controller::set_op_mode`).
    DirectModes,
    /// The BIOS sets the CPU and GPU power limits for every mode but Eco, which keeps those of the mode
    /// before it: Quiet goes first.
    EcoKeepsLimits,
    /// Misc setting 2 answers, but there is no GPU switch.
    NoGpuMode,
    /// It has the GPU switch although its firmware refuses the list of GPU modes (misc 9).
    GpuModeUnlisted,
    /// GPU overclock levels (misc 5) answer, but nothing acts on them.
    NoGpuOc,
    /// The keyboard slides over the vents: Acer keeps the GPU at Faster or below while it is shut
    /// (misc 3).
    SlidingKeyboard,
    /// Its Turbo key means Turbo, although the firmware has operating modes.
    TurboKeyToggles,
    /// The firmware switches Turbo itself when its key is pressed, before it reports the press.
    TurboKeyActs,
    /// Fn lock (misc 15) works.
    FnLock,
    /// The controller stores a charge window, but nothing acts on it.
    NoChargeWindow,
    /// LCD overdrive answers, but does nothing or causes trouble.
    NoLcdOverdrive,
    /// The lid logo answers, but there is none. On some of these the call changes keyboard colours.
    NoLogo,
    /// `SetGamingLED` refuses the values the others take for the Turbo light.
    NoTurboLed,
    /// The Turbo flag (misc 1) answers, but a write is refused or lands in another register.
    NoTurboFlag,
    /// The sensor list names a third fan that isn't there.
    NoFan3,
    /// `CoolBoost` does nothing on the boards that have a Turbo light.
    NoCoolBoostWithTurboLed,
    /// The boot animation setting causes trouble.
    NoBootAnimation,
    /// The Windows key lock doesn't reach the keyboard.
    NoWinKey,
    /// The Windows keys read as locked until the lock has been set once.
    WinKeyReadsLocked,
    /// The backlight timeout is off or 30 s, nothing else: another time turns it on and off by turns.
    TimeoutOnOff,
    /// The backlight timeout does nothing or turns the keyboard dark until the next restart.
    NoKbTimeout,
    /// The backlight timeout "Never" turns the keyboard dark after a few seconds.
    NoNeverTimeout,
    /// A keyboard without colour zones takes its brightness with the backlight timeout.
    PlainBrightness,
    /// The keyboard's lighting doesn't follow the WMI methods (many of these are HID devices).
    NoKbLighting,
    /// The keyboard has RGB zones although SMBIOS says it has one colour.
    RgbKeyboard,
    /// The lighting record this model wants, where its interface version doesn't tell.
    Layout(KbLayout),
    /// It also has the effects Meteor and Twinkling.
    MoreEffects,
    /// Only static zone colours, dimmed by the app: Acer never sends this model a lighting record.
    PlainZones,
    /// The light-bar layout answers, but there is no light bar.
    NoLightBar,
    /// Static zone colours only stay when they are sent before the lighting record, already dimmed
    /// to the brightness. The other way round the keyboard goes dark.
    StaticLast,
    /// `SetGamingLED` doesn't switch keyboard zones.
    NoZoneSwitch,
    /// The firmware replaces all-black zones by its default red: send brightness 0 instead.
    BlackResets,
    /// Percent of red to send, Acer's colour correction for the model's LEDs.
    DimRed(u8),
    /// A Custom fan speed is the fan's own duty, with nothing in the firmware to speed up a fan
    /// that was set too slow. The value is the lowest speed sent.
    FanDuty(u8),
    /// Custom fan speeds go through the response measured on this model
    /// (`protocol::fan_speed_input`), its duty sensors are real, and a Custom speed replaces the
    /// firmware's curve.
    MeasuredFanSpeed,
    /// A Custom fan speed is added to the firmware's own curve, in steps of this many percent: 0 is
    /// Auto, 100 is full speed.
    FanBoost(u8),
}

/// A group of models that behave the same.
#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    /// Model codes as they appear in the product name ("Nitro AN515-58"), upper case.
    pub codes: &'static [&'static str],
    pub evidence: Evidence,
    /// Only the board with (or without) the embedded controller's HID interface, where one model
    /// has two boards.
    pub ec_hid: Option<bool>,
    pub quirks: &'static [Quirk],
}

impl Model {
    /// The model has `quirk`.
    #[must_use]
    pub fn has(&self, quirk: Quirk) -> bool {
        self.quirks.contains(&quirk)
    }

    /// The first value `pick` finds among the quirks.
    pub fn find<T>(&self, pick: impl Fn(Quirk) -> Option<T>) -> Option<T> {
        self.quirks.iter().copied().find_map(pick)
    }

    /// One line on how well `product` is supported, for the window and the reports.
    #[must_use]
    pub fn describe(&self, product: &str) -> String {
        let name = if product.is_empty() { "Unknown laptop" } else { product };
        match self.quirks.len() {
            0 => format!("{name}: {}", self.evidence.label()),
            1 => format!("{name}: {}; 1 quirk handled", self.evidence.label()),
            n => format!("{name}: {}; {n} quirks handled", self.evidence.label()),
        }
    }
}

/// Any other laptop: the firmware's answers decide everything.
pub static GENERIC: Model = Model { codes: &[], evidence: Evidence::Unknown, ec_hid: None, quirks: &[] };

impl Default for &'static Model {
    fn default() -> Self {
        &GENERIC
    }
}

const fn group(codes: &'static [&'static str], evidence: Evidence, quirks: &'static [Quirk]) -> Model {
    Model { codes, evidence, ec_hid: None, quirks }
}

use Evidence::{Listed, Reported, Reviewed, Tested};
use OpMode::{Balanced, Eco, Performance, Quiet};
use Quirk::{
    BlackResets, DimRed, DirectModes, EcoKeepsLimits, FanBoost, FanDuty, FnLock, GpuModeUnlisted, Layout,
    MeasuredFanSpeed, MoreEffects, NoBootAnimation, NoChargeWindow, NoCoolBoostWithTurboLed, NoFan3, NoFunction7,
    NoGpuMode, NoGpuOc, NoKbLighting, NoKbTimeout, NoLcdOverdrive, NoLightBar, NoLogo, NoMiscModes, NoNeverTimeout,
    NoTurboFlag, NoTurboLed, NoWinKey, NoZoneSwitch, OnlyModes, PlainBrightness, PlainZones, RgbKeyboard,
    SlidingKeyboard, StaticLast, TimeoutOnOff, TurboKeyActs, TurboKeyToggles, WinKeyReadsLocked,
};

/// The lighting record of `NitroSense` 3, on the Nitros it was made for.
const NITRO3: Quirk = Layout(KbLayout::Nitro3);
/// The modes `NitroSense` 3 offers on the 2022 Nitros. Their firmware takes Turbo too, but nothing
/// acts on it (AN515-46, AN515-58).
const NITRO3_MODES: Quirk = OnlyModes(&[Quiet, Balanced, Performance]);

/// Every known model, by generation.
pub static MODELS: &[Model] = &[
    // ---- Predator 2018-2021: PredatorSense 3
    group(&["PT515-51"], Tested, &[MeasuredFanSpeed, Layout(KbLayout::Predator3), GpuModeUnlisted, TurboKeyActs]),
    // The code base of the PT515-51 with another controller, fan control and a per-key keyboard. The
    // timeout is stored and does nothing.
    group(&["PT515-52"], Reviewed, &[FanBoost(1), NoKbTimeout, NoKbLighting, GpuModeUnlisted, TurboKeyActs]),
    // BIOS 2.04. One of its two boards adds in steps of 10 %, the other takes the higher of the two.
    group(&["PH315-53"], Reviewed, &[FanBoost(10)]),
    group(&["PH315-52", "PH317-53", "PH317-54"], Reviewed, &[TimeoutOnOff, WinKeyReadsLocked]),
    // Two kinds of board under one name: those with a Turbo light have no CoolBoost.
    group(&["PH315-54", "PT315-53"], Reviewed, &[FanBoost(10), NoCoolBoostWithTurboLed]),
    group(&["PT315-51"], Reviewed, &[NoLogo]),
    // Linux facer pull request 311, tested on the laptop.
    group(&["PH315-55", "PH315-55S"], Reviewed, &[TurboKeyToggles, NoGpuOc, FanBoost(10)]),
    group(&["PH317-56", "PT516-51S", "PT516-52S"], Reviewed, &[FanBoost(10)]),
    // HW_Support.ini: ZoneColorAdjust R = 0.8, and none of the settings hidden here.
    group(
        &["PH517-51", "PH517-61"],
        Reviewed,
        &[DimRed(80), PlainZones, NoLcdOverdrive, NoBootAnimation, NoKbTimeout, NoGpuMode, NoGpuOc, FanDuty(30)],
    ),
    // Its Turbo light takes other values than the rest; the Turbo flag lights it too.
    group(&["PH517-52"], Reviewed, &[FanDuty(30), NoTurboLed]),
    // BIOS 1.10 (OpenSense): its keyboard is a USB one, which none of these settings reach. The 30 %
    // floor is this app's: OpenSense guards the speed by temperature instead.
    group(
        &["PH717-71"],
        Reviewed,
        &[
            NoMiscModes,
            NoLcdOverdrive,
            NoWinKey,
            NoKbTimeout,
            NoKbLighting,
            FanDuty(30),
            SlidingKeyboard,
            NoTurboLed,
            NoTurboFlag,
        ],
    ),
    // The same kind of keyboard (PredatorSense 3).
    group(&["PT917-71"], Reviewed, &[NoKbLighting, NoWinKey, NoKbTimeout, NoLcdOverdrive, NoGpuMode, NoTurboFlag]),
    group(&["PT314-52S", "PT316-51S"], Reviewed, &[FanDuty(30)]),
    // It stores the colours, but draws them only after a raw controller write.
    group(&["PT314-51S"], Reviewed, &[NoKbLighting, FanBoost(10)]),
    group(&["PT315-52"], Reviewed, &[]),
    // The Linux driver's table.
    group(&["PH314-51S", "PH314-52S", "PH717-72", "PT314-51", "PT316-51"], Reported, &[]),
    // ---- Nitro 2018-2022: NitroSense 3
    group(&["AN515-51S", "AN715-41"], Listed, &[NITRO3]),
    group(&["AN715-52", "N9500-A"], Reviewed, &[NITRO3]),
    group(&["AN515-43"], Reviewed, &[NITRO3, NoTurboFlag, NoLogo, NoFan3]),
    group(&["AN517-51", "AN715-51"], Reviewed, &[NITRO3, NoLogo]),
    // The AN517-52 has two kinds of board like the PH315-53.
    group(&["AN515-56", "AN517-41", "AN517-52", "AN517-53", "AN517-54", "T9300"], Reviewed, &[NITRO3, FanBoost(10)]),
    // 2018: NitroSense offers them fans, CoolBoost and the Windows key only.
    group(
        &["AN515-42", "AN515-52", "AN515-53"],
        Reviewed,
        &[NoKbLighting, NoKbTimeout, NoLcdOverdrive, NoGpuMode, NoLogo, NoFan3],
    ),
    // OpenSense measured its fans.
    group(&["AN515-57"], Reviewed, &[NITRO3, MoreEffects, FanBoost(10), PlainBrightness]),
    group(&["AN515-44"], Reviewed, &[NITRO3, StaticLast]),
    // Two kinds of board like the PH315-53.
    group(&["AN515-55"], Reviewed, &[NITRO3, StaticLast, FanBoost(10)]),
    // BIOS 1.13 (OpenSense): a misc 2 write lands in the controller's own flags.
    group(&["AN515-45"], Reviewed, &[NITRO3, NoGpuMode, FanBoost(10)]),
    // Linuwu-Sense: the timeout turns the lights off until the next restart.
    group(&["AN515-54"], Reviewed, &[NITRO3, NoKbTimeout, NoLogo]),
    group(
        &["AN515-46"],
        Reviewed,
        &[NITRO3, NITRO3_MODES, NoFunction7, NoLcdOverdrive, NoBootAnimation, FanBoost(10), BlackResets],
    ),
    group(&["AN515-47"], Reviewed, &[NITRO3, NITRO3_MODES, NoFunction7, NoLcdOverdrive, FanBoost(10), BlackResets]),
    group(&["AN517-42", "AN517-43"], Reviewed, &[NITRO3, NITRO3_MODES, NoFunction7, FanBoost(10), BlackResets]),
    // Another name of the AN515-58.
    group(&["ANX"], Listed, &[NITRO3, NITRO3_MODES, NoFunction7, FanBoost(10)]),
    // One BIOS package (2.19). Its ACPI code acts on modes 0, 1 and 4 only.
    group(
        &["AN515-58", "AN517-55"],
        Reviewed,
        &[
            NITRO3,
            MoreEffects,
            NITRO3_MODES,
            DirectModes,
            NoFunction7,
            FanBoost(10),
            NoLightBar,
            FnLock,
            PlainBrightness,
        ],
    ),
    // ---- Predator 2023 on: PredatorSense 5
    group(&["PH16-71", "PH18-71", "PT14-51", "PT16-51", "PTX17-71"], Reviewed, &[FanDuty(30)]),
    // BIOS 1.18. The firmware doesn't raise a slow Custom fan with the temperature.
    group(&["PHN16-71", "PHIN16-71"], Reviewed, &[NoFunction7, DirectModes, FanDuty(30)]),
    // Setting the fan mode to Custom sends the PH16-72 and PH18-72 the stored speed again, scaled as if
    // it were a duty: never `FanDuty` here, whose speed goes out before the mode.
    group(&["PH16-72", "PH16-73", "PH18-72", "PH18-73", "PHN16S-I51", "PTN16-51", "T7001"], Reviewed, &[FanBoost(1)]),
    // The PHN16-72 and PHN18-71 have one BIOS image, and an owner of the PHN18-71 made a fan sweep. Their
    // code for a light bar is that of the PH3D15-71; their controllers never read it.
    group(&["PHN14-51", "PHN14-71", "PHN16-72", "PHN18-71"], Reviewed, &[FanBoost(10), NoLightBar]),
    group(&["PH3D15-71"], Reviewed, &[FanBoost(10)]),
    // One BIOS image (1.28).
    group(&["PHN16-73", "PHN16S-71", "PHIN16S-71", "PHN18-72"], Reviewed, &[NoKbLighting, DirectModes, FanBoost(1)]),
    // The keyboard is lit by a USB chip (`hid::kyd100`); on the PH18-I71 that has the mode key only.
    group(&["PH18-I71", "PHN16-I71", "PHN16S-I71", "PHN18-I71"], Reviewed, &[NoKbLighting, FanBoost(1)]),
    // Function 7 pairs each mode with the fan table of the next louder one.
    group(&["PT14-52T"], Reviewed, &[NoFunction7, NoWinKey, FanBoost(1)]),
    group(&["PH18-I72", "PHN16-I31", "PTN16-71"], Listed, &[]),
    // ---- Nitro 2023 on: NitroSense 5
    // Linuwu-Sense pull request 157.
    group(&["AN16-41"], Reviewed, &[NoNeverTimeout, FanDuty(30)]),
    group(&["AN16-51", "AN17-41", "AN17-51", "AN17-71"], Reviewed, &[FanDuty(30)]),
    group(&["AN16-42", "AN16-43", "AN16-73", "AN17-42", "AN17-72", "ANV14-61", "ANV15-A31"], Reviewed, &[FanBoost(1)]),
    // A keyboard with the USB chip of the PHN16-I71.
    group(&["AN16-61", "AN16S-61", "AN18-61"], Reviewed, &[NoKbLighting, FanBoost(1)]),
    group(&["AN14-41"], Reviewed, &[FanBoost(10), BlackResets, EcoKeepsLimits]),
    // Acer's settings files: no keyboard lighting.
    group(&["ANV15-41", "ANV15-42"], Reviewed, &[NoKbLighting, FanBoost(1)]),
    // Two boards under one name (BIOS 1.53). ZYQ has the controller's HID interface, ZYP doesn't.
    // ZYP's own code never runs a fan below 23 % (CPU) or 20 % (GPU).
    Model {
        codes: &["ANV15-51", "ANV15-52"],
        evidence: Reviewed,
        ec_hid: Some(false),
        quirks: &[NoFunction7, OnlyModes(&[Quiet, Balanced, Performance, Eco]), DirectModes, NoKbLighting, FanDuty(30)],
    },
    Model {
        codes: &["ANV15-51", "ANV15-52"],
        evidence: Reviewed,
        ec_hid: Some(true),
        quirks: &[NoFunction7, NoMiscModes, NoKbLighting, FanBoost(1), NoChargeWindow],
    },
    // The Nitro V 16 family, from each model's BIOS (OpenSense).
    group(
        &["ANV16-41"],
        Reviewed,
        &[NoFunction7, DirectModes, EcoKeepsLimits, RgbKeyboard, NoZoneSwitch, BlackResets, FanBoost(10)],
    ),
    group(&["ANV16-42", "ANV16-61"], Reviewed, &[NoFunction7, DirectModes, EcoKeepsLimits, NoKbLighting, FanBoost(10)]),
    group(
        &["ANV16-A31", "ANV16-A71", "ANV16S-41", "ANV16S-61"],
        Reviewed,
        &[NoFunction7, DirectModes, NoKbLighting, FanBoost(1)],
    ),
    group(&["ANV16-71"], Reviewed, &[NoFunction7, DirectModes, NoKbLighting, FnLock, FanBoost(10), NoLogo]),
    group(&["ANV16S-71"], Reviewed, &[NoFunction7, DirectModes, NoKbLighting, FnLock, FanBoost(10)]),
    group(&["ANV16-72", "ANV16-I31"], Reviewed, &[NoFunction7, NoMiscModes, NoKbLighting, FanBoost(1)]),
    group(&["ANV17-41", "ANV17-61"], Reviewed, &[FanBoost(10), EcoKeepsLimits]),
    group(&["ANV17-I31"], Reviewed, &[NoKbLighting, NoWinKey, FanDuty(30)]),
    // Nitro Lite: function 7 is its operating mode, everything else on the gaming interface is empty.
    group(&["NL16-71G"], Reviewed, &[NoMiscModes, NoKbLighting]),
    group(&["ANV14-62"], Reviewed, &[]),
    group(
        &[
            "AN16-71",
            "AN16-72",
            "AN16-74",
            "AN16-A71",
            "AN16-A91",
            "AN18-71",
            "ANE16-I51",
            "ANE16-N51",
            "ANV14-71",
            "ANV15-A32",
            "ANV15-I31",
            "ANV16-A33",
            "ANV16-I32",
            "ANV16-I51",
            "ANV16S-I51",
            "ANV17-71",
            "ANV17-A31",
        ],
        Listed,
        &[],
    ),
];

/// `code` appears in `product` as a whole word: "AN515-58" is in "Nitro AN515-58-57Y8", not in
/// "Nitro AN515-580". Case doesn't matter.
fn names(product: &str, code: &str) -> bool {
    let product = product.to_ascii_uppercase();
    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_ascii_alphanumeric());
    product
        .match_indices(code)
        .any(|(i, _)| edge(product[..i].chars().next_back()) && edge(product[i + code.len()..].chars().next()))
}

/// The model of a laptop: `product` is its SMBIOS product name, `ec_hid` whether its embedded
/// controller's HID interface answered. `GENERIC` when it isn't known.
#[must_use]
pub fn find(product: &str, ec_hid: bool) -> &'static Model {
    MODELS
        .iter()
        .find(|m| m.ec_hid.is_none_or(|e| e == ec_hid) && m.codes.iter().any(|c| names(product, c)))
        .unwrap_or(&GENERIC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_models_in_full_product_names() {
        for (product, code) in [
            ("Predator PT515-51", "PT515-51"),
            ("Nitro AN515-58-57Y8", "AN515-58"),
            ("Acer Nitro AN515-51s", "AN515-51S"),
            ("nitro an517-41", "AN517-41"),
            ("Predator PHN16-72", "PHN16-72"),
            ("Predator PH16-72", "PH16-72"),
            // Reported as the name some AN17-42 carry.
            ("Predator Nitro AN17-42", "AN17-42"),
            ("T7001", "T7001"),
        ] {
            assert!(find(product, false).codes.contains(&code), "{product}");
        }
        for product in ["", "Nitro AN515-580", "XAN515-58", "Nitro AN515-58X", "Nitro AN515-51", "Swift SF314-43"] {
            assert_eq!(find(product, false), &GENERIC, "{product}");
        }
    }

    #[test]
    fn two_boards_of_one_model_differ() {
        let (zyp, zyq) = (find("Nitro ANV15-51", false), find("Nitro ANV15-51", true));
        assert!(zyp.has(FanDuty(30)) && !zyp.has(NoMiscModes));
        assert!(zyq.has(NoMiscModes) && !zyq.has(FanDuty(30)));
    }

    #[test]
    fn every_code_is_listed_once() {
        let mut seen: Vec<(&str, Option<bool>)> =
            MODELS.iter().flat_map(|m| m.codes.iter().map(|c| (*c, m.ec_hid))).collect();
        let total = seen.len();
        assert!(total > 120, "{total}");
        assert!(seen.iter().all(|(c, _)| *c == c.to_ascii_uppercase()), "codes are compared in upper case");
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), total);
        // A code that has a board variant isn't also listed without one.
        for (code, _) in seen.iter().filter(|(_, e)| e.is_some()) {
            assert!(!seen.contains(&(code, None)), "{code}");
        }
    }

    #[test]
    fn every_model_is_in_the_documentation() {
        let page = include_str!("../docs/supported-laptops.md");
        // PHIN16-71 and PHIN16S-71 are spellings of the PHN models some laptops report.
        for code in MODELS.iter().flat_map(|m| m.codes).filter(|c| !c.starts_with("PHIN")) {
            assert!(names(page, code), "{code}");
        }
    }

    #[test]
    fn the_test_status_page_matches_the_table() {
        let page = include_str!("../docs/test-status.md");
        for m in MODELS {
            let row = match m.evidence {
                Evidence::Tested => "✅ **Tested** | Used on it",
                Evidence::Reviewed => "Not tested yet | Its BIOS",
                Evidence::Reported => "Not tested yet | Other tools",
                Evidence::Listed => "Not tested yet | Acer's software",
                Evidence::Unknown => unreachable!("not in the table"),
            };
            for code in m.codes {
                assert!(page.contains(&format!("| {code} | {row} |")), "{code}");
            }
        }
    }

    #[test]
    fn describes_what_is_known() {
        let pt515 = "Predator PT515-51: tested; 4 quirks handled";
        assert_eq!(find("Predator PT515-51", false).describe("Predator PT515-51"), pt515);
        let nitro = "Nitro AN515-54";
        assert!(find(nitro, false).describe(nitro).ends_with("not tested; 3 quirks handled"));
        assert!(GENERIC.describe("").starts_with("Unknown laptop: not a known model"));
    }
}
