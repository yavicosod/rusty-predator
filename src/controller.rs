//! Hardware controller: turns user settings into firmware calls (`protocol` encodings sent
//! through a `Backend`, which is WMI in the app and `mock::Mock` in tests).
//!
//! `Settings` holds what the user asked for; what is sent to the firmware is derived from it
//! (Turbo forces fans to Max and the GPU to its Turbo level, battery power forces the GPU back
//! to Normal, Balanced and Eco drive the fans from a software curve). Every change is applied
//! as a unit and rolled back if the firmware rejects it.
//!
//! The three performance modes exclude each other:
//! - Turbo: Turbo LED and firmware turbo flag on, fans Max, GPU at its Turbo level.
//! - Balanced: full performance, fans on `Settings::balanced_curve`.
//! - Eco: OS limits through an `EcoLimiter` (CPU boost off, GPU clock cap), GPU Normal, fans
//!   on `Settings::eco_curve`.
//!
//! With none of them on, the user's own fan modes and GPU level apply.
//!
//! Writes are skipped when the firmware already holds the value: some settings react to a
//! redundant write (see `Controller::set_misc`).

use crate::fan_curve::{FanCurve, FanTrack};
use crate::hid::ec_hid::{self, ChargeWindow, EcHid, OcProfile};
use crate::models::{Model, Quirk};
use crate::protocol::{
    adaptive_charging_args, decode_adaptive_charging, decode_dust_defender_running, decode_light_bars,
    light_bar_color_input, light_bar_record, light_bar_switch, AdaptiveCharging, LightBar, LightBarEffect,
    DUST_DEFENDER_START, DUST_DEFENDER_STATUS, LIGHT_BAR_ON_LEGACY, LIGHT_BAR_SPEED,
};
use crate::protocol::{
    apge_modes_offered, battery_limit_args, battery_status_args, byte, check, coolboost_set_input,
    decode_battery_limit, decode_coolboost, decode_duty, decode_fan_mode, decode_kb_timeout, decode_lcd_overdrive,
    decode_misc, decode_rgb, decode_sensor, decode_turbo_led, decode_usb_charge, decode_win_key, fan_behavior_input,
    fan_speed_direct_input, fan_speed_input, kb_backlight_payload, kb_timeout_get_input, kb_timeout_set_input,
    kb_zone_switch_bytes, kb_zone_switch_input, lcd_overdrive_set_input, logo_behavior_input, logo_color_input,
    misc_input, misc_modes_offered, next_op_mode, rgb_zone_input, usb_charge_set_input, win_key_set_input, Arg,
    BatteryHealth, FanGroup, FanMode, FirmwareError, GpuMode, GpuOc, KbBacklight, KbEffect, KbLayout, LogoEffect,
    Method, MiscSetting, OpMode, OpTransport, Rgb, Sensor, COOLBOOST_GET, DUST_DEFENDER_GET, FAN_SLOTS,
    GPU_MODE_ACCEPTED, KB_MAX_BRIGHTNESS, KB_MAX_SPEED, KB_TIMEOUTS, KB_ZONES, LAUNCH_MANAGER_OFF, LAUNCH_MANAGER_ON,
    LIGHT_BAR_ID, LOGO_ID, PROFILE_GET, SENSOR_LIST_GET, TURBO_LED_ID, TURBO_LED_OFF, TURBO_LED_ON, USB_CHARGE_FLOORS,
    USB_CHARGE_GET, VALID_TEMP_C,
};
use crate::protocol::{
    battery_info_args, decode_battery_boost, decode_battery_info, decode_boot_animation, decode_kb_backlight,
    fan_speed_id, op_modes_for_power, ADAPTER_GET, ADAPTER_USB_C, BATTERY_CYCLES, KB_ZONE_SWITCH_ID,
    MISC_BALANCED_ALIAS, POWER_STATE_GET, SENSOR_ABSENT_GET,
};
use crate::settings::Settings;
use crate::smbios::{AcerSmbios, ENTRY_KEYBOARD_COLOR, ENTRY_LIGHT_BAR};
use std::fmt;

/// Everything a controller operation can fail with.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// COM/WMI failure (message includes the HRESULT).
    Wmi(String),
    /// The firmware answered with a non-zero status.
    Hw(Method, FirmwareError),
    /// Value out of range.
    Range(&'static str),
    /// Overclocking needs AC power (and >= 40 % battery), like in PredatorSense.
    NeedsAc,
    /// The firmware accepted a change, but reads back differently.
    NotTaken(&'static str),
    /// The feature does not exist on this machine.
    NotPresent(&'static str),
    /// A Windows setting (power plan) could not be changed.
    Os(String),
    /// The feature's write encoding comes from Acer's code and another tool, but was never tested
    /// on real hardware here; it needs `Settings::experimental`.
    Experimental(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Wmi(m) => write!(f, "WMI error: {m}"),
            Error::Hw(m, e) => write!(f, "{}: {e}", m.name()),
            Error::Range(what) => write!(f, "{what} is out of range"),
            Error::NeedsAc => f.write_str("Overclocking needs the AC adapter (not USB-C) and at least 40% battery"),
            Error::NotTaken(what) => write!(f, "The firmware did not take {what}"),
            Error::NotPresent(what) => write!(f, "{what} is not available on this model"),
            Error::Os(m) => write!(f, "Windows: {m}"),
            Error::Experimental(what) => {
                write!(f, "{what} is untested on this model: turn on Experimental features to change it")
            }
        }
    }
}

/// Result of a controller or firmware call.
pub type Result<T> = std::result::Result<T, Error>;

/// Raw access to the firmware methods.
pub trait Backend {
    /// Call a method with an integer input; returns the raw output (`gmOutput` / `uiOutput`).
    ///
    /// # Errors
    /// `Error::Wmi` when the call itself fails. The firmware's status byte is not checked here.
    fn call(&self, m: Method, input: u64) -> Result<u64>;
    /// Call a method whose input is `uint8[]` (`SetGamingKBBacklight`).
    ///
    /// # Errors
    /// `Error::Wmi` when the call itself fails.
    fn call_bytes(&self, m: Method, input: &[u8]) -> Result<u64>;
    /// Call a method whose output is `uint8[]` (`GetGamingKBBacklight`).
    ///
    /// # Errors
    /// `Error::Wmi` when the call fails or its output is not a byte array.
    fn get_bytes(&self, m: Method, input: u64) -> Result<Vec<u8>>;

    /// Call a method with several inputs (`Method::arg_names`); returns one `Vec` per output
    /// parameter, with one element for a scalar and n for an array.
    ///
    /// # Errors
    /// `Error::Wmi` when the call fails; the default implementation always fails.
    fn call_args(&self, m: Method, _args: &[Arg]) -> Result<Vec<Vec<u64>>> {
        Err(Error::Wmi(format!("{}: multi-parameter calls not supported", m.name())))
    }

    /// The raw SMBIOS table data (`MSSMBios_RawSMBiosTables.SMBiosData`), for `smbios::parse`.
    ///
    /// # Errors
    /// `Error::Wmi` when it can't be read; the default implementation always fails.
    fn smbios(&self) -> Result<Vec<u8>> {
        Err(Error::Wmi("SMBIOS not available".into()))
    }
}

/// Call a method and check its status byte; returns the payload.
fn exec<B: Backend + ?Sized>(b: &B, m: Method, input: u64) -> Result<u64> {
    query(b, m, input, check)
}

/// Call a method and decode its output with one of the `protocol::decode_*` functions.
fn query<B: Backend + ?Sized, T>(
    b: &B,
    m: Method,
    input: u64,
    decode: impl FnOnce(u64) -> std::result::Result<T, FirmwareError>,
) -> Result<T> {
    decode(b.call(m, input)?).map_err(|e| Error::Hw(m, e))
}

/// What this particular machine supports, detected with read-only calls.
#[derive(Clone, Debug, PartialEq, Default)]
#[allow(clippy::struct_excessive_bools, reason = "one independent flag per firmware feature")]
pub struct Capabilities {
    /// The laptop's entry in the model table (`models::GENERIC` when it has none).
    pub model: &'static Model,
    /// Bit n set = fan-behavior slot n has a fan.
    pub fan_slots: u32,
    /// Sensors that answer, in `Sensor::ALL` order.
    pub sensors: Vec<Sensor>,
    /// Fans whose duty cycle (%) can be read.
    pub fan_duty: Vec<Sensor>,
    /// Bit n set = keyboard zone n+1 exists.
    pub zones: u8,
    /// The Turbo LED can be read and set.
    pub turbo_led: bool,
    /// The firmware turbo flag (misc 1) exists; the Turbo button flips it.
    pub turbo_flag: bool,
    /// GPU overclock levels (misc 5) can be set.
    pub gpu_oc: bool,
    /// LCD overdrive can be switched.
    pub lcd_overdrive: bool,
    /// Lighting effects can be set (assumed whenever zone colors work).
    pub kb_effects: bool,
    /// How the lighting record is laid out.
    pub kb_layout: KbLayout,
    /// Display MUX (Hybrid / Discrete only) can be switched.
    pub gpu_mode: bool,
    /// CoolBoost (stronger Auto fan curve) is available.
    pub coolboost: bool,
    /// The Windows and Menu keys can be locked and unlocked.
    pub win_key: bool,
    /// Boot animation and sound can be switched.
    pub boot_animation: bool,
    /// Keyboard backlight idle timeout can be set.
    pub kb_timeout: bool,
    /// `APGeAction` selector of that timeout (`AcerSmbios::backlight_selector`).
    pub kb_timeout_selector: u8,
    /// The timeout goes through the EC HID interface (2025+ models) instead of `APGeAction`; its
    /// writes need Experimental.
    pub kb_timeout_ec: bool,
    /// Power-off USB charging can be set.
    pub usb_charge: bool,
    /// Acer's OEM SMBIOS structures (gaming-interface version, keyboard type, ...); empty when the
    /// table can't be read.
    pub smbios: AcerSmbios,
    /// Firmware operating modes (newer laptops) and how to switch them; empty / `None` without.
    pub op_modes: Vec<OpMode>,
    pub op_transport: Option<OpTransport>,
    /// The GPU mode switch has an Automatic setting (misc 2 reads 3).
    pub gpu_auto: bool,
    /// The firmware lists its GPU modes (misc 9), so its own setting (misc 2) can be trusted.
    pub gpu_modes_listed: bool,
    /// Fn lock (misc 15) can be read and set.
    pub fn_lock: bool,
    /// The keyboard has one colour, and its brightness is set with the backlight timeout.
    pub kb_plain_brightness: bool,
    /// The keyboard's zones are switched off in the firmware, so it is (or will soon be) dark.
    pub kb_zones_off: bool,
    /// Charge limit (health mode, 80 %) is supported.
    pub battery_limit: bool,
    /// Lid or keyboard logo lighting (`SetGamingLEDColor`).
    pub logo: bool,
    /// EC light bars (SMBIOS `0x17` = 1, layout from `GetGamingLED(0x10)`); empty without.
    pub light_bars: Vec<LightBar>,
    /// Dust Defender fan cleaning (`GetFunction(0x107)`).
    pub dust_defender: bool,
    /// Acer Adaptive Charging (`BatteryControl.GetBatteryFunctionData` answers). Shown only: its
    /// switch is in Acer's code alone, with no second source to check it against.
    pub adaptive_charging: bool,
}

impl Capabilities {
    /// Probe the machine with Get* calls only. A feature counts as present when its read
    /// succeeds and decodes; any failure (including WMI being down) means absent. `model`
    /// (`models::find`) corrects what the answers get wrong.
    pub fn detect<B: Backend + ?Sized>(b: &B, model: &'static Model) -> Capabilities {
        // SMBIOS first: several probes below depend on the gaming-interface version.
        let mut c = Capabilities {
            model,
            smbios: b.smbios().map(|t| AcerSmbios::parse(&t)).unwrap_or_default(),
            ..Capabilities::default()
        };
        // Some firmware answers 0 for a sensor it doesn't have; its list tells.
        let list = b.call(Method::GetGamingSysInfo, SENSOR_LIST_GET).unwrap_or(0);
        // The AN515-42, AN515-43, AN515-52 and AN515-53 leave the status of an earlier call in front of the list.
        let list = if list >> 24 == 0 { list } else { list & !0xFF };
        // Sensor id n is bit n + 23.
        let list = if model.has(Quirk::NoFan3) { list & !(1 << (Sensor::Fan3 as u64 + 23)) } else { list };
        c.detect_fans(b, list);
        for s in Sensor::ALL {
            let reading = query(b, Method::GetGamingSysInfo, s.input(), decode_sensor);
            // The PT515-51 has a fan 3 that its list leaves out, so a stopped fan counts when it has a
            // fan slot.
            let has_slot = s.slot().is_some_and(|slot| c.has_slot(slot));
            if reading.is_ok_and(|v| v != 0 || has_slot || !s.missing_from(list)) {
                c.sensors.push(s);
                // Elsewhere the duty ids answer 0, or the percentage last asked for.
                if let Some(input) = s.duty_input().filter(|_| model.has(Quirk::MeasuredFanSpeed)) {
                    if query(b, Method::GetGamingSysInfo, input, decode_duty).is_ok() {
                        c.fan_duty.push(s);
                    }
                }
            }
        }
        c.detect_keyboard(b);
        let ok = |m, input| exec(b, m, input).is_ok();
        // From interface 2.86 `SetGamingLED` takes a byte array whose Turbo-LED layout is not
        // confirmed; there the LED is left to the firmware.
        let led_answers = ok(Method::GetGamingLed, TURBO_LED_ID);
        c.turbo_led = led_answers && !c.smbios.at_least(2, 86) && !model.has(Quirk::NoTurboLed);
        // Firmware that lacks a misc setting may answer 0xFF instead of refusing.
        let misc = |idx: MiscSetting| query(b, Method::GetGamingMiscSetting, idx as u64, decode_misc).ok();
        c.turbo_flag = !model.has(Quirk::NoTurboFlag) && matches!(misc(MiscSetting::Turbo), Some(0 | 1));
        let max_oc = if model.has(Quirk::SlidingKeyboard) { 3 } else { 2 };
        c.gpu_oc = !model.has(Quirk::NoGpuOc) && misc(MiscSetting::GpuOc).is_some_and(|v| v & 0x0F <= max_oc);
        c.lcd_overdrive = !model.has(Quirk::NoLcdOverdrive)
            && query(b, Method::GetGamingProfile, PROFILE_GET, decode_lcd_overdrive).is_ok();
        c.boot_animation = !model.has(Quirk::NoBootAnimation)
            && misc(MiscSetting::BootAnimation).is_some_and(|v| c.boot_shown(v).is_some());
        // A per-key keyboard (area 0) is a USB device, which this timeout doesn't reach.
        let has_timeout = !model.has(Quirk::NoKbTimeout) && c.smbios.keyboard_area() != Some(0);
        if let Some(selector) = c.smbios.backlight_selector().filter(|_| has_timeout) {
            if query(b, Method::ApgeGetFunction, kb_timeout_get_input(selector), decode_kb_timeout).is_ok() {
                c.kb_timeout = true;
                c.kb_timeout_selector = selector;
            }
        }
        c.kb_plain_brightness = c.kb_timeout && c.zones == 0 && model.has(Quirk::PlainBrightness);
        c.fn_lock = model.has(Quirk::FnLock) && matches!(misc(MiscSetting::FnLock), Some(1 | 2));
        c.usb_charge = query(b, Method::ApgeGetFunction, USB_CHARGE_GET, decode_usb_charge).is_ok();
        // Misc 2 reads 1 or 2, on newer firmware also 3 (Auto). On older laptops it is a value nothing
        // acts on, so the switch also needs the list of modes in misc 9, except on the models known to
        // have it without one.
        let gpu_modes = misc(MiscSetting::GpuModeCapability);
        let has_switch = !model.has(Quirk::NoGpuMode)
            && gpu_modes.map_or(model.has(Quirk::GpuModeUnlisted), |v| v != 0xFF && v & 3 == 3);
        let gpu_mode = misc(MiscSetting::GpuMode).and_then(GpuMode::from_u8).filter(|_| has_switch);
        c.gpu_mode = gpu_mode.is_some();
        c.gpu_modes_listed = c.gpu_mode && gpu_modes.is_some();
        c.gpu_auto = c.gpu_mode && gpu_modes.is_some_and(|v| gpu_mode == Some(GpuMode::Auto) || v & 4 != 0);
        // Function 7 also answers where it is the operating mode or nothing at all; what it offers
        // tells (byte 1, from interface 2.62 bit 0 of byte 2). Older firmware may refuse to say.
        let offered = b.call(Method::ApgeGetFunction, 7).ok().filter(|&out| byte(out, 0) == 0);
        let no_coolboost = model.has(Quirk::NoFunction7) || (led_answers && model.has(Quirk::NoCoolBoostWithTurboLed));
        c.coolboost = !no_coolboost
            && offered.is_none_or(|out| byte(out, 1) == 1 || byte(out, 2) & 1 != 0)
            && query(b, Method::ApgeGetFunction, COOLBOOST_GET, decode_coolboost).is_ok();
        c.win_key =
            !model.has(Quirk::NoWinKey) && query(b, Method::GetGamingProfile, PROFILE_GET, decode_win_key).is_ok();
        c.detect_op_modes(b);
        c.battery_limit = b
            .call_args(Method::GetBatteryHealthControlStatus, &battery_status_args())
            .ok()
            .and_then(|outs| decode_battery_limit(&outs))
            .is_some();
        c.logo = !model.has(Quirk::NoLogo) && ok(Method::GetGamingLedBehavior, LOGO_ID);
        // The layout comes back as `uint8[]`; value 2 of SMBIOS 0x17 is a USB light bar (HID).
        if c.smbios.entry(ENTRY_LIGHT_BAR) == Some(1) && !model.has(Quirk::NoLightBar) {
            let wide = c.smbios.at_least(2, 91);
            c.light_bars = b
                .get_bytes(Method::GetGamingLed, LIGHT_BAR_ID)
                .map_or_else(|_| Vec::new(), |out| decode_light_bars(&out, wide));
        }
        c.adaptive_charging = b
            .call_args(Method::GetBatteryFunctionData, &adaptive_charging_args())
            .ok()
            .and_then(|outs| decode_adaptive_charging(&outs))
            .is_some();
        // Dust Defender is a sub-function of function 7: where that is the operating mode, starting
        // it would switch the mode.
        c.dust_defender = c.op_transport != Some(OpTransport::Apge)
            && c.smbios.at_least(2, 62)
            && b.call(Method::ApgeGetFunction, DUST_DEFENDER_GET)
                .is_ok_and(|out| byte(out, 0) == 0 && byte(out, 3) == 1);
        c
    }

    /// The fan slots. Where the firmware has a list of sensors (`list`), a slot has a fan when its
    /// speed sensor is listed, whatever mode it reads: 0 is a fan nobody has set yet. The PT515-51
    /// leaves its fan 3 out of the list, so an unlisted slot counts when it is set to a mode, has a
    /// speed, and the firmware refuses sensors it doesn't know; other firmware keeps a stored mode for
    /// a fan that isn't there (PH315-53). Without a list, a slot with a mode has a fan.
    fn detect_fans<B: Backend + ?Sized>(&mut self, b: &B, list: u64) {
        let has_list = check(list).unwrap_or(0) >> 16 != 0;
        let honest = has_list && b.call(Method::GetGamingSysInfo, SENSOR_ABSENT_GET).is_ok_and(|o| check(o).is_err());
        for slot in 0..FAN_SLOTS {
            let mode = query(b, Method::GetGamingFanBehavior, 1 << slot, |o| decode_fan_mode(slot, o));
            let Ok(mode) = mode else { continue };
            let sensor = Sensor::ALL.into_iter().find(|s| s.slot() == Some(slot)).filter(|_| has_list);
            let present = match sensor {
                Some(s) if !s.missing_from(list) => true,
                Some(_) => mode.is_some() && honest && exec(b, Method::GetGamingFanSpeed, fan_speed_id(slot)).is_ok(),
                None => mode.is_some(),
            };
            if present {
                self.fan_slots |= 1 << slot;
            }
        }
    }

    /// Misc setting 6 as "the boot animation is shown"; `None` for a value this firmware doesn't have.
    fn boot_shown(&self, v: u8) -> Option<bool> {
        decode_boot_animation(v, self.smbios.at_least(2, 96))
    }

    /// The keyboard's colour zones and the layout of its lighting record. SMBIOS says whether there
    /// are zones at all: a per-key keyboard (area 0) is a USB device (`hid`), and one with a single
    /// colour has none. From interface 2.86 some firmware sets the zones but can't read them back;
    /// there SMBIOS gives their number, as long as the lighting record answers. Other firmware answers
    /// for zones the keyboard doesn't have, so there are never more than SMBIOS says.
    fn detect_keyboard<B: Backend + ?Sized>(&mut self, b: &B) {
        let newer = self.smbios.at_least(2, 86);
        let layout = self.model.find(|q| if let Quirk::Layout(l) = q { Some(l) } else { None });
        self.kb_layout = layout.unwrap_or(if newer { KbLayout::Sense5 } else { KbLayout::Nitro3 });
        let (area, color) = (self.smbios.keyboard_area(), self.smbios.entry(ENTRY_KEYBOARD_COLOR));
        let rgb = self.model.has(Quirk::RgbKeyboard) || (area != Some(0) && color != Some(1));
        if self.model.has(Quirk::NoKbLighting) || !rgb {
            return;
        }
        for z in 0..KB_ZONES {
            if exec(b, Method::GetGamingRgbKb, 1 << z).is_ok() {
                self.zones |= 1 << z;
            }
        }
        if let (0, true, Some(2), Some(zones @ (3 | 4))) = (self.zones, newer, color, area) {
            if b.get_bytes(Method::GetGamingKbBacklight, 1).is_ok_and(|record| record.len() >= 8) {
                self.zones = (1 << zones) - 1;
            }
        }
        if let Some(zones @ 1..=4) = area {
            self.zones &= (1 << zones) - 1;
        }
        // Lighting effects ride on the same firmware block as the zone colors.
        self.kb_effects = self.zones != 0;
        // On these the controller takes the switched-off zones over at the next sensor reading.
        self.kb_zones_off = self.kb_effects
            && newer
            && self.kb_layout == KbLayout::Nitro3
            && b.get_bytes(Method::GetGamingLed, KB_ZONE_SWITCH_ID).is_ok_and(|out| out.get(4) == Some(&0));
    }

    /// The keyboard's lighting effects, in combo-box order.
    #[must_use]
    pub fn effects(&self) -> &'static [KbEffect] {
        if self.model.has(Quirk::PlainZones) {
            &KbEffect::ALL[..1]
        } else if self.model.has(Quirk::MoreEffects) {
            &KbEffect::ALL
        } else {
            self.kb_layout.effects()
        }
    }

    /// The backlight timeouts offered, in combo-box order.
    #[must_use]
    pub fn kb_timeouts(&self) -> &'static [u8] {
        if self.model.has(Quirk::TimeoutOnOff) {
            return &KB_TIMEOUTS[..2];
        }
        &KB_TIMEOUTS[usize::from(self.model.has(Quirk::NoNeverTimeout))..]
    }

    /// Changing the keyboard lighting needs Experimental: only the PT515-51's layout was tested.
    #[must_use]
    pub fn kb_experimental(&self) -> bool {
        self.kb_effects && self.kb_layout != KbLayout::Predator3
    }

    /// Lowest Custom fan speed (%) sent to this model (`Quirk::FanDuty`), 0 for no limit.
    #[must_use]
    pub fn fan_floor(&self) -> u8 {
        self.model.find(|q| if let Quirk::FanDuty(min) = q { Some(min) } else { None }).unwrap_or(0)
    }

    /// Custom fan speeds are extra speed over the firmware's Auto, in steps of this many percent
    /// (`Quirk::FanBoost`).
    #[must_use]
    pub fn fan_boost(&self) -> Option<u8> {
        self.model.find(|q| if let Quirk::FanBoost(step) = q { Some(step.max(1)) } else { None })
    }

    /// A Custom fan speed replaces the firmware's curve: nothing there speeds up a fan that was set
    /// too slow, so the app has to (`Controller::curve_tick`).
    #[must_use]
    pub fn fixed_fans(&self) -> bool {
        self.model.has(Quirk::MeasuredFanSpeed) || self.fan_floor() > 0
    }

    /// A Turbo button may be there to watch: the firmware has its flag, or no operating modes, whose
    /// mode key would send the same event.
    #[must_use]
    pub fn turbo_button(&self) -> bool {
        self.turbo_flag || (self.has_turbo() && !self.has_mode_key())
    }

    /// The Turbo event is this laptop's mode key.
    #[must_use]
    pub fn has_mode_key(&self) -> bool {
        self.op_transport.is_some() && !self.model.has(Quirk::TurboKeyToggles)
    }

    /// Operating modes: misc 11 when it holds a known mode (offered set from misc 10's mask, else
    /// the Compal set Quiet/Balanced/Performance), otherwise `GetFunction(7)` when it offers more
    /// than CoolBoost. On the APGe transport CoolBoost becomes one of the modes, so the separate
    /// CoolBoost switch is dropped.
    fn detect_op_modes<B: Backend + ?Sized>(&mut self, b: &B) {
        let model = self.model;
        let misc = |idx: MiscSetting| query(b, Method::GetGamingMiscSetting, idx as u64, decode_misc).ok();
        let value = misc(MiscSetting::OpMode);
        // A mask of 0xFF means the setting is absent.
        let mask = misc(MiscSetting::OpModeCapability).filter(|&m| m != 0xFF).unwrap_or(0);
        let offered = misc_modes_offered(mask);
        let current = value.and_then(|v| OpTransport::Misc.mode(v));
        let known = current.is_some() && (value != Some(MISC_BALANCED_ALIAS) || !offered.is_empty());
        if known && !model.has(Quirk::NoMiscModes) {
            let working = model.find(|q| if let Quirk::OnlyModes(m) = q { Some(m) } else { None });
            self.op_modes = offered;
            self.op_modes.retain(|m| working.is_none_or(|w| w.contains(m)));
            if self.op_modes.is_empty() {
                self.op_modes = working.unwrap_or(&[OpMode::Quiet, OpMode::Balanced, OpMode::Performance]).to_vec();
            }
            self.op_transport = Some(OpTransport::Misc);
            return;
        }
        if model.has(Quirk::NoFunction7) {
            return;
        }
        let Ok(out) = b.call(Method::ApgeGetFunction, 7) else { return };
        let offered = apge_modes_offered(out, self.smbios.version);
        if offered.iter().any(|m| matches!(m, OpMode::Quiet | OpMode::Performance | OpMode::Turbo)) {
            self.op_modes = offered;
            self.op_transport = Some(OpTransport::Apge);
            self.coolboost = false;
        }
    }

    /// Fan-behavior slot `slot` has a fan.
    #[must_use]
    pub fn has_slot(&self, slot: u32) -> bool {
        self.fan_slots & (1 << slot) != 0
    }

    /// The slots of group `g` that have a fan.
    pub fn group_slots(&self, g: FanGroup) -> impl Iterator<Item = u32> + '_ {
        g.slots().iter().copied().filter(|&slot| self.has_slot(slot))
    }

    /// At least one fan of group `g` exists.
    #[must_use]
    pub fn has_group(&self, g: FanGroup) -> bool {
        self.group_slots(g).next().is_some()
    }

    /// Turbo mode has something to drive: the Turbo LED, GPU overclocking or fans.
    #[must_use]
    pub fn has_turbo(&self) -> bool {
        self.turbo_led || self.gpu_oc || self.fan_slots != 0
    }

    /// Keyboard zone `idx` (0-based) exists.
    #[must_use]
    pub fn has_zone(&self, idx: usize) -> bool {
        idx < KB_ZONES && self.zones & (1 << idx) != 0
    }
}

/// Pause between two lighting calls: Acer waits this long after each.
fn settle() {
    #[cfg(not(test))]
    std::thread::sleep(std::time::Duration::from_millis(30));
}

/// `percent` % of `v`, rounded down.
fn percent_of(v: u8, percent: u16) -> u8 {
    u8::try_from(u16::from(v) * percent / 100).unwrap_or(u8::MAX)
}

/// OS-side limits used by Eco mode (CPU power plan, GPU clock cap). Returns an optional note
/// for the user, e.g. when one of the limits is not available on this machine.
pub trait EcoLimiter {
    /// Turn the limits on (GPU capped at `gpu_mhz`, 0 = no cap) or off. Turning them off when
    /// they are not on must be a cheap no-op: it runs at every start, for crash recovery.
    ///
    /// # Errors
    /// `Error::Os` when Windows refuses the change; the active power plan then stays as it was.
    fn set_eco(&mut self, on: bool, gpu_mhz: u16) -> Result<Option<String>>;
}

/// No OS limits (tests, `--status`).
pub struct NoEcoLimiter;

impl EcoLimiter for NoEcoLimiter {
    fn set_eco(&mut self, _on: bool, _gpu_mhz: u16) -> Result<Option<String>> {
        Ok(None)
    }
}

/// Result of checking for a press of the physical Turbo button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurboButton {
    /// Not pressed since the last poll.
    Unchanged,
    /// Pressed: Turbo is now on.
    On,
    /// Pressed: Turbo is now off.
    Off,
    /// Pressed while overclocking is not allowed (battery): switched back off.
    RefusedOnBattery,
}

/// What the app does about a Custom fan speed on laptops whose firmware doesn't guard it
/// (`Capabilities::fixed_fans`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FanGuard {
    /// Nothing: the user's speed runs.
    #[default]
    Off,
    /// Too hot: every fan on Max until it has cooled down.
    Hot,
    /// The temperature can't be read (or the app is closing): Custom fans on Auto.
    Blind,
}

/// CPU and GPU temperature (°C) that start the guard, and those that end it. The app's own choice:
/// 92 °C is where the Balanced curve reaches 100 %.
const GUARD_ON: (u16, u16) = (92, 85);
const GUARD_OFF: (u16, u16) = (84, 77);
/// Unreadable temperatures in a row that hand the fans back to the firmware.
const GUARD_MISSES: u8 = 3;

/// Returns (on AC, battery percent if known).
pub type PowerReader = fn() -> (bool, Option<u8>);

/// PredatorSense's AC/battery rule: overclocking (Turbo, GPU Faster) stops on battery or below
/// 30 % and comes back on AC once the battery is at 40 % again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerGate {
    allowed: bool,
}

impl Default for PowerGate {
    fn default() -> Self {
        PowerGate { allowed: true }
    }
}

impl PowerGate {
    /// Battery percent below which overclocking stops (even on AC).
    pub const STOP_BELOW: u8 = 30;
    /// Battery percent at which overclocking comes back (on AC).
    pub const RESUME_AT: u8 = 40;

    /// Overclocking is currently allowed.
    #[must_use]
    pub fn allowed(self) -> bool {
        self.allowed
    }

    /// `battery` is `None` when unknown or there is no battery. Returns true if the state changed.
    pub fn update(&mut self, on_ac: bool, battery: Option<u8>) -> bool {
        let new = if self.allowed {
            on_ac && battery.is_none_or(|p| p >= Self::STOP_BELOW)
        } else {
            on_ac && battery.is_none_or(|p| p >= Self::RESUME_AT)
        };
        let changed = new != self.allowed;
        self.allowed = new;
        changed
    }
}

/// Parts of the hardware state that `apply` writes: bit flags, combined with `|`.
pub mod part {
    /// Turbo LED and firmware turbo flag.
    pub const TURBO: u16 = 1 << 0;
    /// Fan modes and Custom speeds.
    pub const FANS: u16 = 1 << 1;
    /// GPU overclock level.
    pub const GPU: u16 = 1 << 2;
    /// LCD overdrive.
    pub const LCD_OVERDRIVE: u16 = 1 << 3;
    /// Keyboard lighting effect and, for Static, the zone colors.
    pub const KB_LIGHTING: u16 = 1 << 4;
    /// CoolBoost.
    pub const COOLBOOST: u16 = 1 << 5;
    /// Win key lock.
    pub const WIN_KEY: u16 = 1 << 6;
    /// Boot animation and sound.
    pub const BOOT_ANIMATION: u16 = 1 << 7;
    /// Keyboard backlight idle timeout.
    pub const KB_TIMEOUT: u16 = 1 << 8;
    /// Power-off USB charging.
    pub const USB_CHARGE: u16 = 1 << 9;
    /// Every part.
    pub const ALL: u16 = TURBO
        | FANS
        | GPU
        | LCD_OVERDRIVE
        | KB_LIGHTING
        | COOLBOOST
        | WIN_KEY
        | BOOT_ANIMATION
        | KB_TIMEOUT
        | USB_CHARGE;
    /// Kept by the firmware itself (boot animation and LCD overdrive can also be changed in BIOS
    /// setup, USB charging in Acer Care Center), so the firmware is the truth: read at start and
    /// after sleep, written only when the user changes them in the app. PredatorSense does the
    /// same for boot animation and LCD overdrive.
    pub const FIRMWARE_OWNED: u16 = LCD_OVERDRIVE | BOOT_ANIMATION | USB_CHARGE;
    /// Restored from the settings file at start and after sleep.
    pub const RESTORE: u16 = ALL & !FIRMWARE_OWNED;
}

/// The user's settings plus everything needed to put them on the hardware.
#[allow(clippy::struct_excessive_bools, reason = "independent facts last read from the firmware")]
pub struct Controller<B: Backend> {
    /// The firmware (WMI in the app, a mock in the tests).
    pub hw: B,
    /// What this laptop supports, detected at start.
    pub caps: Capabilities,
    /// What the user chose (saved to the settings file by the caller).
    pub settings: Settings,
    /// AC and battery state, for the overclocking rule.
    pub power: PowerGate,
    /// Read when Turbo or a GPU overclock is chosen; `None` keeps `power` as it is.
    pub read_power: Option<PowerReader>,
    /// Eco's OS-side limits; `NoEcoLimiter` until the app installs the real one.
    pub limiter: Box<dyn EcoLimiter>,
    /// Balanced/Eco fan curve fell back to the firmware's Auto (temperatures unreadable).
    pub curve_fell_back_to_auto: bool,
    /// Curve state per fan group (smoothed temperature, current speed).
    pub tracks: [FanTrack; 2],
    /// Guard of a Custom speed, and the unreadable temperatures in a row it has seen.
    pub guard: FanGuard,
    guard_misses: u8,
    /// Firmware operating mode last read or set (`refresh_firmware_state`).
    pub op_mode: Option<OpMode>,
    /// The operating mode to go back to when Turbo ends, on laptops where Turbo is one.
    mode_before_turbo: Option<OpMode>,
    /// On AC as Windows sees it, and on an adapter strong enough for overclocking (a weak USB-C one
    /// isn't), as of the last `on_power`.
    plugged: bool,
    on_ac: bool,
    /// The firmware's own word on whether the higher operating modes are allowed. `None` when it
    /// can't tell; some firmware always says no, so a no counts only after a yes.
    boost: Option<bool>,
    boost_seen: bool,
    /// A battery calibration is running, last read.
    pub battery_calibrating: bool,
    /// Charge cycles of the battery, last read.
    pub battery_cycles: Option<u16>,
    /// Fn lock on (F1-F12 first), last read or set.
    pub fn_lock: Option<bool>,
    /// Brightness of a one-colour keyboard, last read or set.
    pub kb_plain_brightness: Option<u8>,
    /// Charge limit on, last read or set.
    pub battery_limit_on: bool,
    /// Adaptive charging state and learned window, last read.
    pub adaptive: Option<AdaptiveCharging>,
    /// The EC HID interface of 2025+ models (`attach_ec_hid`).
    pub ec_hid: Option<EcHid>,
    /// From the EC HID interface, last read: the current mode's GPU overclock profile and the
    /// battery charge window.
    pub ec_oc: Option<OcProfile>,
    pub ec_charge: Option<ChargeWindow>,
}

/// The fans stay on Auto in this operating mode.
fn locks_fans(mode: OpMode) -> bool {
    matches!(mode, OpMode::Quiet | OpMode::Eco)
}

impl<B: Backend> Controller<B> {
    /// A controller that has written nothing yet (call `apply` to put `settings` on the hardware).
    pub fn new(hw: B, caps: Capabilities, settings: Settings) -> Self {
        Controller {
            hw,
            caps,
            settings,
            power: PowerGate::default(),
            read_power: None,
            limiter: Box::new(NoEcoLimiter),
            curve_fell_back_to_auto: false,
            tracks: Default::default(),
            guard: FanGuard::Off,
            guard_misses: 0,
            op_mode: None,
            mode_before_turbo: None,
            plugged: true,
            on_ac: true,
            boost: None,
            boost_seen: false,
            battery_calibrating: false,
            battery_cycles: None,
            fn_lock: None,
            kb_plain_brightness: None,
            battery_limit_on: false,
            adaptive: None,
            ec_hid: None,
            ec_oc: None,
            ec_charge: None,
        }
    }

    /// Use the EC HID interface of a 2025+ model: its operating modes replace any WMI ones (Acer
    /// sets the mode there on these models), and the backlight timeout goes through it when
    /// `APGeAction` has none.
    pub fn attach_ec_hid(&mut self, ec: EcHid) {
        if !ec.modes.is_empty() {
            self.caps.op_modes.clone_from(&ec.modes);
            self.caps.op_transport = Some(OpTransport::EcHid);
        }
        if !self.caps.kb_timeout && ec.backlight().is_some() {
            self.caps.kb_timeout = true;
            self.caps.kb_timeout_ec = true;
        }
        self.ec_hid = Some(ec);
        self.refresh_firmware_state();
    }

    /// The operating modes allowed now: fewer on battery or a weak adapter, as the EC HID interface
    /// says or, elsewhere, as Acer's app limits them (`protocol::op_modes_for_power`).
    #[must_use]
    pub fn allowed_op_modes(&self) -> Vec<OpMode> {
        if let (Some(ec), Some(OpTransport::EcHid)) = (&self.ec_hid, self.caps.op_transport) {
            return ec.allowed_modes();
        }
        // A USB-C charger alone doesn't limit the modes here: the firmware's own flag does.
        let usb_c = self.plugged && !self.on_ac;
        let boost = self.boost.unwrap_or(usb_c || self.power.allowed());
        op_modes_for_power(&self.caps.op_modes, self.plugged, boost)
    }

    /// Windows says AC, but the laptop runs from a USB-C charger too weak for overclocking. Asked
    /// only where the laptop can tell.
    fn on_weak_adapter(&self) -> bool {
        if let Some(ec) = &self.ec_hid {
            return ec.status(ec_hid::STATUS_AC).is_some_and(|v| v.trailing_zeros() >= 2)
                && ec.status(ec_hid::STATUS_PD_ADAPTER) != Some(1);
        }
        self.caps.smbios.reports_adapter()
            && self
                .hw
                .call(Method::ApgeGetFunction, ADAPTER_GET)
                .is_ok_and(|out| byte(out, 0) == 0 && byte(out, 1) == ADAPTER_USB_C)
    }

    /// Take the power source without reacting to it (start-up): `on_power` compares with it later.
    pub fn read_power_source(&mut self, on_ac: bool, battery: Option<u8>) {
        self.note_power_source(on_ac);
        self.power.update(self.on_ac, battery);
    }

    fn note_power_source(&mut self, on_ac: bool) {
        self.plugged = on_ac;
        self.on_ac = on_ac && !self.on_weak_adapter();
        if matches!(self.caps.op_transport, Some(OpTransport::Misc | OpTransport::Apge)) {
            let flag = query(&self.hw, Method::GetGamingSysInfo, POWER_STATE_GET, decode_battery_boost).ok();
            self.boost_seen |= flag == Some(true);
            self.boost = flag.filter(|&allowed| allowed || self.boost_seen);
        }
    }

    /// Turbo is an operating mode here, and the app may switch it.
    fn turbo_is_a_mode(&self) -> bool {
        self.settings.experimental && self.caps.op_modes.contains(&OpMode::Turbo)
    }

    /// Acer keeps the fans on Auto in the firmware's Quiet and Eco modes, and so does this app
    /// (Turbo aside). Only with Experimental on: without it the app can't leave such a mode, and
    /// wouldn't notice another program leaving it.
    #[must_use]
    pub fn fans_locked(&self) -> bool {
        self.settings.experimental
            && !self.settings.turbo
            && self.caps.op_transport.is_some()
            && self.op_mode.is_some_and(locks_fans)
    }

    /// Run `change`; if it locked or unlocked the fans, send them what now applies.
    fn with_fans_following(&mut self, change: impl FnOnce(&mut Self)) -> Result<()> {
        let was = self.fans_locked();
        change(self);
        if self.fans_locked() == was || self.caps.fan_slots == 0 {
            return Ok(());
        }
        self.apply(part::FANS)
    }

    /// `refresh_firmware_state` while running: another program may have changed the operating mode.
    ///
    /// # Errors
    /// A firmware or WMI failure (`Error::Hw`, `Error::Wmi`) of the fans' part.
    pub fn follow_firmware_state(&mut self) -> Result<()> {
        self.with_fans_following(Self::refresh_firmware_state)
    }

    /// The Experimental switch.
    ///
    /// # Errors
    /// As `follow_firmware_state`; the switch is set either way.
    pub fn set_experimental(&mut self, on: bool) -> Result<()> {
        self.with_fans_following(|c| c.settings.experimental = on)
    }

    /// Fail unless the user turned on Experimental features (see `Error::Experimental`).
    ///
    /// # Errors
    /// `Error::Experimental(what)` while `Settings::experimental` is off.
    pub fn require_experimental(&self, what: &'static str) -> Result<()> {
        if self.settings.experimental {
            Ok(())
        } else {
            Err(Error::Experimental(what))
        }
    }

    /// Read the firmware-kept state the app shows but doesn't store: the operating mode and the
    /// charge limit (start, resume, after a mode-key event). Read-only.
    pub fn refresh_firmware_state(&mut self) {
        self.op_mode = self.caps.op_transport.and_then(|t| {
            let value = match t {
                OpTransport::Misc => {
                    query(&self.hw, Method::GetGamingMiscSetting, MiscSetting::OpMode as u64, decode_misc)
                }
                OpTransport::Apge => query(&self.hw, Method::ApgeGetFunction, 0x207, |o| check(o).map(|v| byte(v, 0))),
                OpTransport::EcHid => return self.ec_hid.as_ref().and_then(EcHid::mode),
            };
            value.ok().and_then(|v| t.mode(v))
        });
        if let Some(ec) = &self.ec_hid {
            self.ec_oc = self.op_mode.and_then(|m| ec.oc_profile(m));
            self.ec_charge = ec.charge_window();
        }
        if self.caps.battery_limit {
            let health = self.battery_health().unwrap_or_default();
            (self.battery_limit_on, self.battery_calibrating) = (health.limit, health.calibrating);
            self.battery_cycles = self
                .hw
                .call_args(Method::GetBattInfoInterface, &battery_info_args(BATTERY_CYCLES))
                .ok()
                .and_then(|outs| decode_battery_info(&outs));
        }
        if self.caps.fn_lock {
            let lock = query(&self.hw, Method::GetGamingMiscSetting, MiscSetting::FnLock as u64, decode_misc);
            self.fn_lock = lock.ok().map(|v| v == 1);
        }
        if self.caps.kb_plain_brightness {
            let input = kb_timeout_get_input(self.caps.kb_timeout_selector);
            self.kb_plain_brightness =
                query(&self.hw, Method::ApgeGetFunction, input, decode_kb_timeout).ok().map(|(b, _)| b);
        }
        if self.caps.adaptive_charging {
            self.adaptive = self
                .hw
                .call_args(Method::GetBatteryFunctionData, &adaptive_charging_args())
                .ok()
                .and_then(|outs| decode_adaptive_charging(&outs));
        }
    }

    /// Charge limit and calibration, as the firmware reports them now.
    fn battery_health(&self) -> Option<BatteryHealth> {
        let outs = self.hw.call_args(Method::GetBatteryHealthControlStatus, &battery_status_args());
        outs.ok().and_then(|outs| decode_battery_limit(&outs))
    }

    /// Switch the firmware operating mode (laptops with `op_transport`), and remember it. A mode
    /// chosen by hand ends Turbo where Turbo is a mode too. Experimental.
    ///
    /// # Errors
    /// `Error::NotPresent` when the laptop has no such mode or not on this power source,
    /// `Error::Experimental` unless enabled, or a firmware or WMI failure.
    pub fn set_op_mode(&mut self, mode: OpMode) -> Result<()> {
        if self.caps.op_transport.is_none() {
            return Err(Error::NotPresent("Operating modes"));
        }
        if !self.caps.op_modes.contains(&mode) {
            return Err(Error::NotPresent("This operating mode"));
        }
        self.require_experimental("Switching operating modes")?;
        if !self.allowed_op_modes().contains(&mode) {
            return Err(Error::NotPresent("This operating mode on battery or this adapter"));
        }
        if self.settings.turbo && self.turbo_is_a_mode() {
            self.update(part::TURBO | part::FANS | part::GPU, |s| s.turbo = false)?;
        }
        self.write_op_mode(mode)?;
        self.settings.op_mode = Some(mode);
        Ok(())
    }

    /// Set the operating mode with the fans it wants: on Auto before a mode that keeps them there,
    /// the user's own again after leaving one.
    fn write_op_mode(&mut self, mode: OpMode) -> Result<()> {
        let was_locked = self.fans_locked();
        let locks = locks_fans(mode) && !self.settings.turbo;
        let slots = self.caps.fan_slots;
        let on_auto = FanGroup::ALL.iter().all(|&g| self.effective_fan_mode(g) == FanMode::Auto);
        if locks && !on_auto && slots != 0 {
            let auto = FanGroup::ALL.map(|g| (g, FanMode::Auto));
            exec(&self.hw, Method::SetGamingFanBehavior, fan_behavior_input(&auto, slots))?;
        }
        let r = self.send_op_mode(mode);
        if r.is_err() && (locks || was_locked) {
            let _ = self.apply(part::FANS);
        }
        r?;
        if was_locked && !locks {
            self.apply(part::FANS)?;
        }
        Ok(())
    }

    /// The mode's own firmware calls. Misc-setting firmware may step Intel's power profile up or down
    /// from where it is, and only Balanced sets it outright (AN515-57), so other modes are set from
    /// Balanced there. Eco is set from Quiet where it has no power limits of its own.
    fn send_op_mode(&mut self, mode: OpMode) -> Result<()> {
        let t = self.caps.op_transport.ok_or(Error::NotPresent("Operating modes"))?;
        if t == OpTransport::EcHid {
            let ec = self.ec_hid.as_ref().ok_or(Error::NotPresent("Operating modes"))?;
            ec.set_mode(mode)?;
            self.op_mode = Some(mode);
            self.ec_oc = ec.oc_profile(mode);
            return Ok(());
        }
        let input = t.set_input(mode).ok_or(Error::NotPresent("This operating mode"))?;
        let method = match t {
            OpTransport::Misc => Method::SetGamingMiscSetting,
            OpTransport::Apge | OpTransport::EcHid => Method::ApgeSetFunction,
        };
        let first = if mode == OpMode::Eco && self.caps.model.has(Quirk::EcoKeepsLimits) {
            Some(OpMode::Quiet)
        } else if mode != OpMode::Balanced && !self.caps.model.has(Quirk::DirectModes) {
            Some(OpMode::Balanced)
        } else {
            None
        };
        if let Some(first) = first.filter(|_| t == OpTransport::Misc) {
            let current = query(&self.hw, Method::GetGamingMiscSetting, MiscSetting::OpMode as u64, decode_misc);
            if current.ok().and_then(|v| t.mode(v)) != Some(first) {
                let input = t.set_input(first).ok_or(Error::NotPresent("This operating mode"))?;
                exec(&self.hw, method, input)?;
                self.op_mode = Some(first);
            }
        }
        exec(&self.hw, method, input)?;
        self.op_mode = Some(mode);
        Ok(())
    }

    /// The mode key on laptops with operating modes, where the firmware leaves switching to the
    /// app: go to the next mode for the power source (`next_op_mode`). Returns the new mode.
    ///
    /// # Errors
    /// As `set_op_mode`; `Error::NotPresent` when there is no mode to go to.
    pub fn mode_key(&mut self) -> Result<OpMode> {
        let next = next_op_mode(self.op_mode, &self.allowed_op_modes(), self.on_ac)
            .ok_or(Error::NotPresent("Operating modes"))?;
        self.set_op_mode(next).map(|()| next)
    }

    /// `mode`, or Balanced where the power source doesn't allow it.
    fn allowed_or_balanced(&self, mode: OpMode) -> OpMode {
        if self.allowed_op_modes().contains(&mode) {
            mode
        } else {
            OpMode::Balanced
        }
    }

    /// Put the user's operating mode back (start-up, after sleep). Always written: some firmware
    /// still reports the old mode after sleep (ANV15-51).
    fn restore_op_mode(&mut self) -> Result<()> {
        if !self.settings.experimental || self.caps.op_transport.is_none() {
            return Ok(());
        }
        if self.settings.turbo && self.turbo_is_a_mode() {
            let known = [self.mode_before_turbo, self.settings.op_mode, self.op_mode];
            let before = known.into_iter().flatten().find(|&m| m != OpMode::Turbo);
            self.mode_before_turbo = Some(before.unwrap_or(OpMode::Balanced));
            return self.write_op_mode(OpMode::Turbo);
        }
        match self.settings.op_mode.filter(|m| self.caps.op_modes.contains(m)) {
            Some(mode) => self.write_op_mode(self.allowed_or_balanced(mode)),
            None => Ok(()),
        }
    }

    /// Follow a change of the power source (call it a few seconds after the last one): Balanced while
    /// the user's operating mode isn't allowed, that mode again afterwards. Only for a mode chosen in
    /// this app. Returns the mode switched to.
    ///
    /// # Errors
    /// A firmware or WMI failure (`Error::Hw`, `Error::Wmi`).
    pub fn follow_power_source(&mut self) -> Result<Option<OpMode>> {
        let Some(chosen) = self.settings.op_mode.filter(|_| self.settings.experimental) else {
            return Ok(None);
        };
        if self.settings.turbo || !self.caps.op_modes.contains(&chosen) {
            return Ok(None);
        }
        let want = self.allowed_or_balanced(chosen);
        if self.op_mode == Some(want) {
            return Ok(None);
        }
        self.write_op_mode(want).map(|()| Some(want))
    }

    /// Fn lock on (F1-F12 first) or off (media keys first). Experimental.
    ///
    /// # Errors
    /// `Error::NotPresent` without it, `Error::Experimental` unless enabled, or a firmware or WMI
    /// failure.
    pub fn set_fn_lock(&mut self, on: bool) -> Result<()> {
        if !self.caps.fn_lock {
            return Err(Error::NotPresent("Fn lock"));
        }
        self.require_experimental("Fn lock")?;
        exec(&self.hw, Method::SetGamingMiscSetting, misc_input(MiscSetting::FnLock, if on { 1 } else { 2 }))?;
        self.fn_lock = Some(on);
        self.settings.fn_lock = Some(on);
        Ok(())
    }

    /// Brightness (a multiple of `KB_BRIGHTNESS_STEP`) of a keyboard without colour zones. The
    /// firmware keeps it. Experimental.
    ///
    /// # Errors
    /// `Error::NotPresent` without it, `Error::Experimental` unless enabled, `Error::NotTaken` when it
    /// reads back differently, or a firmware or WMI failure.
    pub fn set_kb_plain_brightness(&mut self, brightness: u8) -> Result<()> {
        if !self.caps.kb_plain_brightness {
            return Err(Error::NotPresent("Keyboard brightness"));
        }
        self.require_experimental("Keyboard brightness")?;
        let selector = self.caps.kb_timeout_selector;
        let read = || query(&self.hw, Method::ApgeGetFunction, kb_timeout_get_input(selector), decode_kb_timeout);
        let (_, secs) = read()?;
        exec(&self.hw, Method::ApgeSetFunction, kb_timeout_set_input(selector, brightness, secs))?;
        let (now, _) = read()?;
        self.kb_plain_brightness = Some(now);
        if now == brightness {
            Ok(())
        } else {
            Err(Error::NotTaken("the keyboard brightness"))
        }
    }

    /// Charge limit (health mode: stop charging at 80 %) on or off. Experimental.
    ///
    /// # Errors
    /// `Error::NotPresent` without the feature, `Error::Experimental` unless enabled, or a firmware
    /// or WMI failure (a non-zero `uReturn` as `Error::Hw`).
    pub fn set_battery_limit(&mut self, on: bool) -> Result<()> {
        if !self.caps.battery_limit {
            return Err(Error::NotPresent("Battery charge limit"));
        }
        self.require_experimental("The battery charge limit")?;
        if self.battery_health().is_some_and(|h| h.calibrating) {
            self.battery_calibrating = true;
            return Err(Error::NotPresent("The charge limit during a battery calibration"));
        }
        // The two limits don't mix (Acer's app switches one off before the other goes on).
        let window = self.ec_charge.filter(|w| on && w.on && self.charge_window_settable());
        if window.is_some() {
            self.set_charge_window(None)?;
        }
        let r = self.write_battery_limit(on);
        // Refused: rather the old limit than none.
        if let (Err(_), Some(w)) = (&r, window) {
            let _ = self.set_charge_window(Some((w.upper, w.lower)));
        }
        r
    }

    fn write_battery_limit(&mut self, on: bool) -> Result<()> {
        let outs = self.hw.call_args(Method::SetBatteryHealthControl, &battery_limit_args(on))?;
        match outs.first().and_then(|r| r.first()) {
            // Some firmware answers 0 although its controller ignored the change.
            Some(0) => {
                let taken = || self.battery_health().is_some_and(|h| h.limit == on);
                let ok = taken() || {
                    #[cfg(not(test))]
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    taken()
                };
                self.battery_limit_on = ok == on;
                ok.then_some(()).ok_or(Error::NotTaken("the charge limit"))
            }
            other => {
                let code = other.and_then(|&c| u8::try_from(c).ok()).unwrap_or(0xFF);
                Err(Error::Hw(Method::SetBatteryHealthControl, FirmwareError::Status(code)))
            }
        }
    }

    /// The controller's charge window can be changed: it reads back, and something acts on it.
    #[must_use]
    pub fn charge_window_settable(&self) -> bool {
        self.ec_charge.is_some()
            && self.ec_hid.as_ref().is_some_and(|ec| ec.version.has_charge_window())
            && !self.caps.model.has(Quirk::NoChargeWindow)
    }

    /// Stop charging at `upper` % and start again at `lower` %; `None` switches the window off. The
    /// controller keeps it until it is reset. Experimental.
    ///
    /// # Errors
    /// `Error::NotPresent` without it, `Error::Experimental` unless enabled, or a refusal by the
    /// controller or the firmware.
    pub fn set_charge_window(&mut self, limits: Option<(u8, u8)>) -> Result<()> {
        if !self.charge_window_settable() {
            return Err(Error::NotPresent("The charge window"));
        }
        self.require_experimental("The charge window")?;
        let limit = limits.is_some() && self.caps.battery_limit && self.battery_limit_on;
        if limit {
            self.set_battery_limit(false)?;
        }
        let ec = self.ec_hid.as_ref().ok_or(Error::NotPresent("The charge window"))?;
        let (upper, lower) = limits.unwrap_or((0, 0));
        match ec.set_charge_window(ChargeWindow { on: limits.is_some(), upper, lower }) {
            Ok(window) => {
                self.ec_charge = Some(window);
                Ok(())
            }
            Err(e) => {
                // Refused: rather the old limit than none.
                if limit {
                    let _ = self.write_battery_limit(true);
                }
                Err(e)
            }
        }
    }

    /// Logo lighting effect and colour (kept in the settings). Experimental.
    ///
    /// # Errors
    /// `Error::NotPresent` without a logo, `Error::Experimental` unless enabled, or a firmware or
    /// WMI failure; the settings are left as they were.
    pub fn set_logo(&mut self, effect: LogoEffect, color: Rgb) -> Result<()> {
        if !self.caps.logo {
            return Err(Error::NotPresent("Logo lighting"));
        }
        self.require_experimental("Logo lighting")?;
        // The colour call sets the effect to Static, so the effect comes last.
        exec(&self.hw, Method::SetGamingLedColor, logo_color_input(color, effect))?;
        settle();
        exec(&self.hw, Method::SetGamingLedBehavior, logo_behavior_input(effect))?;
        self.settings.logo_effect = effect;
        self.settings.logo_color = color;
        self.settings.restore_logo = true;
        Ok(())
    }

    /// EC light-bar effect and colour, on every bar (kept in the settings: the firmware can't report
    /// them). Experimental. Off and Static follow Acer's `SendColors`: per bar the on/off write, the
    /// light-bar record with only the brightness, then each zone's colour; Off is black at
    /// brightness 0. Other effects are one light-bar record. Acer waits 30 ms after each call.
    ///
    /// # Errors
    /// `Error::NotPresent` without a light bar, `Error::Experimental` unless enabled, or a firmware or
    /// WMI failure; the settings are left as they were.
    pub fn set_light_bar(&mut self, effect: LightBarEffect, color: Rgb) -> Result<()> {
        if self.caps.light_bars.is_empty() {
            return Err(Error::NotPresent("Light bar"));
        }
        self.require_experimental("Light bar lighting")?;
        let hw = &self.hw;
        let record = |r: [u8; 16]| {
            check(hw.call_bytes(Method::SetGamingKbBacklight, &r)?)
                .map_err(|e| Error::Hw(Method::SetGamingKbBacklight, e))
        };
        if matches!(effect, LightBarEffect::Off | LightBarEffect::Static) {
            let (c, brightness) = if effect == LightBarEffect::Off { (Rgb::new(0, 0, 0), 0) } else { (color, 100) };
            let lit = c != Rgb::new(0, 0, 0);
            for &bar in &self.caps.light_bars {
                // Acer only logs this call's answer, so its status is not checked either.
                if self.caps.smbios.at_least(2, 86) {
                    hw.call_bytes(Method::SetGamingLed, &light_bar_switch(bar, lit, self.caps.smbios.at_least(2, 91)))?;
                } else {
                    hw.call(Method::SetGamingLed, LIGHT_BAR_ON_LEGACY)?;
                }
                settle();
                record(light_bar_record(0, 0, brightness, Rgb::new(0, 0, 0)))?;
                settle();
                for zone in 1..=bar.zones {
                    exec(hw, Method::SetGamingRgbKb, light_bar_color_input(bar, zone, c))?;
                    settle();
                }
            }
        } else {
            let c = if effect.takes_color() { color } else { Rgb::new(0, 0, 0) };
            record(light_bar_record(effect.wire(), LIGHT_BAR_SPEED, 100, c))?;
        }
        self.settings.light_bar_effect = effect;
        self.settings.light_bar_color = color;
        self.settings.restore_light_bar = true;
        Ok(())
    }

    /// Start Dust Defender: the fans run backwards for a while and the firmware stops them by
    /// itself. Experimental.
    ///
    /// # Errors
    /// `Error::NotPresent` without it, `Error::Experimental` unless enabled, or a firmware or WMI
    /// failure (status `DUST_DEFENDER_BUSY` when the firmware can't start it now).
    pub fn start_dust_defender(&self) -> Result<()> {
        if !self.caps.dust_defender {
            return Err(Error::NotPresent("Dust Defender"));
        }
        self.require_experimental("Dust Defender")?;
        exec(&self.hw, Method::ApgeSetFunction, DUST_DEFENDER_START).map(|_| ())
    }

    /// Dust Defender is running (false when it can't be read).
    pub fn dust_defender_running(&self) -> bool {
        self.caps.dust_defender
            && query(&self.hw, Method::ApgeGetFunction, DUST_DEFENDER_STATUS, decode_dust_defender_running)
                .unwrap_or(false)
    }

    /// Fan curve of the active Balanced/Eco mode (Turbo overrides both).
    pub fn active_curve(&self) -> Option<&FanCurve> {
        if self.settings.turbo {
            None
        } else if self.settings.eco {
            Some(&self.settings.eco_curve)
        } else if self.settings.balanced {
            Some(&self.settings.balanced_curve)
        } else {
            None
        }
    }

    /// Fan mode actually sent for group `g`: Max under Turbo, Auto in the firmware's quiet modes,
    /// Custom while a curve runs (Auto if it fell back), otherwise the user's choice, as far as the
    /// guard leaves it.
    pub fn effective_fan_mode(&self, g: FanGroup) -> FanMode {
        if self.settings.turbo {
            FanMode::Max
        } else if self.fans_locked() {
            FanMode::Auto
        } else if self.active_curve().is_some() {
            if self.curve_fell_back_to_auto {
                FanMode::Auto
            } else {
                FanMode::Custom
            }
        } else {
            match (self.guard, self.settings.fan_mode[g.index()]) {
                (FanGuard::Hot, _) => FanMode::Max,
                (FanGuard::Blind, FanMode::Custom) => FanMode::Auto,
                (_, mode) => mode,
            }
        }
    }

    /// Custom duty (%) for group `g`: the curve's while one runs, otherwise the user's.
    pub fn effective_fan_pct(&self, g: FanGroup) -> u8 {
        if self.active_curve().is_some() {
            self.tracks[g.index()].pct()
        } else {
            self.settings.fan_pct[g.index()]
        }
    }

    /// GPU level actually sent: Normal on battery and in Eco, Turbo under Turbo, otherwise the
    /// user's level capped at Faster.
    pub fn effective_gpu_oc(&self) -> GpuOc {
        if !self.power.allowed() || (self.settings.eco && !self.settings.turbo) {
            GpuOc::Normal
        } else if self.settings.turbo {
            GpuOc::Turbo
        } else {
            // The firmware ties its turbo flag to GPU level Turbo (misc 1 reads 1 exactly when
            // misc 5 reads 0x22), so outside
            // Turbo mode the GPU tops out at Faster; anything higher would switch Turbo back on.
            self.settings.gpu_oc.min(GpuOc::Faster)
        }
    }

    /// Write the selected parts (`part::*`) of the derived state to the firmware. Each value is
    /// read first and written only when it differs. Stops at the first error.
    ///
    /// # Errors
    /// The first firmware or WMI failure (`Error::Hw`, `Error::Wmi`); parts after it are not
    /// written.
    pub fn apply(&self, parts: u16) -> Result<()> {
        let hw = &self.hw;
        if parts & part::TURBO != 0 {
            if self.caps.turbo_led {
                let on = query(hw, Method::GetGamingLed, TURBO_LED_ID, decode_turbo_led)?;
                if on != self.settings.turbo {
                    exec(hw, Method::SetGamingLed, if self.settings.turbo { TURBO_LED_ON } else { TURBO_LED_OFF })?;
                }
            }
            if self.caps.turbo_flag {
                self.set_misc(MiscSetting::Turbo, u8::from(self.settings.turbo), 0xFF)?;
            }
        }
        if parts & part::FANS != 0 && self.caps.fan_slots != 0 {
            let items = FanGroup::ALL.map(|g| (g, self.effective_fan_mode(g)));
            let speeds = || {
                let mut custom = items.iter().filter(|(_, m)| *m == FanMode::Custom);
                custom.try_for_each(|(g, _)| self.send_fan_speed(*g, self.effective_fan_pct(*g)))
            };
            // Custom starts with the speed last sent. Where that is the fan's own duty it may be 0,
            // so the speed goes first; the PT515-51 ignores a speed sent before the mode.
            let speed_first = self.caps.fan_floor() > 0;
            if speed_first {
                speeds()?;
            }
            exec(hw, Method::SetGamingFanBehavior, fan_behavior_input(&items, self.caps.fan_slots))?;
            if !speed_first {
                speeds()?;
            }
        }
        if parts & part::GPU != 0 && self.caps.gpu_oc {
            // Read back as 0x2L (L = level), hence the 0x0F mask.
            let mut level = self.effective_gpu_oc();
            if self.caps.model.has(Quirk::SlidingKeyboard) && level == GpuOc::Turbo {
                let open = query(hw, Method::GetGamingMiscSetting, MiscSetting::KeyboardOpen as u64, decode_misc);
                if open.ok() != Some(1) {
                    level = GpuOc::Faster;
                }
            }
            self.set_misc(MiscSetting::GpuOc, level as u8, 0x0F)?;
        }
        if parts & part::COOLBOOST != 0 && self.caps.coolboost {
            let on = query(hw, Method::ApgeGetFunction, COOLBOOST_GET, decode_coolboost)?;
            if on != self.settings.coolboost {
                exec(hw, Method::ApgeSetFunction, coolboost_set_input(self.settings.coolboost))?;
            }
        }
        if parts & part::LCD_OVERDRIVE != 0 && self.caps.lcd_overdrive {
            let on = query(hw, Method::GetGamingProfile, PROFILE_GET, decode_lcd_overdrive)?;
            if on != self.settings.lcd_overdrive {
                exec(hw, Method::SetGamingProfile, lcd_overdrive_set_input(self.settings.lcd_overdrive))?;
            }
        }
        if parts & part::BOOT_ANIMATION != 0 && self.caps.boot_animation {
            // The newer values also hold a sound setting: written only when the animation differs.
            let input = MiscSetting::BootAnimation as u64;
            let now = query(hw, Method::GetGamingMiscSetting, input, decode_misc)?;
            if self.caps.boot_shown(now) != Some(self.settings.boot_animation) {
                let want = u8::from(self.settings.boot_animation);
                self.write_misc(MiscSetting::BootAnimation, want, 0xFF)?;
            }
        }
        if parts & part::KB_TIMEOUT != 0 && self.caps.kb_timeout_ec {
            // Experimental: left alone until the user turns it on.
            if let (Some(ec), true) = (&self.ec_hid, self.settings.experimental) {
                if ec.backlight().map(|(_, t)| t) != Some(u16::from(self.settings.kb_timeout)) {
                    ec.set_backlight_timeout(u16::from(self.settings.kb_timeout))?;
                }
            }
        } else if parts & part::KB_TIMEOUT != 0 && self.caps.kb_timeout {
            let selector = self.caps.kb_timeout_selector;
            let (brightness, secs) =
                query(hw, Method::ApgeGetFunction, kb_timeout_get_input(selector), decode_kb_timeout)?;
            // Where the model limits the choice, a value from another laptop's settings isn't sent.
            let offered = self.caps.kb_timeouts();
            let refused = offered.len() < KB_TIMEOUTS.len() && !offered.contains(&self.settings.kb_timeout);
            if secs != self.settings.kb_timeout && !refused {
                // The firmware stores brightness in the same call: send back what it holds.
                let input = kb_timeout_set_input(selector, brightness, self.settings.kb_timeout);
                exec(hw, Method::ApgeSetFunction, input)?;
            }
        }
        if parts & part::USB_CHARGE != 0 && self.caps.usb_charge {
            let floor = query(hw, Method::ApgeGetFunction, USB_CHARGE_GET, decode_usb_charge)?;
            if floor != self.settings.usb_charge {
                exec(hw, Method::ApgeSetFunction, usb_charge_set_input(self.settings.usb_charge))?;
            }
        }
        if parts & part::KB_LIGHTING != 0 && self.caps.kb_effects {
            self.send_kb_lighting()?;
        }
        if parts & part::WIN_KEY != 0 && self.caps.win_key {
            let on = query(hw, Method::GetGamingProfile, PROFILE_GET, decode_win_key)?;
            if on != self.settings.win_key || self.caps.model.has(Quirk::WinKeyReadsLocked) {
                exec(hw, Method::SetGamingProfile, win_key_set_input(self.settings.win_key))?;
            }
        }
        Ok(())
    }

    /// Write a misc setting only if it differs: the firmware treats a write of the value it
    /// already holds like a Turbo-button press (seen on a PT515-51 after a button press).
    /// `mask` selects the bits of the read-back that hold the value.
    fn set_misc(&self, idx: MiscSetting, want: u8, mask: u8) -> Result<()> {
        let cur = byte(exec(&self.hw, Method::GetGamingMiscSetting, idx as u64)?, 0) & mask;
        if cur != want {
            self.write_misc(idx, want, mask)?;
        }
        Ok(())
    }

    /// Write a misc setting. Some firmware (PT315-51, ANV16-41) answers with the input itself, so the
    /// index stands where the status belongs; there the value read back decides.
    fn write_misc(&self, idx: MiscSetting, value: u8, mask: u8) -> Result<()> {
        let (method, input) = (Method::SetGamingMiscSetting, misc_input(idx, value));
        let out = self.hw.call(method, input)?;
        let Err(e) = check(out) else { return Ok(()) };
        let read = || query(&self.hw, Method::GetGamingMiscSetting, idx as u64, decode_misc);
        if out & 0xFFFF == input && read().is_ok_and(|v| v & mask == value) {
            return Ok(());
        }
        Err(Error::Hw(method, e))
    }

    /// The keyboard lighting: the record with the effect and, for Static, the zone colours. Later
    /// layouts also switch the zones on first (black ones off), and `Quirk::StaticLast` models need
    /// the record after the colours. Left alone while it needs Experimental and that is off, or when
    /// the saved effect is one this keyboard doesn't have.
    fn send_kb_lighting(&self) -> Result<()> {
        let (caps, model, layout) = (&self.caps, self.caps.model, self.caps.kb_layout);
        let mut kb = self.settings.kb;
        if !caps.effects().contains(&kb.effect) || (caps.kb_experimental() && !self.settings.experimental) {
            return Ok(());
        }
        kb.color = self.corrected(kb.color);
        let record = |kb: &KbBacklight| {
            check(self.hw.call_bytes(Method::SetGamingKbBacklight, &kb_backlight_payload(kb, layout))?)
                .map(drop)
                .map_err(|e| Error::Hw(Method::SetGamingKbBacklight, e))
        };
        if kb.effect != KbEffect::Static {
            return record(&kb);
        }
        let zones = || (0..KB_ZONES).filter(|&z| caps.has_zone(z));
        let lit = zones().filter(|&z| self.settings.zones[z] != Rgb::default()).fold(0u8, |m, z| m | 1 << z);
        if lit == 0 && model.has(Quirk::BlackResets) {
            kb.brightness = 0;
            return record(&kb);
        }
        if layout != KbLayout::Predator3 && !model.has(Quirk::NoZoneSwitch) {
            // Acer only logs this call's answer, so its status is not checked either.
            match caps.smbios.led_array_len() {
                Some(len) => self.hw.call_bytes(Method::SetGamingLed, &kb_zone_switch_bytes(lit, len))?,
                None => self.hw.call(Method::SetGamingLed, kb_zone_switch_input(lit))?,
            };
            settle();
        }
        let last = model.has(Quirk::StaticLast);
        if !last && !model.has(Quirk::PlainZones) {
            record(&kb)?;
            settle();
        }
        for (i, z) in zones().enumerate() {
            if i > 0 {
                settle();
            }
            self.send_zone(z)?;
        }
        if last {
            settle();
            record(&kb)?;
        }
        Ok(())
    }

    /// Percent of red this model's LEDs get (`Quirk::DimRed`).
    fn red_percent(&self) -> u16 {
        self.caps.model.find(|q| if let Quirk::DimRed(p) = q { Some(u16::from(p)) } else { None }).unwrap_or(100)
    }

    /// `c` as it is sent, with the model's colour correction.
    fn corrected(&self, c: Rgb) -> Rgb {
        Rgb { r: percent_of(c.r, self.red_percent()), ..c }
    }

    /// Set the Custom speed of every fan in group `g`: each fan has its own speed id (the GPU
    /// group has two fans). The PT515-51's goes through its calibration; other firmware takes the
    /// percentage as is.
    fn send_fan_speed(&self, g: FanGroup, duty: u8) -> Result<()> {
        let measured = self.caps.model.has(Quirk::MeasuredFanSpeed);
        let encode = if measured { fan_speed_input } else { fan_speed_direct_input };
        let step = self.caps.fan_boost().unwrap_or(1);
        let duty = (duty.max(self.caps.fan_floor()).saturating_add(step / 2) / step * step).min(100);
        for slot in self.caps.group_slots(g) {
            let input = encode(slot, duty).ok_or(Error::Range("fan speed"))?;
            exec(&self.hw, Method::SetGamingFanSpeed, input)?;
        }
        Ok(())
    }

    /// Send the color of keyboard zone `z` (0-based).
    fn send_zone(&self, z: usize) -> Result<()> {
        let mut c = self.corrected(self.settings.zones[z]);
        if self.caps.model.has(Quirk::StaticLast) || self.caps.model.has(Quirk::PlainZones) {
            let dim = |v| percent_of(v, u16::from(self.settings.kb.brightness.min(KB_MAX_BRIGHTNESS)));
            c = Rgb::new(dim(c.r), dim(c.g), dim(c.b));
        }
        let input = rgb_zone_input(1 << z, c).ok_or(Error::Range("keyboard zone"))?;
        exec(&self.hw, Method::SetGamingRgbKb, input).map(drop)
    }

    /// Change settings and apply `parts`; on failure restore the previous settings and
    /// re-apply them (best effort). Nothing is written when the change is a no-op.
    fn update(&mut self, parts: u16, change: impl FnOnce(&mut Settings)) -> Result<()> {
        let old = self.settings.clone();
        change(&mut self.settings);
        if self.settings == old {
            return Ok(());
        }
        if parts & part::FANS != 0 {
            (self.guard, self.guard_misses) = (FanGuard::Off, 0);
        }
        if let Err(e) = self.follow_turbo(old.turbo).and_then(|()| self.apply(parts)) {
            let failed = self.settings.turbo;
            self.settings = old;
            let _ = self.follow_turbo(failed);
            let _ = self.apply(parts);
            return Err(e);
        }
        Ok(())
    }

    /// Where Turbo is an operating mode, switch to it with the app's Turbo, and back to the mode
    /// before it afterwards. `was` is Turbo before the change just made to the settings.
    fn follow_turbo(&mut self, was: bool) -> Result<()> {
        if was == self.settings.turbo {
            return Ok(());
        }
        if self.settings.turbo {
            if !self.turbo_is_a_mode() {
                return Ok(());
            }
            if !self.allowed_op_modes().contains(&OpMode::Turbo) {
                return Err(Error::NeedsAc);
            }
            // Already known when a failed "off" is undone.
            let before = self.mode_before_turbo.or(self.op_mode.filter(|&m| m != OpMode::Turbo));
            let before = before.unwrap_or(OpMode::Balanced);
            if let Err(e) = self.write_op_mode(OpMode::Turbo) {
                let _ = self.write_op_mode(before);
                return Err(e);
            }
            self.mode_before_turbo = Some(before);
        } else if let Some(before) = self.mode_before_turbo {
            // Also with Experimental off by now: this undoes what the app did.
            self.write_op_mode(self.allowed_or_balanced(before))?;
            self.mode_before_turbo = None;
            // A Turbo mode picked earlier must not come back by itself.
            if self.settings.op_mode == Some(OpMode::Turbo) {
                self.settings.op_mode = Some(before);
            }
        }
        Ok(())
    }

    /// Drop Eco's OS limits before another mode takes over. Returns whether Eco was on.
    fn release_eco(&mut self) -> Result<bool> {
        if !self.settings.eco {
            return Ok(false);
        }
        self.limiter.set_eco(false, self.settings.eco_gpu_mhz)?;
        Ok(true)
    }

    /// Undo `release_eco` when the change that needed it failed.
    fn restore_eco(&mut self, released: bool) {
        if released && self.settings.eco {
            let _ = self.limiter.set_eco(true, self.settings.eco_gpu_mhz);
        }
    }

    /// A change that leaves Turbo, Balanced and Eco: release Eco's limits, apply, roll back on
    /// failure.
    fn update_leaving_modes(&mut self, parts: u16, change: impl FnOnce(&mut Settings)) -> Result<()> {
        let modal = self.settings.turbo || self.settings.eco || self.settings.balanced;
        let parts = if modal { parts | part::TURBO | part::FANS | part::GPU } else { parts };
        let released = self.release_eco()?;
        let r = self.update(parts, |s| {
            change(s);
            s.turbo = false;
            s.eco = false;
            s.balanced = false;
        });
        if r.is_err() {
            self.restore_eco(released);
        }
        r
    }

    /// The user's fan mode for group `g`. Picking a fan mode by hand leaves Turbo, Balanced and
    /// Eco, like PredatorSense leaves Turbo.
    ///
    /// # Errors
    /// `Error::NotPresent` when the group has no controllable fan, or a firmware or WMI failure
    /// (`Error::Hw`, `Error::Wmi`); the settings are left as they were.
    pub fn set_fan_mode(&mut self, g: FanGroup, m: FanMode) -> Result<()> {
        if !self.caps.has_group(g) {
            return Err(Error::NotPresent("fan"));
        }
        self.update_leaving_modes(part::FANS, |s| s.fan_mode[g.index()] = m)
    }

    /// The user's Custom duty (%) for group `g`; written only while the group runs on Custom,
    /// otherwise just stored for later.
    ///
    /// # Errors
    /// `Error::Range` above 100 %, `Error::NotPresent` when the group has no controllable fan, or a
    /// firmware or WMI failure (`Error::Hw`, `Error::Wmi`); the settings are left as they were.
    pub fn set_fan_pct(&mut self, g: FanGroup, pct: u8) -> Result<()> {
        if pct > 100 {
            return Err(Error::Range("fan speed"));
        }
        if !self.caps.has_group(g) {
            return Err(Error::NotPresent("fan"));
        }
        // Only the speed: sending the mode again makes the PT515-51's fans start over.
        let live = self.active_curve().is_none() && self.effective_fan_mode(g) == FanMode::Custom;
        let old = std::mem::replace(&mut self.settings.fan_pct[g.index()], pct);
        if live && old != pct {
            self.send_fan_speed(g, pct).inspect_err(|_| {
                let _ = self.send_fan_speed(g, old);
            })?;
        }
        Ok(())
    }

    /// The user's GPU level. Turbo means Turbo mode; any other choice leaves the modes.
    ///
    /// # Errors
    /// `Error::NotPresent` without GPU overclocking, `Error::NeedsAc` for an overclock on battery,
    /// or a firmware or WMI failure (`Error::Hw`, `Error::Wmi`); the settings are left as they
    /// were.
    pub fn set_gpu_oc(&mut self, level: GpuOc) -> Result<()> {
        if !self.caps.gpu_oc {
            return Err(Error::NotPresent("GPU overclocking"));
        }
        // GPU level Turbo is the firmware's Turbo mode.
        if level == GpuOc::Turbo {
            return self.set_turbo(true);
        }
        if level != GpuOc::Normal {
            self.refresh_power()?;
            if !self.power.allowed() {
                return Err(Error::NeedsAc);
            }
        }
        self.update_leaving_modes(part::GPU, |s| s.gpu_oc = level)
    }

    /// Turbo mode on/off. On ends Balanced and Eco and needs AC power; off returns to the
    /// user's own fan modes and GPU level.
    ///
    /// # Errors
    /// `Error::NotPresent` when the model has nothing Turbo could drive, `Error::NeedsAc` to turn
    /// it on on battery, `Error::Os` when Eco's limits can't be removed, or a firmware or WMI
    /// failure (`Error::Hw`, `Error::Wmi`); the settings are left as they were.
    pub fn set_turbo(&mut self, on: bool) -> Result<()> {
        if !self.caps.has_turbo() {
            return Err(Error::NotPresent("Turbo"));
        }
        if on {
            self.refresh_power()?;
            if !self.power.allowed() {
                return Err(Error::NeedsAc);
            }
        }
        let released = on && self.release_eco()?;
        let r = self.update(part::TURBO | part::FANS | part::GPU, |s| {
            s.turbo = on;
            if on {
                s.eco = false;
                s.balanced = false;
            }
        });
        if r.is_err() {
            self.restore_eco(released);
        }
        r
    }

    /// Windows sends no event as the battery charges, so choosing an overclock reads the battery
    /// itself. `on_power` writes the GPU level: the choice may equal the paused one, and `update`
    /// writes nothing when the settings don't change.
    fn refresh_power(&mut self) -> Result<()> {
        if let Some(read) = self.read_power {
            let (on_ac, battery) = read();
            self.on_power(on_ac, battery)?;
        }
        Ok(())
    }

    /// Eco mode on/off. OS limits go first (if Windows refuses, nothing changes), then the
    /// firmware part (fans on the Eco curve, GPU Normal); a firmware failure takes the OS
    /// limits back.
    ///
    /// # Errors
    /// `Error::Os` when Windows refuses the limits (nothing changed), or a firmware or WMI failure
    /// (`Error::Hw`, `Error::Wmi`); the settings are left as they were, with the limits taken back.
    pub fn set_eco(&mut self, on: bool) -> Result<Option<String>> {
        if on == self.settings.eco {
            return Ok(None);
        }
        let mhz = self.settings.eco_gpu_mhz;
        let note = self.limiter.set_eco(on, mhz)?;
        let saved = (self.tracks, self.curve_fell_back_to_auto);
        if on {
            let c = self.settings.eco_curve.clone();
            self.prime(&c);
        }
        let r = self.update(part::TURBO | part::FANS | part::GPU, |s| {
            s.eco = on;
            if on {
                s.turbo = false;
                s.balanced = false;
            }
        });
        if let Err(e) = r {
            (self.tracks, self.curve_fell_back_to_auto) = saved;
            let _ = self.limiter.set_eco(!on, mhz);
            return Err(e);
        }
        Ok(note)
    }

    /// Balanced mode on/off: full performance, fans on the Balanced curve.
    ///
    /// # Errors
    /// `Error::NotPresent` without fan control, `Error::Os` when Eco's limits can't be removed, or
    /// a firmware or WMI failure (`Error::Hw`, `Error::Wmi`); the settings are left as they were.
    pub fn set_balanced(&mut self, on: bool) -> Result<()> {
        if on == self.settings.balanced {
            return Ok(());
        }
        if on && self.caps.fan_slots == 0 {
            return Err(Error::NotPresent("fan control"));
        }
        let released = on && self.release_eco()?;
        let saved = (self.tracks, self.curve_fell_back_to_auto);
        if on {
            let c = self.settings.balanced_curve.clone();
            self.prime(&c);
        }
        let r = self.update(part::TURBO | part::FANS | part::GPU, |s| {
            s.balanced = on;
            if on {
                s.eco = false;
                s.turbo = false;
            }
        });
        if r.is_err() {
            (self.tracks, self.curve_fell_back_to_auto) = saved;
            self.restore_eco(released);
        }
        r
    }

    /// Flip Balanced; returns the new state.
    ///
    /// # Errors
    /// As `set_balanced`.
    pub fn toggle_balanced(&mut self) -> Result<bool> {
        let on = !self.settings.balanced;
        self.set_balanced(on).map(|()| on)
    }

    /// A temperature sensor's value, 0 included; `None` when unreadable or implausible.
    fn read_temp(&self, s: Sensor) -> Option<u16> {
        let value = query(&self.hw, Method::GetGamingSysInfo, s.input(), decode_sensor).ok()?;
        (value <= *VALID_TEMP_C.end()).then_some(value)
    }

    /// Temperature that drives a fan group: CPU fan by CPU, GPU fans by GPU, or by the CPU where the
    /// GPU has no sensor or is asleep (it then reads 0). `None` when unreadable or implausible.
    fn group_temp(&self, g: FanGroup) -> Option<f32> {
        let gpu = g == FanGroup::Gpu && self.caps.sensors.contains(&Sensor::GpuTemp);
        let temp = match if gpu { self.read_temp(Sensor::GpuTemp)? } else { 0 } {
            0 => self.read_temp(Sensor::CpuTemp)?,
            t => t,
        };
        (temp != 0).then_some(f32::from(temp))
    }

    /// Start a curve from the current temperatures (no smoothing history yet). Falls back to
    /// Auto (`curve_fell_back_to_auto`) when a temperature is unreadable.
    fn prime(&mut self, curve: &FanCurve) {
        self.tracks = Default::default();
        let mut missing = false;
        for g in FanGroup::ALL {
            if !self.caps.has_group(g) {
                continue;
            }
            match self.group_temp(g) {
                Some(t) => {
                    self.tracks[g.index()].step(curve, t);
                }
                None => missing = true,
            }
        }
        self.curve_fell_back_to_auto = missing;
    }

    /// Status-line summary of the curve, e.g. "Fans: CPU 25% (61 °C), GPU off (55 °C)".
    pub fn curve_status(&self) -> String {
        if let (true, Some(mode)) = (self.fans_locked(), self.op_mode) {
            return format!("Fans on Auto (firmware mode {})", mode.label());
        }
        if self.curve_fell_back_to_auto {
            return "Fans on Auto (temperature unreadable)".into();
        }
        let describe = |g: FanGroup| {
            let track = self.tracks[g.index()];
            let pct = track.pct().max(self.caps.fan_floor());
            let speed = match (pct, self.caps.fan_boost()) {
                (0, Some(_)) => "Auto".to_string(),
                (_, Some(_)) => format!("Auto +{pct}%"),
                (0, None) => "off".to_string(),
                (_, None) => format!("{pct}%"),
            };
            match track.temp() {
                Some(celsius) => format!("{} {speed} ({celsius:.0} °C)", g.label()),
                None => format!("{} {speed}", g.label()),
            }
        };
        let groups: Vec<String> = FanGroup::ALL.into_iter().filter(|g| self.caps.has_group(*g)).map(describe).collect();
        format!("Fans: {}", groups.join(", "))
    }

    /// `curve_tick` has something to do: a Balanced/Eco curve, or a Custom speed to guard.
    #[must_use]
    pub fn needs_fan_tick(&self) -> bool {
        self.active_curve().is_some() || self.guards_custom()
    }

    /// The user's Custom speed runs on firmware that wouldn't speed the fan up by itself.
    fn guards_custom(&self) -> bool {
        let custom = FanGroup::ALL
            .iter()
            .any(|&g| self.caps.has_group(g) && self.settings.fan_mode[g.index()] == FanMode::Custom);
        custom && self.caps.fixed_fans() && !self.settings.turbo && !self.fans_locked() && self.active_curve().is_none()
    }

    /// One step of the guard: Max while it is hot, the user's speed again once it has cooled down,
    /// and Auto when the CPU temperature can't be read a few times in a row.
    fn guard_tick(&mut self) -> Result<Option<String>> {
        if !self.guards_custom() {
            return Ok(None);
        }
        let saved = self.guard;
        let next = if let Some(cpu) = self.read_temp(Sensor::CpuTemp).filter(|&t| t != 0) {
            self.guard_misses = 0;
            // 0 is a sleeping GPU.
            let gpu = self.read_temp(Sensor::GpuTemp).unwrap_or(0);
            let above = |limit: (u16, u16)| cpu >= limit.0 || gpu >= limit.1;
            let slow = FanGroup::ALL.iter().any(|&g| {
                self.caps.has_group(g)
                    && self.settings.fan_mode[g.index()] != FanMode::Max
                    && (self.settings.fan_mode[g.index()] == FanMode::Auto || self.settings.fan_pct[g.index()] < 100)
            });
            let stay = saved == FanGuard::Hot && above((GUARD_OFF.0 + 1, GUARD_OFF.1 + 1));
            if slow && (above(GUARD_ON) || stay) {
                FanGuard::Hot
            } else {
                FanGuard::Off
            }
        } else {
            self.guard_misses = self.guard_misses.saturating_add(1);
            if self.guard_misses < GUARD_MISSES {
                saved
            } else {
                FanGuard::Blind
            }
        };
        if next == saved {
            return Ok(None);
        }
        self.guard = next;
        if let Err(e) = self.apply(part::FANS) {
            self.guard = saved;
            return Err(e);
        }
        Ok(Some(
            match next {
                FanGuard::Hot => "Fans on Max: too hot for your Custom speed",
                FanGuard::Blind => "Fans on Auto (temperature unreadable)",
                FanGuard::Off => "Fans back on your Custom speed",
            }
            .into(),
        ))
    }

    /// Balanced/Eco fan curve, or the guard of a Custom speed; call every 2 s while `needs_fan_tick`.
    /// Only changed speeds are
    /// written. Returns the curve summary when something changed. A failed write leaves the
    /// curve state as it was, so the next tick tries the same change again.
    ///
    /// # Errors
    /// A firmware or WMI failure (`Error::Hw`, `Error::Wmi`); the curve state is left as it was.
    pub fn curve_tick(&mut self) -> Result<Option<String>> {
        let saved = (self.tracks, self.curve_fell_back_to_auto);
        let r = self.advance_curve();
        if r.is_err() {
            (self.tracks, self.curve_fell_back_to_auto) = saved;
        }
        r
    }

    /// One curve step for `curve_tick`: read the temperatures, step the tracks, write changes.
    fn advance_curve(&mut self) -> Result<Option<String>> {
        let Some(curve) = self.active_curve().cloned() else { return self.guard_tick() };
        if self.fans_locked() {
            return Ok(None);
        }
        let groups: Vec<FanGroup> = FanGroup::ALL.into_iter().filter(|g| self.caps.has_group(*g)).collect();
        let temps: Vec<Option<f32>> = groups.iter().map(|g| self.group_temp(*g)).collect();
        if temps.iter().any(Option::is_none) {
            if self.curve_fell_back_to_auto {
                return Ok(None);
            }
            // Fail safe: hand the fans back to the firmware.
            self.curve_fell_back_to_auto = true;
            self.apply(part::FANS)?;
            return Ok(Some(self.curve_status()));
        }
        let was_auto = self.curve_fell_back_to_auto;
        self.curve_fell_back_to_auto = false;
        let before = self.tracks.map(|t| t.pct());
        for (g, temp) in groups.iter().zip(&temps) {
            self.tracks[g.index()].step(&curve, temp.unwrap_or_default());
        }
        let after = self.tracks.map(|t| t.pct());
        if was_auto {
            // Back from Auto: the fan mode has to be set to Custom again too.
            self.apply(part::FANS)?;
        } else {
            for &g in &groups {
                if before[g.index()] != after[g.index()] {
                    self.send_fan_speed(g, after[g.index()])?;
                }
            }
        }
        Ok((was_auto || before != after).then(|| self.curve_status()))
    }

    /// Flip Eco; returns the new state and the limiter's note.
    ///
    /// # Errors
    /// As `set_eco`.
    pub fn toggle_eco(&mut self) -> Result<(bool, Option<String>)> {
        let on = !self.settings.eco;
        self.set_eco(on).map(|n| (on, n))
    }

    /// Start the active Balanced/Eco curve from current temperatures (start-up from settings).
    pub fn prime_mode_curve(&mut self) {
        if let Some(c) = self.active_curve().cloned() {
            self.prime(&c);
        }
    }

    /// Re-apply (or, when Eco is off, clean up) the OS limits: at start-up, after a crash,
    /// after sleep.
    ///
    /// # Errors
    /// `Error::Os` when Windows refuses the change.
    pub fn sync_limits(&mut self) -> Result<Option<String>> {
        self.limiter.set_eco(self.settings.eco && !self.settings.turbo, self.settings.eco_gpu_mhz)
    }

    /// Leave nothing unguarded on exit: no curve runs without the app, and neither does the guard of
    /// a Custom speed, so fans go back to the firmware's Auto and Eco's OS limits are removed.
    /// Settings keep the choice, so it returns at the next start.
    pub fn release_modes_on_exit(&mut self) {
        if self.guards_custom() {
            self.guard = FanGuard::Blind;
            let _ = self.apply(part::FANS);
        }
        if self.active_curve().is_none() {
            return;
        }
        if self.settings.eco {
            let _ = self.limiter.set_eco(false, self.settings.eco_gpu_mhz);
        }
        self.curve_fell_back_to_auto = true;
        let _ = self.apply(part::FANS | part::GPU);
    }

    /// The firmware's GPU mode value, for `--status`. Not the mode for the next start: on the
    /// PT515-51 it reads Discrete after every start, whichever mode is running (see
    /// `protocol::next_gpu_mode`).
    pub fn gpu_mode_setting(&self) -> Option<GpuMode> {
        if !self.caps.gpu_mode {
            return None;
        }
        query(&self.hw, Method::GetGamingMiscSetting, MiscSetting::GpuMode as u64, decode_misc)
            .ok()
            .and_then(GpuMode::from_u8)
    }

    /// Choose the GPU mode for the next start. Stored by the firmware itself, so it is not part
    /// of `Settings` and never re-applied. Always written, as PredatorSense's
    /// `Set_System_GPUMode` does: the value read back can't be trusted to skip the write.
    ///
    /// # Errors
    /// `Error::NotPresent` without a GPU mode switch, or a firmware or WMI failure (`Error::Hw`,
    /// `Error::Wmi`).
    pub fn set_gpu_mode(&mut self, m: GpuMode) -> Result<()> {
        if !self.caps.gpu_mode {
            return Err(Error::NotPresent("GPU mode switch"));
        }
        if m == GpuMode::Auto {
            if !self.caps.gpu_auto {
                return Err(Error::NotPresent("Automatic GPU mode"));
            }
            self.require_experimental("Automatic GPU mode")?;
        }
        match exec(&self.hw, Method::SetGamingMiscSetting, misc_input(MiscSetting::GpuMode, m as u8)) {
            Ok(_) | Err(Error::Hw(_, FirmwareError::Status(GPU_MODE_ACCEPTED))) => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// The Turbo button makes the firmware flip its turbo flag (misc 1) and GPU level (misc 5)
    /// by itself; it sends an event only in Launch Manager mode. Run on that event, or polled.
    /// Compare the flag with our state and complete or undo Turbo.
    ///
    /// # Errors
    /// `Error::Os` when Eco's limits can't be removed, or a firmware or WMI failure (`Error::Hw`,
    /// `Error::Wmi`); the settings are left as they were, so the next poll tries again.
    pub fn poll_turbo_button(&mut self) -> Result<TurboButton> {
        if !self.caps.turbo_flag {
            return Ok(TurboButton::Unchanged);
        }
        let on = byte(exec(&self.hw, Method::GetGamingMiscSetting, MiscSetting::Turbo as u64)?, 0) == 1;
        if on == self.settings.turbo {
            return Ok(TurboButton::Unchanged);
        }
        // Only the gate: a GPU write here would touch the flag the firmware just set, and both
        // paths below write the GPU level.
        if let (true, Some(read)) = (on, self.read_power) {
            let (on_ac, battery) = read();
            self.read_power_source(on_ac, battery);
        }
        // On every failure below the settings stay (or go back to) as they were, so the next
        // poll sees the press again and retries.
        if on && !self.power.allowed() {
            // Take the firmware's Turbo, then switch it off again (`set_turbo` only writes a
            // change). If that fails, Turbo goes back to off in the settings.
            self.settings.turbo = true;
            if let Err(e) = self.set_turbo(false) {
                self.settings.turbo = false;
                return Err(e);
            }
            return Ok(TurboButton::RefusedOnBattery);
        }
        // The button wins over Balanced and Eco. If Windows keeps Eco's limits, nothing changes.
        let released = on && self.release_eco()?;
        let saved = self.settings.clone();
        self.settings.turbo = on;
        if on {
            self.settings.eco = false;
            self.settings.balanced = false;
        }
        // The firmware already switched its flag and GPU level; add what it does not do: the
        // button LED, fans, and the user's own GPU level when leaving Turbo. Writes are skipped
        // for values the firmware already holds, so its flag is not touched.
        let r = self.follow_turbo(!on).and_then(|()| self.apply(part::TURBO | part::FANS | part::GPU));
        if let Err(e) = r {
            self.settings = saved;
            self.restore_eco(released);
            return Err(e);
        }
        // The PT515-51's controller keeps the fan level of the old state for its Auto curve until
        // CoolBoost is written, so send the value it already has.
        if self.caps.coolboost {
            let _ = exec(&self.hw, Method::ApgeSetFunction, coolboost_set_input(self.settings.coolboost));
        }
        Ok(if on { TurboButton::On } else { TurboButton::Off })
    }

    /// The Turbo button's event. Some firmware has switched Turbo by itself, which
    /// `poll_turbo_button` completes. The rest only reports the press (PH315-53): the app switches.
    /// The PT515-51 needs that only when its GPU level was Faster, which the press sets back to
    /// Normal. Its other events without a change (two quick presses, or none seen) mean nothing.
    ///
    /// # Errors
    /// As `poll_turbo_button` and `set_turbo`.
    pub fn turbo_key(&mut self) -> Result<TurboButton> {
        match self.poll_turbo_button()? {
            TurboButton::Unchanged if self.caps.model.has(Quirk::TurboKeyActs) && !self.lost_gpu_level() => {
                Ok(TurboButton::Unchanged)
            }
            TurboButton::Unchanged if self.caps.has_turbo() => match self.toggle_turbo() {
                Ok(true) => Ok(TurboButton::On),
                Ok(false) => Ok(TurboButton::Off),
                Err(Error::NeedsAc) => Ok(TurboButton::RefusedOnBattery),
                Err(e) => Err(e),
            },
            done => Ok(done),
        }
    }

    /// Outside Turbo, the firmware's GPU level is Normal although the app set Faster.
    fn lost_gpu_level(&self) -> bool {
        !self.settings.turbo
            && self.caps.gpu_oc
            && self.effective_gpu_oc() == GpuOc::Faster
            && query(&self.hw, Method::GetGamingMiscSetting, MiscSetting::GpuOc as u64, decode_misc)
                .is_ok_and(|v| v.trailing_zeros() >= 4)
    }

    /// The PH717-71's keyboard was slid open or shut: `apply` lowers GPU level Turbo while it is shut and
    /// raises it again.
    ///
    /// # Errors
    /// A firmware or WMI failure (`Error::Hw`, `Error::Wmi`).
    pub fn keyboard_slid(&self) -> Result<()> {
        if self.caps.model.has(Quirk::SlidingKeyboard) && self.effective_gpu_oc() == GpuOc::Turbo {
            self.apply(part::GPU)?;
        }
        Ok(())
    }

    /// Launch Manager mode on or off. While it is on, the Turbo button sends an `APGeEvent`.
    ///
    /// # Errors
    /// A firmware or WMI failure (`Error::Hw`, `Error::Wmi`), e.g. on models without `APGeAction`.
    pub fn set_turbo_events(&self, on: bool) -> Result<()> {
        exec(&self.hw, Method::ApgeSetFunction, if on { LAUNCH_MANAGER_ON } else { LAUNCH_MANAGER_OFF }).map(drop)
    }

    /// Flip Turbo; returns the new state.
    ///
    /// # Errors
    /// As `set_turbo`.
    pub fn toggle_turbo(&mut self) -> Result<bool> {
        let on = !self.settings.turbo;
        self.set_turbo(on).map(|()| on)
    }

    // Simple settings: check support, change, apply, roll back on failure.

    /// CoolBoost on or off.
    ///
    /// # Errors
    /// `Error::NotPresent` without CoolBoost, or a firmware or WMI failure (`Error::Hw`,
    /// `Error::Wmi`); the settings are left as they were.
    pub fn set_coolboost(&mut self, on: bool) -> Result<()> {
        if !self.caps.coolboost {
            return Err(Error::NotPresent("CoolBoost"));
        }
        self.update(part::COOLBOOST, |s| s.coolboost = on)
    }

    /// LCD overdrive on or off.
    ///
    /// # Errors
    /// `Error::NotPresent` without LCD overdrive, or a firmware or WMI failure (`Error::Hw`,
    /// `Error::Wmi`); the settings are left as they were.
    pub fn set_lcd_overdrive(&mut self, on: bool) -> Result<()> {
        if !self.caps.lcd_overdrive {
            return Err(Error::NotPresent("LCD overdrive"));
        }
        self.update(part::LCD_OVERDRIVE, |s| s.lcd_overdrive = on)
    }

    /// Win key enabled (`true`) or locked.
    ///
    /// # Errors
    /// `Error::NotPresent` without the Win key lock, or a firmware or WMI failure (`Error::Hw`,
    /// `Error::Wmi`); the settings are left as they were.
    pub fn set_win_key(&mut self, on: bool) -> Result<()> {
        if !self.caps.win_key {
            return Err(Error::NotPresent("Win key lock"));
        }
        self.update(part::WIN_KEY, |s| s.win_key = on)
    }

    /// Boot animation and sound on or off.
    ///
    /// # Errors
    /// `Error::NotPresent` without the boot animation setting, or a firmware or WMI failure
    /// (`Error::Hw`, `Error::Wmi`); the settings are left as they were.
    pub fn set_boot_animation(&mut self, on: bool) -> Result<()> {
        if !self.caps.boot_animation {
            return Err(Error::NotPresent("Boot animation"));
        }
        self.update(part::BOOT_ANIMATION, |s| s.boot_animation = on)
    }

    /// `secs` must be one of `KB_TIMEOUTS`.
    ///
    /// # Errors
    /// `Error::Range` for any other value, `Error::NotPresent` without the setting, or a firmware
    /// or WMI failure (`Error::Hw`, `Error::Wmi`); the settings are left as they were.
    pub fn set_kb_timeout(&mut self, secs: u8) -> Result<()> {
        if !self.caps.kb_timeouts().contains(&secs) {
            return Err(Error::Range("backlight timeout"));
        }
        if !self.caps.kb_timeout {
            return Err(Error::NotPresent("Backlight timeout"));
        }
        if self.caps.kb_timeout_ec {
            self.require_experimental("The backlight timeout on this model")?;
        }
        self.update(part::KB_TIMEOUT, |s| s.kb_timeout = secs)
    }

    /// `floor` must be one of `USB_CHARGE_FLOORS` (0 = off).
    ///
    /// # Errors
    /// `Error::Range` for any other value, `Error::NotPresent` without the setting, or a firmware
    /// or WMI failure (`Error::Hw`, `Error::Wmi`); the settings are left as they were.
    pub fn set_usb_charge(&mut self, floor: u8) -> Result<()> {
        if !USB_CHARGE_FLOORS.contains(&floor) {
            return Err(Error::Range("USB charging floor"));
        }
        if !self.caps.usb_charge {
            return Err(Error::NotPresent("Power-off USB charging"));
        }
        self.update(part::USB_CHARGE, |s| s.usb_charge = floor)
    }

    /// Keyboard lighting effect; with Static the zone colors are sent again too.
    ///
    /// # Errors
    /// `Error::NotPresent` without keyboard lighting, `Error::Range` for a speed or brightness
    /// above the maximum, or a firmware or WMI failure (`Error::Hw`, `Error::Wmi`); the settings
    /// are left as they were.
    pub fn set_kb(&mut self, kb: KbBacklight) -> Result<()> {
        if !self.caps.kb_effects {
            return Err(Error::NotPresent("keyboard lighting"));
        }
        if kb.speed > KB_MAX_SPEED {
            return Err(Error::Range("lighting speed"));
        }
        if kb.brightness > KB_MAX_BRIGHTNESS {
            return Err(Error::Range("brightness"));
        }
        if !self.caps.effects().contains(&kb.effect) {
            return Err(Error::NotPresent("This lighting effect"));
        }
        if self.caps.kb_experimental() {
            self.require_experimental("Keyboard lighting")?;
        }
        self.update(part::KB_LIGHTING, |s| {
            s.kb = kb;
            s.restore_kb_lighting = true;
        })
    }

    /// Color of zone `z` (0-based). Sent only while the effect is Static; otherwise stored
    /// for when it is.
    ///
    /// # Errors
    /// `Error::NotPresent` for a zone the keyboard doesn't have, or a firmware or WMI failure
    /// (`Error::Hw`, `Error::Wmi`); the zone keeps its old color.
    pub fn set_zone_color(&mut self, z: usize, c: Rgb) -> Result<()> {
        if !self.caps.has_zone(z) {
            return Err(Error::NotPresent("keyboard zone"));
        }
        if self.caps.kb_experimental() {
            self.require_experimental("Keyboard lighting")?;
        }
        let old = self.settings.zones[z];
        self.settings.zones[z] = c;
        if self.settings.kb.effect == KbEffect::Static && old != c {
            // Later layouts also switch a zone on or off with its colour.
            let sent =
                if self.caps.kb_layout == KbLayout::Predator3 { self.send_zone(z) } else { self.send_kb_lighting() };
            sent.inspect_err(|_| self.settings.zones[z] = old)?;
        }
        self.settings.restore_kb_lighting = true;
        Ok(())
    }

    /// Put the saved settings back on the hardware (start-up, after sleep). Firmware-owned
    /// settings are skipped (see `sync_firmware_owned`), and so is any lighting until the user has
    /// set it in the app. One part failing doesn't keep the others from being restored.
    ///
    /// # Errors
    /// As `apply`: the first failure.
    pub fn restore(&mut self) -> Result<()> {
        if self.caps.fan_slots != 0 {
            // The AN515-58's controller ignores fan modes, operating modes and keyboard lighting after
            // a cold start until something reads a sensor.
            let _ = self.hw.call(Method::GetGamingSysInfo, Sensor::CpuTemp.input());
        }
        let mode = self.restore_op_mode();
        let parts = if self.settings.restore_kb_lighting { part::RESTORE } else { part::RESTORE & !part::KB_LIGHTING };
        let settings = self.apply(parts);
        let mut extras = Ok(());
        if self.settings.experimental {
            let s = self.settings.clone();
            if let Some(on) = s.fn_lock.filter(|_| self.caps.fn_lock) {
                extras = extras.and(self.set_fn_lock(on));
            }
            if s.restore_logo && self.caps.logo {
                extras = extras.and(self.set_logo(s.logo_effect, s.logo_color));
            }
            if s.restore_light_bar && !self.caps.light_bars.is_empty() {
                extras = extras.and(self.set_light_bar(s.light_bar_effect, s.light_bar_color));
            }
        }
        mode.and(settings).and(extras)
    }

    /// React to a power change. Returns a user-facing note when overclocking was paused/resumed.
    /// Turbo is switched off for good (the user turns it on again); the GPU level comes back.
    /// If the firmware refuses, the power state is not taken, so the next call retries.
    ///
    /// # Errors
    /// A firmware or WMI failure (`Error::Hw`, `Error::Wmi`); the power change is then not taken.
    pub fn on_power(&mut self, on_ac: bool, battery: Option<u8>) -> Result<Option<&'static str>> {
        let saved = (self.power, self.settings.turbo);
        self.note_power_source(on_ac);
        if !self.power.update(self.on_ac, battery) {
            return Ok(None);
        }
        let r = self.apply_power_change();
        if r.is_err() {
            (self.power, self.settings.turbo) = saved;
        }
        r
    }

    /// The writes for a power change `on_power` just took.
    fn apply_power_change(&mut self) -> Result<Option<&'static str>> {
        if self.power.allowed() {
            self.apply(part::GPU)?;
            return Ok(Some("Overclocking resumed"));
        }
        let was_turbo = self.settings.turbo;
        self.settings.turbo = false;
        self.follow_turbo(was_turbo)?;
        self.apply(if was_turbo { part::TURBO | part::FANS | part::GPU } else { part::GPU })?;
        Ok(Some(if was_turbo {
            "Turbo stopped: on battery or low battery"
        } else {
            "Overclocking paused: on battery or low battery"
        }))
    }

    /// Current value of every detected sensor (`None` = read failed).
    pub fn read_sensors(&self) -> Vec<(Sensor, Option<u16>)> {
        self.caps
            .sensors
            .iter()
            .map(|&s| (s, query(&self.hw, Method::GetGamingSysInfo, s.input(), decode_sensor).ok()))
            .collect()
    }

    /// Duty cycle (%) of a fan sensor, if the firmware reports it.
    pub fn read_fan_duty(&self, s: Sensor) -> Option<u8> {
        if !self.caps.fan_duty.contains(&s) {
            return None;
        }
        let input = s.duty_input()?;
        query(&self.hw, Method::GetGamingSysInfo, input, decode_duty).ok().flatten()
    }

    /// Take the `part::FIRMWARE_OWNED` settings from the firmware (read-only); a failed read keeps
    /// the current value. Returns whether anything changed.
    pub fn sync_firmware_owned(&mut self) -> bool {
        let mut s = self.settings.clone();
        self.read_firmware_owned(&mut s);
        let changed = s != self.settings;
        self.settings = s;
        changed
    }

    /// Overwrite the firmware-owned fields of `s` with what the firmware reports; fields whose
    /// read fails are left alone.
    fn read_firmware_owned(&self, s: &mut Settings) {
        let hw = &self.hw;
        if self.caps.lcd_overdrive {
            if let Ok(on) = query(hw, Method::GetGamingProfile, PROFILE_GET, decode_lcd_overdrive) {
                s.lcd_overdrive = on;
            }
        }
        if self.caps.boot_animation {
            if let Ok(v) = query(hw, Method::GetGamingMiscSetting, MiscSetting::BootAnimation as u64, decode_misc) {
                s.boot_animation = self.caps.boot_shown(v).unwrap_or(s.boot_animation);
            }
        }
        if self.caps.usb_charge {
            if let Ok(floor) = query(hw, Method::ApgeGetFunction, USB_CHARGE_GET, decode_usb_charge) {
                s.usb_charge = floor;
            }
        }
    }

    /// Build settings from what the firmware reports (read-only). Used when there is no config.
    pub fn read_state(&self) -> Settings {
        let hw = &self.hw;
        let mut s = Settings::default();
        // The firmware turbo flag is what the Turbo button flips; the LED is only a fallback.
        let turbo = if self.caps.turbo_flag {
            query(hw, Method::GetGamingMiscSetting, MiscSetting::Turbo as u64, decode_misc).ok() == Some(1)
        } else {
            self.caps.turbo_led && query(hw, Method::GetGamingLed, TURBO_LED_ID, decode_turbo_led).ok() == Some(true)
        };
        for g in FanGroup::ALL {
            // The first fan of the group that answers stands for the group.
            let mode = self.caps.group_slots(g).find_map(|slot| {
                query(hw, Method::GetGamingFanBehavior, 1 << slot, |o| decode_fan_mode(slot, o)).ok().flatten()
            });
            if let Some(m) = mode {
                // Under Turbo the fans read Max; the user's own choice is unknown, so assume Auto.
                s.fan_mode[g.index()] = if turbo && m == FanMode::Max { FanMode::Auto } else { m };
            }
        }
        s.turbo = turbo;
        // GetGamingMiscSetting(5) payload is 0x2L with L = level (seen: 0x20 Normal, 0x22 Turbo).
        // Under Turbo the user's own level is unknown, so keep Normal.
        if self.caps.gpu_oc && !turbo {
            s.gpu_oc = query(hw, Method::GetGamingMiscSetting, MiscSetting::GpuOc as u64, decode_misc)
                .ok()
                .and_then(|v| GpuOc::from_u8(v & 0x0F))
                .unwrap_or(GpuOc::Normal)
                .min(GpuOc::Faster);
        }
        self.read_firmware_owned(&mut s);
        if self.caps.coolboost {
            s.coolboost = query(hw, Method::ApgeGetFunction, COOLBOOST_GET, decode_coolboost).ok() == Some(true);
        }
        if self.caps.win_key {
            // Unknown reads as working keys, so the window never shows them locked by mistake.
            s.win_key = self.caps.model.has(Quirk::WinKeyReadsLocked)
                || query(hw, Method::GetGamingProfile, PROFILE_GET, decode_win_key).ok() != Some(false);
        }
        if self.caps.kb_timeout_ec {
            if let Some((_, secs)) = self.ec_hid.as_ref().and_then(EcHid::backlight) {
                s.kb_timeout = u8::try_from(secs).unwrap_or(u8::MAX);
            }
        } else if self.caps.kb_timeout {
            let input = kb_timeout_get_input(self.caps.kb_timeout_selector);
            if let Ok((_, secs)) = query(hw, Method::ApgeGetFunction, input, decode_kb_timeout) {
                s.kb_timeout = secs;
            }
        }
        for (z, zone) in s.zones.iter_mut().enumerate().filter(|(z, _)| self.caps.has_zone(*z)) {
            if let Ok(c) = query(hw, Method::GetGamingRgbKb, 1 << z, decode_rgb) {
                // The firmware holds the corrected colour.
                let red = (u16::from(c.r) * 100).div_ceil(self.red_percent());
                *zone = Rgb { r: u8::try_from(red).unwrap_or(u8::MAX), ..c };
            }
        }
        // Later firmware reports the effect (not the PT515-51). Either way, leave the lighting alone
        // until the user sets it.
        if self.caps.kb_effects && self.caps.kb_layout != KbLayout::Predator3 {
            let record = hw.get_bytes(Method::GetGamingKbBacklight, 1).ok().and_then(|r| decode_kb_backlight(&r));
            s.kb = record.filter(|kb| self.caps.effects().contains(&kb.effect)).unwrap_or(s.kb);
        }
        s.restore_kb_lighting = false;
        s
    }
}

#[cfg(test)]
pub mod mock {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Test backend: records calls; answers from `replies` (default: success with payload 0).
    /// Writes of the settings the controller reads back are reflected in `replies`, like the
    /// firmware would.
    #[derive(Default)]
    pub struct Mock {
        /// Every integer call, in order (`call_bytes` appears as its payload length).
        pub calls: RefCell<Vec<(Method, u64)>>,
        /// Payloads of `call_bytes`.
        pub byte_calls: RefCell<Vec<Vec<u8>>>,
        /// Raw output per `(method, input)`.
        pub replies: RefCell<HashMap<(Method, u64), u64>>,
        /// Make every call of this method answer with this raw output (a failing status).
        pub fail: RefCell<Option<(Method, u64)>>,
        /// Every call fails with a WMI error and is not recorded.
        pub wmi_down: RefCell<bool>,
        /// Every `call_args`, in order.
        pub args_calls: RefCell<Vec<(Method, Vec<Arg>)>>,
        /// Outputs per `call_args` method (any arguments); unmocked methods fail like a
        /// missing WMI class.
        pub args_replies: RefCell<HashMap<Method, Vec<Vec<u64>>>>,
        /// `smbios()` data; `None` fails like a missing table.
        pub smbios: RefCell<Option<Vec<u8>>>,
        /// `get_bytes` outputs per `(method, input)`; unmocked ones fail.
        pub byte_replies: RefCell<HashMap<(Method, u64), Vec<u8>>>,
    }

    impl Mock {
        /// Replies captured from the read-only probe of a PT515-51.
        #[must_use]
        pub fn pt515() -> Mock {
            let m = Mock::default();
            let r = [
                // Fans in slots 0, 3 and 4, all on Auto.
                ((Method::GetGamingFanBehavior, 0x1), 0x100),
                ((Method::GetGamingFanBehavior, 0x2), 0x0),
                ((Method::GetGamingFanBehavior, 0x4), 0x0),
                ((Method::GetGamingFanBehavior, 0x8), 0x4000),
                ((Method::GetGamingFanBehavior, 0x10), 0x1_0000),
                ((Method::GetGamingFanBehavior, 0x20), 0x2),
                ((Method::GetGamingFanBehavior, 0x40), 0x2),
                ((Method::GetGamingFanBehavior, 0x80), 0x2),
                // CPU 77 °C, CPU fan 2960 RPM, system 62 °C, GPU fan 4274 RPM, fan 3 4062 RPM,
                // GPU 59 °C.
                ((Method::GetGamingSysInfo, 0x101), 0x4D00),
                ((Method::GetGamingSysInfo, 0x201), 0xB_9000),
                ((Method::GetGamingSysInfo, 0x301), 0x3E00),
                ((Method::GetGamingSysInfo, 0x601), 0x10_B200),
                ((Method::GetGamingSysInfo, 0x901), 0xF_DE00),
                ((Method::GetGamingSysInfo, 0xA01), 0x3B00),
                // Zones 1-3 Acer cyan, no zone 4.
                ((Method::GetGamingRgbKb, 0x1), 0xC7AE_0000),
                ((Method::GetGamingRgbKb, 0x2), 0xC7AE_0000),
                ((Method::GetGamingRgbKb, 0x4), 0xC7AE_0000),
                ((Method::GetGamingRgbKb, 0x8), 0x1),
                // Turbo LED and flag off, GPU Normal (0x20), boot animation off, Discrete mode.
                ((Method::GetGamingLed, 0x1), 0x0),
                ((Method::GetGamingMiscSetting, 0x1), 0x0),
                ((Method::GetGamingMiscSetting, 0x5), 0x2000),
                ((Method::GetGamingMiscSetting, 0x6), 0x0),
                ((Method::GetGamingMiscSetting, 0x2), 0x200),
                // CoolBoost off.
                ((Method::ApgeGetFunction, 0x207), 0x1_0000),
                // Read while the Win key was locked (LCD overdrive on).
                ((Method::GetGamingProfile, 0x0), 0x0001_0000_0000_0100),
                // Keyboard backlight: brightness 100, off after 120 s.
                ((Method::ApgeGetFunction, 0x8_8401), 0x7864_0008_0000),
                // Power-off USB charging on, until 30 %.
                ((Method::ApgeGetFunction, 0x204), 0x1E_0F00),
                // Fan duty: CPU 38 %, GPU 19 %, fan 3 18 %.
                ((Method::GetGamingSysInfo, 0xC01), 0x2600),
                ((Method::GetGamingSysInfo, 0x1001), 0x1300),
                ((Method::GetGamingSysInfo, 0x1101), 0x1200),
                // From its detect report: no operating modes (misc 10/11 invalid), no logo, no
                // light bar, APGe function 7 offers only CoolBoost, no Dust Defender.
                ((Method::GetGamingMiscSetting, 0x9), 0x2),
                ((Method::GetGamingMiscSetting, 0xA), 0x2),
                ((Method::GetGamingMiscSetting, 0xB), 0x2),
                ((Method::GetGamingLedBehavior, 0x1), 0x1),
                ((Method::GetGamingLed, 0x10), 0x1),
                ((Method::ApgeGetFunction, 0x7), 0x1_0000),
                ((Method::ApgeGetFunction, 0x107), 0x0),
            ];
            m.replies.borrow_mut().extend(r);
            // SMBIOS 0xAC as read from the laptop: gaming interface 2.68, keyboard area 3 zones.
            *m.smbios.borrow_mut() = Some(vec![0xAC, 9, 0, 0, 2, 68, 0x08, 3, 0, 0, 0]);
            m
        }

        /// The calls recorded so far; clears the record.
        pub fn take(&self) -> Vec<(Method, u64)> {
            std::mem::take(&mut self.calls.borrow_mut())
        }

        /// Like `take`, keeping only the Set* calls.
        pub fn sets(&self) -> Vec<(Method, u64)> {
            self.take().into_iter().filter(|(m, _)| m.name().starts_with("Set")).collect()
        }
    }

    impl Backend for Mock {
        fn call(&self, m: Method, input: u64) -> Result<u64> {
            if *self.wmi_down.borrow() {
                return Err(Error::Wmi("0x80041003".into()));
            }
            self.calls.borrow_mut().push((m, input));
            if let Some((fm, out)) = *self.fail.borrow() {
                if fm == m {
                    return Ok(out);
                }
            }
            // Remember writes so later reads see them, like the firmware: misc settings,
            // CoolBoost, the profile word, USB charging, backlight timeout, Turbo LED.
            if m == Method::SetGamingMiscSetting {
                self.replies.borrow_mut().insert((Method::GetGamingMiscSetting, input & 0xFF), input & 0xFF00);
            }
            if m == Method::ApgeSetFunction && input & 0xFF == 7 {
                self.replies.borrow_mut().insert((Method::ApgeGetFunction, 0x207), 0x1_0000 | ((input >> 16) & 1) << 8);
            }
            if m == Method::SetGamingProfile {
                // Byte 0 bit n selects byte n + 2.
                let mut r = self.replies.borrow_mut();
                let mut cur = *r.get(&(Method::GetGamingProfile, 0)).unwrap_or(&0);
                for bit in 0..6 {
                    if input & (1 << bit) != 0 {
                        let mask = 0xFFu64 << ((bit + 2) * 8);
                        cur = (cur & !mask) | (input & mask);
                    }
                }
                r.insert((Method::GetGamingProfile, 0), cur);
            }
            if m == Method::ApgeSetFunction && input & 0xFF == 0x04 {
                self.replies.borrow_mut().insert((Method::ApgeGetFunction, 0x204), input & 0xFF_FF00);
            }
            if m == Method::ApgeSetFunction && input & 0xF_FFFF == 0x8_8402 {
                self.replies
                    .borrow_mut()
                    .insert((Method::ApgeGetFunction, 0x8_8401), (input & 0xFFFF_0000_0000) | 0x8_0000);
            }
            if m == Method::SetGamingLed {
                self.replies.borrow_mut().insert((Method::GetGamingLed, input & 0xFFFF), ((input >> 16) & 3) << 8);
            }
            Ok(*self.replies.borrow().get(&(m, input)).unwrap_or(&0))
        }

        fn call_bytes(&self, m: Method, input: &[u8]) -> Result<u64> {
            self.byte_calls.borrow_mut().push(input.to_vec());
            self.call(m, input.len() as u64)
        }

        fn get_bytes(&self, m: Method, input: u64) -> Result<Vec<u8>> {
            if *self.wmi_down.borrow() {
                return Err(Error::Wmi("0x80041003".into()));
            }
            self.calls.borrow_mut().push((m, input));
            self.byte_replies.borrow().get(&(m, input)).cloned().ok_or_else(|| Error::Wmi("not mocked".into()))
        }

        fn call_args(&self, m: Method, args: &[Arg]) -> Result<Vec<Vec<u64>>> {
            if *self.wmi_down.borrow() {
                return Err(Error::Wmi("0x80041003".into()));
            }
            self.args_calls.borrow_mut().push((m, args.to_vec()));
            if let (Method::SetBatteryHealthControl, Some(Arg::Int(on))) = (m, args.get(2)) {
                if let Some([_, _, status]) = self
                    .args_replies
                    .borrow_mut()
                    .get_mut(&Method::GetBatteryHealthControlStatus)
                    .map(Vec::as_mut_slice)
                {
                    status[0] = *on;
                }
            }
            self.args_replies.borrow().get(&m).cloned().ok_or_else(|| Error::Wmi(format!("{} not found", m.class())))
        }

        fn smbios(&self) -> Result<Vec<u8>> {
            if *self.wmi_down.borrow() {
                return Err(Error::Wmi("0x80041003".into()));
            }
            self.smbios.borrow().clone().ok_or_else(|| Error::Wmi("no SMBIOS tables".into()))
        }
    }
}

#[cfg(test)]
mod model_tests;

#[cfg(test)]
mod tests {
    use super::mock::Mock;
    use super::*;
    use crate::models::{self, GENERIC};
    use Method::*;

    /// The laptop `Mock::pt515` was captured on.
    fn pt515() -> &'static Model {
        models::find("Predator PT515-51", false)
    }

    fn ctl() -> Controller<Mock> {
        let hw = Mock::pt515();
        let caps = Capabilities::detect(&hw, pt515());
        hw.take();
        Controller::new(hw, caps, Settings::default())
    }

    const ALL_AUTO: u64 = 0x19 | (0b01_01_00_00_01 << 16);
    const ALL_MAX: u64 = 0x19 | (0b10_10_00_00_10 << 16);

    /// A controller over `hw` (detected), with Experimental features `experimental`.
    fn ctl_on(hw: Mock, experimental: bool) -> Controller<Mock> {
        let caps = Capabilities::detect(&hw, pt515());
        hw.take();
        hw.args_calls.borrow_mut().clear();
        let settings = Settings { experimental, ..Settings::default() };
        let mut c = Controller::new(hw, caps, settings);
        c.refresh_firmware_state();
        c.hw.take();
        c
    }

    /// A Compal/Quanta-style laptop: misc 11 holds the mode (Balanced), misc 10 offers Quiet,
    /// Balanced, Performance, Turbo and Eco, the logo answers, the charge limit is supported (off),
    /// interface 2.94.
    fn modes_laptop() -> Mock {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([
            ((GetGamingMiscSetting, 0xB), 0x100),
            ((GetGamingMiscSetting, 0xA), 0x7300),
            ((GetGamingLedBehavior, 0x1), 0x0),
        ]);
        hw.args_replies.borrow_mut().insert(GetBatteryHealthControlStatus, vec![vec![3], vec![0, 0], vec![0; 5]]);
        hw.args_replies.borrow_mut().insert(SetBatteryHealthControl, vec![vec![0], vec![0]]);
        *hw.smbios.borrow_mut() = Some(vec![0xAC, 9, 0, 0, 2, 94, 0x08, 4, 0, 0, 0]);
        hw
    }

    #[test]
    fn pt515_has_none_of_the_newer_features() {
        let c = ctl();
        assert_eq!((c.caps.op_modes.len(), c.caps.op_transport), (0, None));
        assert!(!c.caps.battery_limit && !c.caps.logo && c.caps.light_bars.is_empty() && !c.caps.dust_defender);
        assert!(!c.caps.adaptive_charging && c.adaptive.is_none());
        assert!(!c.caps.gpu_auto);
        // Its CoolBoost and Turbo LED stay (interface 2.68 < 2.86).
        assert!(c.caps.coolboost && c.caps.turbo_led);
        assert_eq!(c.caps.smbios.version, Some((2, 68)));
    }

    #[test]
    fn misc_operating_modes_are_detected_and_need_experimental() {
        use OpMode::{Balanced, Eco, Performance, Quiet, Turbo};
        let mut c = ctl_on(modes_laptop(), false);
        assert_eq!(c.caps.op_transport, Some(OpTransport::Misc));
        assert_eq!(c.caps.op_modes, [Quiet, Balanced, Performance, Turbo, Eco]);
        assert_eq!(c.op_mode, Some(Balanced));
        // Interface 2.94: the Turbo LED's byte-array setter is left alone.
        assert!(!c.caps.turbo_led);
        assert_eq!(c.set_op_mode(Turbo), Err(Error::Experimental("Switching operating modes")));
        assert_eq!(c.hw.sets(), []);

        let mut c = ctl_on(modes_laptop(), true);
        c.set_op_mode(Turbo).unwrap();
        assert_eq!(c.hw.sets(), [(SetGamingMiscSetting, 0x50B)]);
        assert_eq!(c.op_mode, Some(Turbo));
        assert_eq!(c.set_op_mode(OpMode::CoolBoost), Err(Error::NotPresent("This operating mode")));
        // The mode key goes to the next mode for the power source.
        assert_eq!(c.mode_key(), Ok(Quiet));
        c.read_power_source(false, Some(80));
        assert_eq!(c.mode_key(), Ok(Balanced));
        assert_eq!(c.mode_key(), Ok(Eco));
        // Turbo to Quiet goes through Balanced, and leaving Quiet sends the user's fan modes.
        assert_eq!(c.hw.sets().len(), 5);
    }

    #[test]
    fn misc_modes_without_a_mask_offer_the_compal_set() {
        let hw = modes_laptop();
        hw.replies.borrow_mut().insert((GetGamingMiscSetting, 0xA), 0x1);
        let c = ctl_on(hw, true);
        assert_eq!(c.caps.op_modes, [OpMode::Quiet, OpMode::Balanced, OpMode::Performance]);
    }

    #[test]
    fn apge_operating_modes_replace_the_coolboost_switch() {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([((ApgeGetFunction, 0x7), 0x0E_0000), ((ApgeGetFunction, 0x207), 0x300)]);
        *hw.smbios.borrow_mut() = Some(vec![0xAC, 6, 0, 0, 2, 80, 0, 0]);
        let mut c = ctl_on(hw, true);
        assert_eq!(c.caps.op_transport, Some(OpTransport::Apge));
        assert_eq!(c.caps.op_modes, [OpMode::Balanced, OpMode::Quiet, OpMode::Performance, OpMode::Turbo]);
        assert!(!c.caps.coolboost);
        assert_eq!(c.op_mode, Some(OpMode::Performance));
        c.set_op_mode(OpMode::Quiet).unwrap();
        assert_eq!(c.hw.sets(), [(ApgeSetFunction, 0x2_0007)]);
    }

    #[test]
    fn battery_limit_is_experimental_and_checks_the_firmware_answer() {
        let mut c = ctl_on(modes_laptop(), false);
        assert!(c.caps.battery_limit && !c.battery_limit_on);
        assert_eq!(c.set_battery_limit(true), Err(Error::Experimental("The battery charge limit")));
        let mut c = ctl_on(modes_laptop(), true);
        c.set_battery_limit(true).unwrap();
        assert!(c.battery_limit_on);
        let sent = (SetBatteryHealthControl, battery_limit_args(true).to_vec());
        assert!(c.hw.args_calls.borrow().contains(&sent));
        // A non-zero uReturn is a refusal, and the state is kept.
        c.hw.args_replies.borrow_mut().insert(SetBatteryHealthControl, vec![vec![1], vec![0]]);
        assert!(matches!(c.set_battery_limit(false), Err(Error::Hw(SetBatteryHealthControl, _))));
        assert!(c.battery_limit_on);
        // Not while a calibration runs, which it would end.
        let calibrating = vec![vec![3], vec![0, 0], vec![1, 1, 0, 0, 0]];
        c.hw.args_replies.borrow_mut().insert(GetBatteryHealthControlStatus, calibrating);
        c.hw.args_calls.borrow_mut().clear();
        assert!(matches!(c.set_battery_limit(false), Err(Error::NotPresent(_))));
        assert!(c.hw.args_calls.borrow().iter().all(|(m, _)| *m != SetBatteryHealthControl));
        assert!(c.battery_calibrating);
        // The PT515-51 doesn't have it.
        assert_eq!(ctl().set_battery_limit(true), Err(Error::NotPresent("Battery charge limit")));
    }

    #[test]
    fn logo_is_experimental_and_kept_in_settings() {
        let red = Rgb::new(255, 0, 0);
        let mut c = ctl_on(modes_laptop(), false);
        assert!(c.caps.logo);
        assert_eq!(c.set_logo(LogoEffect::Neon, red), Err(Error::Experimental("Logo lighting")));
        let mut c = ctl_on(modes_laptop(), true);
        c.set_logo(LogoEffect::Neon, red).unwrap();
        assert_eq!(
            c.hw.sets(),
            [(SetGamingLedColor, logo_color_input(red, LogoEffect::Neon)), (SetGamingLedBehavior, 0x4_0001)]
        );
        assert_eq!((c.settings.logo_effect, c.settings.logo_color), (LogoEffect::Neon, red));
        assert_eq!(ctl().set_logo(LogoEffect::Static, red), Err(Error::NotPresent("Logo lighting")));
    }

    /// A 2.91 laptop with an EC light bar: front bar with two zones (fields `01 01`), the rest
    /// absent.
    fn light_bar_laptop() -> Mock {
        let hw = Mock::pt515();
        *hw.smbios.borrow_mut() = Some(vec![0xAC, 12, 0, 0, 2, 91, 0x08, 4, 0, 0x17, 1, 0, 0, 0]);
        let layout = vec![0, 0, 0, 0, 0, 0xF5, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0];
        hw.byte_replies.borrow_mut().insert((GetGamingLed, LIGHT_BAR_ID), layout);
        hw
    }

    #[test]
    fn light_bar_static_and_effects_follow_acer() {
        let red = Rgb::new(255, 0, 0);
        let mut c = ctl_on(light_bar_laptop(), false);
        let front = LightBar { id: 1, zones: 2 };
        assert_eq!(c.caps.light_bars, [front]);
        assert_eq!(c.set_light_bar(LightBarEffect::Static, red), Err(Error::Experimental("Light bar lighting")));
        assert_eq!(c.hw.sets(), []);

        let mut c = ctl_on(light_bar_laptop(), true);
        c.set_light_bar(LightBarEffect::Static, red).unwrap();
        assert_eq!(
            c.hw.sets(),
            [
                (SetGamingLed, 16),
                (SetGamingKbBacklight, 16),
                (SetGamingRgbKb, light_bar_color_input(front, 1, red)),
                (SetGamingRgbKb, light_bar_color_input(front, 2, red)),
            ]
        );
        let bytes = c.hw.byte_calls.borrow_mut().drain(..).collect::<Vec<_>>();
        assert_eq!(bytes[0], light_bar_switch(front, true, true));
        assert_eq!(bytes[1], light_bar_record(0, 0, 100, Rgb::new(0, 0, 0)));
        assert_eq!((c.settings.light_bar_effect, c.settings.light_bar_color), (LightBarEffect::Static, red));

        // Off: zones switched off, brightness 0, black zones.
        c.set_light_bar(LightBarEffect::Off, red).unwrap();
        let bytes = c.hw.byte_calls.borrow_mut().drain(..).collect::<Vec<_>>();
        assert_eq!(bytes[0], light_bar_switch(front, false, true));
        assert_eq!(bytes[1][2], 0);
        assert!(c.hw.sets().iter().filter(|(m, _)| *m == SetGamingRgbKb).all(|(_, v)| v & 0xFFFF_FF00 == 0));

        // An effect is one record; Neon takes no colour.
        c.set_light_bar(LightBarEffect::Neon, red).unwrap();
        assert_eq!(c.hw.sets(), [(SetGamingKbBacklight, 16)]);
        assert_eq!(c.hw.byte_calls.borrow()[0], light_bar_record(2, LIGHT_BAR_SPEED, 100, Rgb::new(0, 0, 0)));

        // Below 2.86 the constant on write is used.
        let hw = light_bar_laptop();
        *hw.smbios.borrow_mut() = Some(vec![0xAC, 12, 0, 0, 2, 76, 0x08, 4, 0, 0x17, 1, 0, 0, 0]);
        hw.byte_replies
            .borrow_mut()
            .insert((GetGamingLed, LIGHT_BAR_ID), vec![0, 0, 0, 0, 0, 0xF5, 0xFF, 0xFF, 0xFF, 0, 0]);
        let mut c = ctl_on(hw, true);
        c.set_light_bar(LightBarEffect::Static, red).unwrap();
        assert_eq!(c.hw.sets()[0], (SetGamingLed, LIGHT_BAR_ON_LEGACY));
        assert_eq!(ctl().set_light_bar(LightBarEffect::Static, red), Err(Error::NotPresent("Light bar")));
    }

    #[test]
    fn dust_defender_is_experimental_and_reports_busy() {
        let hw = Mock::pt515();
        hw.replies
            .borrow_mut()
            .extend([((ApgeGetFunction, 0x107), 0x100_0000), ((ApgeGetFunction, 0x307), 0x100_0000)]);
        let c = ctl_on(hw, false);
        assert!(c.caps.dust_defender && c.dust_defender_running());
        assert_eq!(c.start_dust_defender(), Err(Error::Experimental("Dust Defender")));
        let mut c = c;
        c.settings.experimental = true;
        c.hw.take();
        c.start_dust_defender().unwrap();
        assert_eq!(c.hw.sets(), [(ApgeSetFunction, 0x107)]);
        *c.hw.fail.borrow_mut() = Some((ApgeSetFunction, 0xE5));
        assert_eq!(c.start_dust_defender(), Err(Error::Hw(ApgeSetFunction, FirmwareError::Status(0xE5))));
        assert!(!ctl().dust_defender_running());
    }

    #[test]
    fn adaptive_charging_is_read() {
        let hw = modes_laptop();
        hw.args_replies
            .borrow_mut()
            .insert(GetBatteryFunctionData, vec![vec![0, 0], vec![1], vec![23, 0], vec![6, 30]]);
        let c = ctl_on(hw, false);
        assert!(c.caps.adaptive_charging);
        assert_eq!(c.adaptive, Some(AdaptiveCharging { on: true, start: (23, 0), stop: (6, 30) }));
    }

    /// A 2025+ laptop: no WMI modes or backlight timeout, an EC HID interface at 0.6 with every
    /// mode, Balanced on, a backlight at 100 % / 30 s; `ac` adds the AC adapter's status.
    fn ec_hid_ctl(experimental: bool, ac: bool) -> (Controller<Mock>, std::rc::Rc<crate::hid::ec_hid::tests::FakeEc>) {
        use crate::hid::ec_hid::{self, tests::FakeEc};
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((ApgeGetFunction, 0x8_8401), 0x1);
        let fake = std::rc::Rc::new(FakeEc::v06());
        fake.answer(ec_hid::CMD_DEVICE, 2, &[2, 2, 1, 0, 100, 0, 30, 0]);
        fake.answer(ec_hid::CMD_DEVICE, 1, &[]);
        if ac {
            fake.answer(ec_hid::CMD_STATUS, ec_hid::STATUS_AC, &[ec_hid::STATUS_AC, 0, 1, 0]);
        }
        let mut c = ctl_on(hw, experimental);
        c.attach_ec_hid(EcHid::probe(Box::new(fake.clone())).unwrap());
        fake.sent.borrow_mut().clear();
        (c, fake)
    }

    #[test]
    fn ec_hid_modes_replace_wmi_ones_and_follow_the_power_source() {
        use OpMode::{Balanced, Eco, Performance, Quiet, Turbo};
        let (mut c, fake) = ec_hid_ctl(false, true);
        assert_eq!(c.caps.op_transport, Some(OpTransport::EcHid));
        assert_eq!(c.caps.op_modes, [Eco, Quiet, Balanced, Performance, Turbo]);
        assert_eq!(c.op_mode, Some(Balanced));
        assert_eq!(c.set_op_mode(Turbo), Err(Error::Experimental("Switching operating modes")));
        c.settings.experimental = true;
        c.set_op_mode(Turbo).unwrap();
        let sent = fake.sent.borrow().iter().find(|r| r[3] == 1 && r[5] == 1).cloned().unwrap();
        assert_eq!(sent[6], 0, "Turbo is wire 0");
        assert_eq!(c.op_mode, Some(Turbo));
        assert_eq!(c.hw.sets(), [], "nothing goes through WMI");

        // On battery only the quieter modes; the mode key goes between Balanced and Eco.
        let (mut c, _) = ec_hid_ctl(true, false);
        c.read_power_source(false, Some(80));
        assert_eq!(c.allowed_op_modes(), [Eco, Quiet, Balanced]);
        assert!(matches!(c.set_op_mode(Turbo), Err(Error::NotPresent(_))));
        assert_eq!(c.mode_key(), Ok(Eco));
    }

    #[test]
    fn ec_hid_backlight_timeout_is_experimental() {
        let (mut c, fake) = ec_hid_ctl(false, true);
        assert!(c.caps.kb_timeout && c.caps.kb_timeout_ec);
        assert_eq!(c.read_state().kb_timeout, 30);
        assert_eq!(c.set_kb_timeout(60), Err(Error::Experimental("The backlight timeout on this model")));
        // A restore without Experimental leaves it alone.
        c.settings.kb_timeout = 60;
        fake.sent.borrow_mut().clear();
        c.apply(part::KB_TIMEOUT).unwrap();
        assert!(fake.sent.borrow().is_empty());
        c.settings.experimental = true;
        c.set_kb_timeout(120).unwrap();
        let sent = fake.sent.borrow().iter().find(|r| r[3] == 0x0A && r[5] == 1).cloned().unwrap();
        assert_eq!(&sent[6..13], [2, 1, 0, 100, 0, 120, 0], "brightness kept, timeout 120 s");
    }

    #[test]
    fn automatic_gpu_mode_is_experimental_and_status_8_is_accepted() {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([((GetGamingMiscSetting, 2), 0x300), ((GetGamingMiscSetting, 9), 0x300)]);
        let mut c = ctl_on(hw, false);
        assert!(c.caps.gpu_mode && c.caps.gpu_auto && c.caps.gpu_modes_listed);
        assert_eq!(c.set_gpu_mode(GpuMode::Auto), Err(Error::Experimental("Automatic GPU mode")));
        c.settings.experimental = true;
        *c.hw.fail.borrow_mut() = Some((SetGamingMiscSetting, 0x08));
        assert_eq!(c.set_gpu_mode(GpuMode::Auto), Ok(()));
        *c.hw.fail.borrow_mut() = Some((SetGamingMiscSetting, 0x02));
        assert!(c.set_gpu_mode(GpuMode::Hybrid).is_err());
        // Without Auto in the firmware it isn't offered.
        assert_eq!(ctl().set_gpu_mode(GpuMode::Auto), Err(Error::NotPresent("Automatic GPU mode")));
    }

    #[test]
    fn other_models_get_the_plain_percentage() {
        // Also where the duty sensors answer, with 0 or the percentage last asked for.
        let hw = Mock::pt515();
        let caps = Capabilities::detect(&hw, &GENERIC);
        let mut c = Controller::new(hw, caps, Settings::default());
        assert_eq!(c.caps.fan_duty, []);
        c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
        c.hw.take();
        c.set_fan_pct(FanGroup::Cpu, 40).unwrap();
        let speeds: Vec<_> = c.hw.sets().into_iter().filter(|(m, _)| *m == SetGamingFanSpeed).collect();
        assert_eq!(speeds, [(SetGamingFanSpeed, fan_speed_direct_input(0, 40).unwrap())]);
    }

    #[test]
    fn detects_pt515_capabilities() {
        let c = ctl().caps;
        assert_eq!(c.fan_slots, 0b11001);
        assert_eq!(c.zones, 0b0111);
        assert!(
            c.turbo_led
                && c.turbo_flag
                && c.gpu_oc
                && c.lcd_overdrive
                && c.kb_effects
                && c.gpu_mode
                && c.coolboost
                && c.win_key
        );
        assert!(c.boot_animation && c.kb_timeout && c.usb_charge);
        assert_eq!(c.fan_duty, [Sensor::CpuFan, Sensor::GpuFan, Sensor::Fan3]);
        assert_eq!(c.sensors.len(), 6);
        assert!(c.has_group(FanGroup::Cpu) && c.has_group(FanGroup::Gpu));
        assert!(!c.has_zone(3) && !c.has_zone(99));
    }

    #[test]
    fn detect_is_read_only_and_survives_dead_wmi() {
        let hw = Mock::pt515();
        Capabilities::detect(&hw, pt515());
        assert!(hw.take().iter().all(|(m, _)| m.name().starts_with("Get")));
        *hw.wmi_down.borrow_mut() = true;
        assert_eq!(Capabilities::detect(&hw, &GENERIC), Capabilities::default());
    }

    #[test]
    fn read_state_from_probe() {
        let c = ctl();
        let s = c.read_state();
        assert_eq!(s.fan_mode, [FanMode::Auto; 2]);
        assert!(!s.turbo && s.lcd_overdrive && !s.boot_animation);
        assert_eq!((s.kb_timeout, s.usb_charge), (120, 30));
        assert_eq!(s.zones[..3], [Rgb::ACER_CYAN; 3]);
        assert!(c.hw.take().iter().all(|(m, _)| m.name().starts_with("Get")));
    }

    #[test]
    fn read_state_turbo_comes_from_firmware_flag() {
        let mut c = ctl();
        // LED on alone does not mean Turbo when the firmware flag exists.
        c.hw.replies.borrow_mut().insert((GetGamingLed, 1), 0x100);
        assert!(!c.read_state().turbo);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        assert!(c.read_state().turbo);
        // Without the flag, fall back to the LED.
        c.caps.turbo_flag = false;
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x0);
        assert!(c.read_state().turbo);
    }

    #[test]
    fn read_state_gpu_level_from_hardware() {
        let c = ctl();
        assert_eq!(c.read_state().gpu_oc, GpuOc::Normal); // probe: 0x2000
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2100);
        assert_eq!(c.read_state().gpu_oc, GpuOc::Faster);
        // Turbo level: the saved preference tops out at Faster.
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2200);
        assert_eq!(c.read_state().gpu_oc, GpuOc::Faster);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2F00);
        assert_eq!(c.read_state().gpu_oc, GpuOc::Normal);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x1);
        assert_eq!(c.read_state().gpu_oc, GpuOc::Normal);
    }

    #[test]
    fn read_state_under_turbo_assumes_auto_preference() {
        let c = ctl();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        c.hw.replies.borrow_mut().insert((GetGamingFanBehavior, 1), 0x200);
        c.hw.replies.borrow_mut().insert((GetGamingFanBehavior, 8), 0x8000);
        let s = c.read_state();
        assert!(s.turbo);
        assert_eq!(s.fan_mode, [FanMode::Auto; 2]);
    }

    #[test]
    fn turbo_on_and_off_sequence() {
        let mut c = ctl();
        assert_eq!(c.toggle_turbo(), Ok(true));
        assert_eq!(
            c.hw.sets(),
            vec![
                (SetGamingLed, 0x1_0001),
                (SetGamingMiscSetting, 0x101),
                (SetGamingFanBehavior, ALL_MAX),
                (SetGamingMiscSetting, 0x205),
            ]
        );
        assert_eq!(c.toggle_turbo(), Ok(false));
        assert_eq!(
            c.hw.sets(),
            vec![
                (SetGamingLed, 0x1),
                (SetGamingMiscSetting, 0x001),
                (SetGamingFanBehavior, ALL_AUTO),
                (SetGamingMiscSetting, 0x005),
            ]
        );
    }

    #[test]
    fn turbo_off_restores_custom_fans_and_gpu_level() {
        let mut c = ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        c.set_fan_pct(FanGroup::Gpu, 70).unwrap();
        c.set_fan_mode(FanGroup::Gpu, FanMode::Custom).unwrap();
        c.hw.take();
        c.set_turbo(true).unwrap();
        c.set_turbo(false).unwrap();
        let sets = c.hw.sets();
        let tail = &sets[sets.len() - 4..];
        assert_eq!(tail[0], (SetGamingFanBehavior, 0x19 | (0b11_11_00_00_01 << 16)));
        // Both GPU-side fans get the custom speed (ids 4 and 5): 70 % duty is firmware 88 %.
        assert_eq!(tail[1], (SetGamingFanSpeed, 0x5804));
        assert_eq!(tail[2], (SetGamingFanSpeed, 0x5805));
        assert_eq!(tail[3], (SetGamingMiscSetting, 0x105));
    }

    #[test]
    fn gpu_custom_speed_reaches_fan_3() {
        // Regression: GPU at 0 % stopped only the first GPU fan; fan 3 (slot 4, id 5) kept spinning.
        let mut c = ctl();
        c.set_fan_pct(FanGroup::Gpu, 0).unwrap();
        c.set_fan_mode(FanGroup::Gpu, FanMode::Custom).unwrap();
        let speeds: Vec<_> = c.hw.sets().into_iter().filter(|(m, _)| *m == SetGamingFanSpeed).collect();
        assert_eq!(speeds, vec![(SetGamingFanSpeed, 0x0004), (SetGamingFanSpeed, 0x0005)]);
        // A machine with only one GPU fan gets one write.
        c.caps.fan_slots = 0b01001;
        c.set_fan_pct(FanGroup::Gpu, 40).unwrap();
        let speeds: Vec<_> = c.hw.sets().into_iter().filter(|(m, _)| *m == SetGamingFanSpeed).collect();
        assert_eq!(speeds, vec![(SetGamingFanSpeed, 0x4504)]);
    }

    #[test]
    fn turbo_button_press_completes_turbo_mode() {
        let mut c = ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
        c.hw.take();
        // Nothing pressed: one read, no writes.
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        assert_eq!(c.hw.take(), vec![(GetGamingMiscSetting, 1)]);
        // Firmware flipped misc 1 (and its GPU level): we add fans Max etc.
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::On));
        assert!(c.settings.turbo);
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, ALL_MAX)));
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        c.hw.take();
        // Pressed again: back to the user's custom fans and Faster GPU.
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x0);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Off));
        assert!(!c.settings.turbo);
        let sets = c.hw.sets();
        assert!(sets.contains(&(SetGamingFanBehavior, 0x19 | (0b01_01_00_00_11 << 16))));
        assert!(sets.contains(&(SetGamingMiscSetting, 0x105)));
        // Last, CoolBoost as it is: the controller's Auto curve follows the new state only then.
        assert_eq!(sets.last(), Some(&(ApgeSetFunction, 0x7)));
    }

    #[test]
    fn turbo_events_switch_launch_manager_mode() {
        let c = ctl();
        c.hw.take();
        c.set_turbo_events(true).unwrap();
        c.set_turbo_events(false).unwrap();
        assert_eq!(
            c.hw.take(),
            vec![(ApgeSetFunction, 0x0001_01FF_FFFF_FF01), (ApgeSetFunction, 0x0001_00FF_FFFF_FF01)]
        );
        *c.hw.fail.borrow_mut() = Some((ApgeSetFunction, 0xE1));
        assert!(c.set_turbo_events(true).is_err());
    }

    #[test]
    fn turbo_flag_never_rewritten_with_same_value() {
        // Regression: after a button press turned the flag off, writing 0 again turned Turbo back on.
        let mut c = ctl();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        c.poll_turbo_button().unwrap();
        c.hw.take();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x0); // firmware: button off
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Off));
        let sets = c.hw.sets();
        assert!(!sets.iter().any(|&(m, i)| m == SetGamingMiscSetting && i & 0xFF == 1), "{sets:?}");
        // And the next poll sees no change.
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        // A UI toggle still writes the flag when it differs.
        c.hw.take();
        c.set_turbo(true).unwrap();
        assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x101)));
    }

    #[test]
    fn turbo_button_on_battery_is_undone() {
        let mut c = ctl();
        c.on_power(false, Some(80)).unwrap();
        c.hw.take();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::RefusedOnBattery));
        assert!(!c.settings.turbo);
        let sets = c.hw.sets();
        assert!(sets.contains(&(SetGamingMiscSetting, 0x001)));
        assert!(!sets.iter().any(|&(m, i)| m == SetGamingMiscSetting && i & 0xFF == 5 && i >> 8 != 0));
    }

    #[test]
    fn button_off_does_not_rewrite_firmware_values() {
        // Recorded sequence: Turbo on via the app, then the button switches the firmware off
        // (flag 0, GPU 0x20). The app follows with the button LED and fans only; the firmware's
        // own flag and GPU level are left alone.
        let mut c = ctl();
        c.set_turbo(true).unwrap();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x0);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2000);
        c.hw.take();
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Off));
        let coolboost = (ApgeSetFunction, 0x7);
        assert_eq!(c.hw.sets(), vec![(SetGamingLed, TURBO_LED_OFF), (SetGamingFanBehavior, ALL_AUTO), coolboost]);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        // Button on again: firmware sets flag 1 and GPU 0x22; app only adds fans Max.
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2200);
        c.hw.take();
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::On));
        assert_eq!(c.hw.sets(), vec![(SetGamingLed, TURBO_LED_ON), (SetGamingFanBehavior, ALL_MAX), coolboost]);
    }

    #[test]
    fn turbo_button_errors_and_missing_flag() {
        let mut c = ctl();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x1);
        assert_eq!(c.poll_turbo_button(), Err(Error::Hw(GetGamingMiscSetting, FirmwareError::Unsupported)));
        assert!(!c.settings.turbo);
        c.caps.turbo_flag = false;
        c.hw.take();
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        assert_eq!(c.hw.take(), []);
    }

    type Calls = std::rc::Rc<std::cell::RefCell<Vec<(bool, u16)>>>;

    /// Records Eco limiter calls; can be told to fail or to return a note.
    struct RecLimiter {
        calls: Calls,
        fail: bool,
        note: Option<String>,
    }

    impl EcoLimiter for RecLimiter {
        fn set_eco(&mut self, on: bool, gpu_mhz: u16) -> Result<Option<String>> {
            self.calls.borrow_mut().push((on, gpu_mhz));
            if self.fail {
                return Err(Error::Os("power plan refused".into()));
            }
            Ok(self.note.clone())
        }
    }

    fn eco_ctl() -> (Controller<Mock>, Calls) {
        let mut c = ctl();
        let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        c.limiter = Box::new(RecLimiter { calls: calls.clone(), fail: false, note: None });
        (c, calls)
    }

    fn temp(c: &Controller<Mock>, cpu: u16) {
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0x101), u64::from(cpu) << 8);
    }

    const ALL_CUSTOM: u64 = 0x19 | (0b11_11_00_00_11 << 16);

    #[test]
    fn coolboost_toggle_and_read_back() {
        let mut c = ctl();
        assert!(!c.read_state().coolboost);
        c.set_coolboost(true).unwrap();
        assert_eq!(c.hw.sets(), vec![(ApgeSetFunction, 0x1_0007)]);
        assert!(c.read_state().coolboost);
        // Same value again: no write.
        c.set_coolboost(true).unwrap();
        assert_eq!(c.hw.sets(), []);
        c.set_coolboost(false).unwrap();
        assert_eq!(c.hw.sets(), vec![(ApgeSetFunction, 0x0_0007)]);
    }

    #[test]
    fn coolboost_apply_only_when_different() {
        let mut c = ctl();
        let cool =
            |sets: Vec<(Method, u64)>| sets.iter().filter(|&&(m, i)| m == ApgeSetFunction && i & 0xFF == 7).count();
        c.apply(part::ALL).unwrap();
        assert_eq!(cool(c.hw.sets()), 0);
        // Settings say on (e.g. restored from the settings file): applied once.
        c.settings.coolboost = true;
        c.apply(part::ALL).unwrap();
        assert_eq!(cool(c.hw.sets()), 1);
        c.apply(part::ALL).unwrap();
        assert_eq!(cool(c.hw.sets()), 0);
    }

    #[test]
    fn coolboost_missing_or_refused() {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((ApgeGetFunction, 0x207), 0xE2);
        assert!(!Capabilities::detect(&hw, pt515()).coolboost);
        let mut c = ctl();
        c.caps.coolboost = false;
        assert_eq!(c.set_coolboost(true), Err(Error::NotPresent("CoolBoost")));
        assert_eq!(c.hw.sets(), []);
        // Firmware rejects the write: setting rolls back.
        let mut c = ctl();
        *c.hw.fail.borrow_mut() = Some((ApgeSetFunction, 0xE1));
        assert!(c.set_coolboost(true).is_err());
        assert!(!c.settings.coolboost);
    }

    #[test]
    fn win_key_toggle_and_read_back() {
        let mut c = ctl();
        // The probe was taken while the keys were locked.
        assert!(!c.read_state().win_key);
        c.settings.win_key = false;
        c.set_win_key(true).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingProfile, 0x0100_0002)]);
        assert!(c.read_state().win_key);
        // Only byte 3 changed; LCD overdrive (byte 6) kept.
        assert_eq!(c.hw.replies.borrow()[&(GetGamingProfile, 0)], 0x0001_0000_0100_0100);
        c.set_win_key(false).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingProfile, 0x0000_0002)]);
    }

    #[test]
    fn win_key_apply_unlocks_only_when_locked() {
        // Default settings (and older settings files without the key) want the keys working.
        let c = ctl();
        c.apply(part::ALL).unwrap();
        assert_eq!(c.hw.sets().iter().filter(|(m, _)| *m == SetGamingProfile).count(), 1);
        c.apply(part::ALL).unwrap();
        assert_eq!(c.hw.sets().iter().filter(|(m, _)| *m == SetGamingProfile).count(), 0);
    }

    #[test]
    fn win_key_missing_or_refused() {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((GetGamingProfile, 0), 0x1);
        assert!(!Capabilities::detect(&hw, pt515()).win_key);
        let mut c = ctl();
        c.caps.win_key = false;
        assert_eq!(c.set_win_key(false), Err(Error::NotPresent("Win key lock")));
        assert_eq!(c.hw.sets(), []);
        // Unknown state reads as working keys, so a missing feature never shows as locked.
        assert!(c.read_state().win_key);
        let mut c = ctl();
        c.settings.win_key = false;
        *c.hw.fail.borrow_mut() = Some((SetGamingProfile, 0x2));
        assert!(c.set_win_key(true).is_err());
        assert!(!c.settings.win_key);
    }

    #[test]
    fn lcd_overdrive_uses_profile_word() {
        let mut c = ctl();
        assert!(c.read_state().lcd_overdrive);
        c.set_lcd_overdrive(false).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingProfile, 0x10)]);
        // Byte 6 cleared, Win key (byte 3) untouched; boot animation (misc 6) never written.
        assert_eq!(c.hw.replies.borrow()[&(GetGamingProfile, 0)], 0x0000_0000_0000_0100);
        assert!(!c.read_state().lcd_overdrive);
        c.set_lcd_overdrive(true).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingProfile, 0x1_0000_0000_0010)]);
    }

    #[test]
    fn boot_animation_toggle() {
        let mut c = ctl();
        c.settings.boot_animation = false;
        c.set_boot_animation(true).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x106)]);
        assert!(c.read_state().boot_animation);
        c.set_boot_animation(false).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x006)]);
        c.caps.boot_animation = false;
        assert_eq!(c.set_boot_animation(true), Err(Error::NotPresent("Boot animation")));
    }

    #[test]
    fn startup_takes_bios_changes_instead_of_overwriting_them() {
        // Saved: boot animation on, overdrive off. BIOS setup then left boot animation off and
        // overdrive on (the probe).
        let mut c = ctl();
        c.settings.boot_animation = true;
        c.settings.lcd_overdrive = false;
        assert!(c.sync_firmware_owned());
        assert!(!c.settings.boot_animation && c.settings.lcd_overdrive);
        assert!(!c.sync_firmware_owned());
        c.hw.take();
        c.apply(part::RESTORE).unwrap();
        let sets = c.hw.sets();
        assert!(!sets.iter().any(|&(m, i)| m == SetGamingMiscSetting && i & 0xFF == 6), "{sets:?}");
        assert!(!sets.iter().any(|&(m, i)| m == SetGamingProfile && i & 0x10 != 0), "{sets:?}");
        // Reads are only taken when they succeed.
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 6), 0x1);
        c.settings.boot_animation = true;
        assert!(!c.sync_firmware_owned());
        assert!(c.settings.boot_animation);
    }

    #[test]
    fn kb_timeout_keeps_brightness_and_writes_only_changes() {
        let mut c = ctl();
        c.set_kb_timeout(30).unwrap();
        assert_eq!(c.hw.sets(), vec![(ApgeSetFunction, 0x1E64_0008_8402)]);
        assert_eq!(c.read_state().kb_timeout, 30);
        c.apply(part::ALL).unwrap();
        assert!(!c.hw.sets().iter().any(|&(m, i)| m == ApgeSetFunction && i & 0xF_FFFF == 0x8_8402));
        c.set_kb_timeout(0).unwrap();
        assert_eq!(c.hw.sets(), vec![(ApgeSetFunction, 0x0064_0008_8402)]);
        assert_eq!(c.set_kb_timeout(45), Err(Error::Range("backlight timeout")));
        c.caps.kb_timeout = false;
        assert_eq!(c.set_kb_timeout(30), Err(Error::NotPresent("Backlight timeout")));
    }

    #[test]
    fn kb_timeout_missing_or_refused() {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((ApgeGetFunction, 0x8_8401), 0xE2);
        assert!(!Capabilities::detect(&hw, pt515()).kb_timeout);
        let mut c = ctl();
        *c.hw.fail.borrow_mut() = Some((ApgeSetFunction, 0xE1));
        assert!(c.set_kb_timeout(30).is_err());
        assert_eq!(c.settings.kb_timeout, 120);
    }

    #[test]
    fn gpu_mode_read_and_switch() {
        let mut c = ctl();
        assert_eq!(c.gpu_mode_setting(), Some(GpuMode::Discrete));
        // Written even when the firmware already reads Discrete: on the PT515-51 it reads
        // Discrete after every start, also while Hybrid runs and stays chosen.
        c.set_gpu_mode(GpuMode::Discrete).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x202)]);
        c.set_gpu_mode(GpuMode::Hybrid).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x102)]);
        assert_eq!(c.gpu_mode_setting(), Some(GpuMode::Hybrid));
        c.set_gpu_mode(GpuMode::Discrete).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x202)]);
    }

    #[test]
    fn gpu_mode_never_part_of_apply() {
        let c = ctl();
        c.apply(part::ALL).unwrap();
        assert!(!c.hw.sets().iter().any(|&(m, i)| m == SetGamingMiscSetting && i & 0xFF == 2));
    }

    #[test]
    fn gpu_mode_support_detection() {
        // 3 is Automatic on newer firmware (PredatorSense 5, OpenSense).
        for (reply, supported, auto) in [
            (0x100u64, true, false),
            (0x200, true, false),
            (0x300, true, false),
            (0x000, false, false),
            (0x400, false, false),
            (0x1, false, false),
        ] {
            let hw = Mock::pt515();
            hw.replies.borrow_mut().insert((GetGamingMiscSetting, 2), reply);
            let caps = Capabilities::detect(&hw, pt515());
            assert_eq!((caps.gpu_mode, caps.gpu_auto), (supported, auto), "reply {reply:#x}");
        }
        let mut c = ctl();
        c.caps.gpu_mode = false;
        assert_eq!(c.set_gpu_mode(GpuMode::Hybrid), Err(Error::NotPresent("GPU mode switch")));
        assert_eq!(c.gpu_mode_setting(), None);
        assert_eq!(c.hw.sets(), []);
    }

    fn gpu_temp(c: &Controller<Mock>, gpu: u16) {
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0xA01), u64::from(gpu) << 8);
    }

    fn speeds(c: &Controller<Mock>) -> Vec<(Method, u64)> {
        c.hw.sets().into_iter().filter(|(m, _)| *m == SetGamingFanSpeed).collect()
    }

    #[test]
    fn eco_on_limits_then_curve_speeds() {
        // Probe temperatures: CPU 77 °C (Eco curve: 20 % duty = firmware 41 %), GPU 59 °C
        // (below 65: off).
        let (mut c, calls) = eco_ctl();
        assert_eq!(c.set_eco(true), Ok(None));
        assert!(c.settings.eco && !c.curve_fell_back_to_auto);
        assert_eq!(*calls.borrow(), vec![(true, 1000)]);
        assert_eq!(
            c.hw.sets(),
            vec![
                (SetGamingFanBehavior, ALL_CUSTOM),
                (SetGamingFanSpeed, 0x2901),
                (SetGamingFanSpeed, 0x0004),
                (SetGamingFanSpeed, 0x0005),
            ]
        );
        assert_eq!(c.effective_gpu_oc(), GpuOc::Normal);
        assert_eq!(c.curve_status(), "Fans: CPU 20% (77 °C), GPU off (59 °C)");
        assert_eq!(c.set_eco(true), Ok(None));
        assert_eq!(calls.borrow().len(), 1);
    }

    #[test]
    fn eco_off_restores_user_fans_and_gpu() {
        let (mut c, calls) = eco_ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        c.set_eco(true).unwrap();
        assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x005)));
        c.set_eco(false).unwrap();
        assert_eq!(*calls.borrow(), vec![(true, 1000), (false, 1000)]);
        let sets = c.hw.sets();
        assert!(sets.contains(&(SetGamingFanBehavior, ALL_AUTO)));
        assert_eq!(sets.last(), Some(&(SetGamingMiscSetting, 0x105)));
    }

    #[test]
    fn balanced_keeps_performance_and_fans_off_when_cool() {
        let (mut c, calls) = eco_ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        c.hw.take();
        temp(&c, 50);
        gpu_temp(&c, 48);
        c.set_balanced(true).unwrap();
        assert!(c.settings.balanced && !c.settings.eco && !c.settings.turbo);
        assert!(calls.borrow().is_empty(), "Balanced sets no power limits");
        assert_eq!(c.effective_gpu_oc(), GpuOc::Faster);
        assert_eq!(
            c.hw.sets(),
            vec![
                (SetGamingFanBehavior, ALL_CUSTOM),
                (SetGamingFanSpeed, 0x0001),
                (SetGamingFanSpeed, 0x0004),
                (SetGamingFanSpeed, 0x0005),
            ]
        );
        assert_eq!(c.curve_status(), "Fans: CPU off (50 °C), GPU off (48 °C)");
    }

    #[test]
    fn balanced_and_eco_exclude_each_other() {
        let (mut c, calls) = eco_ctl();
        c.set_balanced(true).unwrap();
        c.set_eco(true).unwrap();
        assert!(c.settings.eco && !c.settings.balanced);
        c.set_balanced(true).unwrap();
        assert!(c.settings.balanced && !c.settings.eco);
        assert_eq!(*calls.borrow(), vec![(true, 1000), (false, 1000)]);
        c.set_turbo(true).unwrap();
        assert!(c.settings.turbo && !c.settings.balanced);
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, ALL_MAX)));
        // Manual fan choice leaves Balanced too.
        c.set_balanced(true).unwrap();
        c.set_fan_mode(FanGroup::Cpu, FanMode::Auto).unwrap();
        assert!(!c.settings.balanced);
    }

    #[test]
    fn curve_tick_writes_only_changed_speeds() {
        let (mut c, _) = eco_ctl();
        temp(&c, 80);
        gpu_temp(&c, 50);
        c.set_balanced(true).unwrap();
        assert_eq!(c.tracks[0].pct(), 32);
        c.hw.take();
        // Steady: nothing written, nothing reported.
        assert_eq!(c.curve_tick(), Ok(None));
        assert!(c.hw.take().iter().all(|(m, _)| m.name().starts_with("Get")));
        // Cooling down: CPU speed steps down (32 -> 22 % duty, firmware 43 %); only the CPU fan
        // is written, no mode change.
        temp(&c, 50);
        let note = c.curve_tick().unwrap();
        assert!(note.unwrap().starts_with("Fans: CPU 22%"));
        assert_eq!(speeds(&c), vec![(SetGamingFanSpeed, 0x2B01)]);
        // GPU heats up for real: GPU fans start, both ids written.
        for _ in 0..10 {
            gpu_temp(&c, 75);
            c.curve_tick().unwrap();
        }
        assert!(c.tracks[1].pct() >= 20, "{:?}", c.tracks[1]);
        let gpu_writes: Vec<_> = c.hw.sets().into_iter().filter(|(_, i)| i & 0xFF == 4 || i & 0xFF == 5).collect();
        assert!(gpu_writes.is_empty() || gpu_writes.len() % 2 == 0);
    }

    #[test]
    fn curve_falls_back_to_auto_when_temperature_unreadable() {
        let (mut c, _) = eco_ctl();
        c.set_balanced(true).unwrap();
        c.hw.take();
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0x101), 0x1);
        assert_eq!(c.curve_tick(), Ok(Some("Fans on Auto (temperature unreadable)".into())));
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
        assert_eq!(c.curve_tick(), Ok(None));
        // Readable again: back on the curve with a mode write.
        temp(&c, 70);
        assert!(c.curve_tick().unwrap().is_some());
        assert_eq!(c.hw.sets()[0], (SetGamingFanBehavior, ALL_CUSTOM));
        // Bad values (0 °C, 255 °C) count as unreadable.
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0x101), 0xFF00);
        c.curve_tick().unwrap();
        assert!(c.curve_fell_back_to_auto);
    }

    #[test]
    fn exit_from_a_curve_mode_leaves_fans_on_auto_but_remembers_it() {
        let (mut c, calls) = eco_ctl();
        c.set_eco(true).unwrap();
        c.hw.take();
        c.release_modes_on_exit();
        assert!(c.settings.eco, "Eco comes back at the next start");
        assert_eq!(calls.borrow().last(), Some(&(false, 1000)));
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
        let (mut c, calls) = eco_ctl();
        c.set_balanced(true).unwrap();
        c.hw.take();
        c.release_modes_on_exit();
        assert!(c.settings.balanced && calls.borrow().is_empty());
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
        // No curve mode: exit touches nothing.
        let (mut c, calls) = eco_ctl();
        c.release_modes_on_exit();
        assert!(calls.borrow().is_empty() && c.hw.take().is_empty());
    }

    #[test]
    fn start_up_primes_curve_and_syncs_limits() {
        let (mut c, calls) = eco_ctl();
        c.sync_limits().unwrap();
        c.settings.eco = true;
        c.prime_mode_curve();
        assert_eq!(c.tracks[0].pct(), 20);
        c.sync_limits().unwrap();
        c.settings.turbo = true;
        c.sync_limits().unwrap();
        // Off (crash clean-up), on (restored Eco), off (Turbo wins).
        assert_eq!(*calls.borrow(), vec![(false, 1000), (true, 1000), (false, 1000)]);
    }

    #[test]
    fn turbo_button_ends_balanced() {
        let (mut c, _) = eco_ctl();
        c.set_balanced(true).unwrap();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::On));
        assert!(c.settings.turbo && !c.settings.balanced);
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, ALL_MAX)));
    }

    #[test]
    fn turbo_ends_eco_and_releases_limits() {
        let (mut c, calls) = eco_ctl();
        c.set_eco(true).unwrap();
        c.hw.take();
        c.set_turbo(true).unwrap();
        assert!(c.settings.turbo && !c.settings.eco);
        assert_eq!(*calls.borrow(), vec![(true, 1000), (false, 1000)]);
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, ALL_MAX)));
        // And Eco ends Turbo.
        c.set_eco(true).unwrap();
        assert!(c.settings.eco && !c.settings.turbo);
        assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x001)));
    }

    #[test]
    fn turbo_button_ends_eco() {
        let (mut c, calls) = eco_ctl();
        c.set_eco(true).unwrap();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::On));
        assert!(c.settings.turbo && !c.settings.eco);
        assert_eq!(calls.borrow().last(), Some(&(false, 1000)));
    }

    #[test]
    fn manual_fan_or_gpu_choice_ends_eco() {
        let (mut c, calls) = eco_ctl();
        c.set_eco(true).unwrap();
        c.set_fan_mode(FanGroup::Cpu, FanMode::Max).unwrap();
        assert!(!c.settings.eco);
        assert_eq!(calls.borrow().len(), 2);
        c.set_eco(true).unwrap();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        assert!(!c.settings.eco);
        assert_eq!(calls.borrow().last(), Some(&(false, 1000)));
        // Changing a fan percentage outside Eco does not touch the limiter.
        let n = calls.borrow().len();
        c.set_fan_pct(FanGroup::Cpu, 40).unwrap();
        assert_eq!(calls.borrow().len(), n);
    }

    #[test]
    fn eco_refused_by_windows_changes_nothing() {
        let mut c = ctl();
        let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        c.limiter = Box::new(RecLimiter { calls: calls.clone(), fail: true, note: None });
        assert!(matches!(c.set_eco(true), Err(Error::Os(_))));
        assert!(!c.settings.eco);
        assert_eq!(c.hw.sets(), []);
    }

    #[test]
    fn eco_firmware_failure_takes_limits_back() {
        let (mut c, calls) = eco_ctl();
        *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x2));
        assert!(c.set_eco(true).is_err());
        assert!(!c.settings.eco);
        assert_eq!(*calls.borrow(), vec![(true, 1000), (false, 1000)]);
    }

    #[test]
    fn turbo_twice_is_a_no_op() {
        let mut c = ctl();
        c.set_turbo(true).unwrap();
        c.hw.take();
        c.set_turbo(true).unwrap();
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn only_a_turbo_button_press_reads_the_battery() {
        static READS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        fn charged_past_40() -> (bool, Option<u8>) {
            READS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (true, Some(44))
        }
        let reads = || READS.load(std::sync::atomic::Ordering::Relaxed);
        let (mut c, _) = eco_ctl();
        c.on_power(true, Some(20)).unwrap();
        assert!(!c.power.allowed());
        c.read_power = Some(charged_past_40);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        assert_eq!(reads(), 0);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::On));
        assert_eq!(reads(), 1);
        assert!(c.settings.turbo && c.power.allowed());
        // Turning Turbo off needs no check.
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Off));
        assert_eq!(reads(), 1);
    }

    #[test]
    fn turbo_on_uses_the_battery_level_of_that_moment() {
        let mut c = ctl();
        c.on_power(true, Some(20)).unwrap();
        c.read_power = Some(|| (true, Some(44)));
        assert_eq!(c.set_turbo(true), Ok(()));

        let mut c = ctl();
        c.read_power = Some(|| (true, Some(20)));
        assert_eq!(c.set_turbo(true), Err(Error::NeedsAc));
        assert!(!c.settings.turbo);
    }

    #[test]
    fn gpu_overclock_uses_the_battery_level_of_that_moment() {
        let mut c = ctl();
        c.on_power(true, Some(20)).unwrap();
        c.read_power = Some(|| (true, Some(44)));
        c.hw.take();
        assert_eq!(c.set_gpu_oc(GpuOc::Faster), Ok(()));
        assert_eq!(c.settings.gpu_oc, GpuOc::Faster);
        assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x105)));

        // The level saved before the pause: the settings don't change, the firmware must.
        c.read_power = None;
        c.on_power(true, Some(20)).unwrap();
        c.read_power = Some(|| (true, Some(44)));
        c.hw.take();
        assert_eq!(c.set_gpu_oc(GpuOc::Faster), Ok(()));
        assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x105)));

        let mut c = ctl();
        c.read_power = Some(|| (true, Some(20)));
        assert_eq!(c.set_gpu_oc(GpuOc::Faster), Err(Error::NeedsAc));
        assert_ne!(c.settings.gpu_oc, GpuOc::Faster);
        // Normal never reads the battery, so it can't be refused.
        c.read_power = Some(|| panic!("Normal read the battery"));
        assert_eq!(c.set_gpu_oc(GpuOc::Normal), Ok(()));
    }

    #[test]
    fn turbo_refused_on_battery_without_side_effects() {
        let mut c = ctl();
        c.on_power(false, Some(80)).unwrap();
        c.hw.take();
        assert_eq!(c.set_turbo(true), Err(Error::NeedsAc));
        assert_eq!(c.set_gpu_oc(GpuOc::Turbo), Err(Error::NeedsAc));
        assert!(!c.settings.turbo);
        assert_eq!(c.hw.take(), []);
        // Going back to Normal is always allowed.
        assert_eq!(c.set_gpu_oc(GpuOc::Normal), Ok(()));
    }

    #[test]
    fn power_loss_stops_turbo_and_oc() {
        let mut c = ctl();
        c.set_turbo(true).unwrap();
        c.hw.take();
        assert_eq!(c.on_power(false, Some(90)), Ok(Some("Turbo stopped: on battery or low battery")));
        assert!(!c.settings.turbo);
        let sets = c.hw.sets();
        assert!(sets.contains(&(SetGamingLed, 0x1)));
        assert!(sets.contains(&(SetGamingFanBehavior, ALL_AUTO)));
        assert_eq!(sets.last(), Some(&(SetGamingMiscSetting, 0x005)));
        // Same state again: nothing to do.
        assert_eq!(c.on_power(false, Some(90)), Ok(None));
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn gpu_level_kept_while_paused_and_restored_on_ac() {
        let mut c = ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        c.on_power(false, Some(50)).unwrap();
        assert_eq!(c.settings.gpu_oc, GpuOc::Faster);
        assert_eq!(c.effective_gpu_oc(), GpuOc::Normal);
        c.hw.take();
        assert_eq!(c.on_power(true, Some(50)), Ok(Some("Overclocking resumed")));
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x105)]);
    }

    #[test]
    fn gpu_turbo_is_turbo_mode() {
        let mut c = ctl();
        c.set_gpu_oc(GpuOc::Turbo).unwrap();
        assert!(c.settings.turbo);
        assert_eq!(c.settings.gpu_oc, GpuOc::Normal);
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, ALL_MAX)));
    }

    #[test]
    fn saved_gpu_turbo_preference_does_not_re_enable_turbo() {
        // Regression: settings had gpu_oc=Turbo; after the button turned Turbo off the app wrote
        // GPU level 2 back, which the firmware reads as Turbo on again.
        let mut c = ctl();
        c.settings.gpu_oc = GpuOc::Turbo;
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2200);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::On));
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x0);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2000);
        c.hw.take();
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Off));
        let sets = c.hw.sets();
        assert!(!sets.contains(&(SetGamingMiscSetting, 0x205)), "{sets:?}");
        assert!(sets.contains(&(SetGamingMiscSetting, 0x105)));
        assert_eq!(c.effective_gpu_oc(), GpuOc::Faster);
    }

    #[test]
    fn power_gate_hysteresis() {
        let mut g = PowerGate::default();
        assert!(!g.update(true, Some(35)));
        assert!(g.allowed());
        assert!(g.update(true, Some(29)));
        assert!(!g.allowed());
        assert!(!g.update(true, Some(35)));
        assert!(!g.allowed());
        assert!(g.update(true, Some(40)));
        assert!(g.allowed());
        assert!(g.update(false, None));
        assert!(!g.allowed());
        // Desktop / unknown battery on AC is fine.
        assert!(g.update(true, None));
        assert!(g.allowed());
        assert!(!g.update(true, Some(30)));
        assert!(g.allowed());
    }

    #[test]
    fn custom_fan_speed_only_sent_in_custom_mode() {
        let mut c = ctl();
        c.set_fan_pct(FanGroup::Cpu, 80).unwrap();
        assert_eq!(c.hw.take(), []);
        c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
        assert_eq!(
            c.hw.sets(),
            // 80 % duty on the CPU fan is firmware 91 %.
            vec![(SetGamingFanBehavior, 0x19 | (0b01_01_00_00_11 << 16)), (SetGamingFanSpeed, 0x5B01)]
        );
        c.set_fan_pct(FanGroup::Cpu, 30).unwrap();
        assert_eq!(c.hw.sets().last(), Some(&(SetGamingFanSpeed, 0x3501)));
        assert_eq!(c.set_fan_pct(FanGroup::Cpu, 101), Err(Error::Range("fan speed")));
        assert_eq!(c.settings.fan_pct[0], 30);
    }

    #[test]
    fn manual_fan_mode_leaves_turbo() {
        let mut c = ctl();
        c.set_turbo(true).unwrap();
        c.hw.take();
        c.set_fan_mode(FanGroup::Cpu, FanMode::Max).unwrap();
        assert!(!c.settings.turbo);
        let sets = c.hw.sets();
        assert_eq!(sets[0], (SetGamingLed, 0x1));
        assert!(sets.contains(&(SetGamingFanBehavior, 0x19 | (0b01_01_00_00_10 << 16))));
        assert_eq!(sets.last(), Some(&(SetGamingMiscSetting, 0x005)));
    }

    #[test]
    fn firmware_rejection_rolls_back() {
        let mut c = ctl();
        *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x2));
        let before = c.settings.clone();
        assert_eq!(c.set_turbo(true), Err(Error::Hw(SetGamingFanBehavior, FirmwareError::InvalidParam)));
        assert_eq!(c.settings, before);
        // The rollback re-sent the old LED state after the failure.
        let sets = c.hw.sets();
        assert_eq!(sets[0], (SetGamingLed, 0x1_0001));
        assert!(sets[2..].contains(&(SetGamingLed, 0x1)));
    }

    #[test]
    fn wmi_failure_surfaces_and_keeps_state() {
        let mut c = ctl();
        *c.hw.wmi_down.borrow_mut() = true;
        assert!(matches!(c.set_lcd_overdrive(false), Err(Error::Wmi(_))));
        assert!(c.settings.lcd_overdrive);
        assert!(c.read_sensors().iter().all(|(_, v)| v.is_none()));
    }

    #[test]
    fn missing_features_are_reported() {
        let hw = Mock::default();
        let mut c = Controller::new(hw, Capabilities::default(), Settings::default());
        assert_eq!(c.set_fan_mode(FanGroup::Cpu, FanMode::Max), Err(Error::NotPresent("fan")));
        assert_eq!(c.set_gpu_oc(GpuOc::Turbo), Err(Error::NotPresent("GPU overclocking")));
        assert_eq!(c.set_turbo(true), Err(Error::NotPresent("Turbo")));
        assert_eq!(c.set_zone_color(0, Rgb::default()), Err(Error::NotPresent("keyboard zone")));
        assert_eq!(c.set_kb(KbBacklight::default()), Err(Error::NotPresent("keyboard lighting")));
        assert_eq!(c.set_lcd_overdrive(true), Err(Error::NotPresent("LCD overdrive")));
        assert_eq!(c.hw.take(), []);
        assert_eq!(c.apply(part::ALL), Ok(()));
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn keyboard_static_sends_payload_then_zones() {
        let mut c = ctl();
        c.set_zone_color(1, Rgb::new(0xFF, 0, 0)).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingRgbKb, 0x0000_FF02)]);
        let kb = KbBacklight { brightness: 40, ..KbBacklight::default() };
        c.set_kb(kb).unwrap();
        assert_eq!(c.hw.byte_calls.borrow().last().unwrap()[..3], [0, 0, 40]);
        let sets = c.hw.sets();
        assert_eq!(sets[0], (SetGamingKbBacklight, 16));
        assert_eq!(
            &sets[1..],
            &[(SetGamingRgbKb, 0xC7AE_0001), (SetGamingRgbKb, 0x0000_FF02), (SetGamingRgbKb, 0xC7AE_0004)]
        );
    }

    #[test]
    fn keyboard_effect_skips_zones_and_validates() {
        let mut c = ctl();
        let kb = KbBacklight { effect: KbEffect::Wave, speed: 9, ..KbBacklight::default() };
        c.set_kb(kb).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingKbBacklight, 16)]);
        // Zone colors are stored but not sent while an effect runs.
        c.set_zone_color(0, Rgb::new(1, 2, 3)).unwrap();
        assert_eq!(c.hw.take(), []);
        assert_eq!(c.settings.zones[0], Rgb::new(1, 2, 3));
        assert_eq!(c.set_kb(KbBacklight { speed: 10, ..kb }), Err(Error::Range("lighting speed")));
        assert_eq!(c.set_kb(KbBacklight { brightness: 101, ..kb }), Err(Error::Range("brightness")));
        assert_eq!(c.set_zone_color(3, Rgb::default()), Err(Error::NotPresent("keyboard zone")));
    }

    #[test]
    fn zone_failure_restores_color() {
        let mut c = ctl();
        *c.hw.fail.borrow_mut() = Some((SetGamingRgbKb, 0x1));
        assert!(c.set_zone_color(0, Rgb::new(9, 9, 9)).is_err());
        assert_eq!(c.settings.zones[0], Rgb::ACER_CYAN);
    }

    #[test]
    fn apply_all_matches_settings() {
        let mut c = ctl();
        c.settings.fan_mode = [FanMode::Custom, FanMode::Max];
        c.settings.fan_pct = [0, 100];
        c.settings.boot_animation = true;
        c.apply(part::ALL).unwrap();
        let sets = c.hw.sets();
        // LED off, turbo flag 0, GPU Normal and LCD overdrive on are already what the firmware
        // holds: not rewritten.
        assert_eq!(
            &sets[..3],
            &[
                (SetGamingFanBehavior, 0x19 | (0b10_10_00_00_11 << 16)),
                (SetGamingFanSpeed, 0x0001),
                (SetGamingMiscSetting, 0x106),
            ]
        );
    }

    #[test]
    fn sensors_read_and_bad_values() {
        let c = ctl();
        let r = c.read_sensors();
        assert_eq!(r[0], (Sensor::CpuTemp, Some(77)));
        assert_eq!(r[3], (Sensor::CpuFan, Some(2960)));
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0x101), 0x1);
        assert_eq!(c.read_sensors()[0], (Sensor::CpuTemp, None));
    }

    #[test]
    fn fan_duty_read_and_bad_values() {
        let c = ctl();
        assert_eq!(c.read_fan_duty(Sensor::CpuFan), Some(38));
        assert_eq!(c.read_fan_duty(Sensor::GpuFan), Some(19));
        assert_eq!(c.read_fan_duty(Sensor::CpuTemp), None);
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0xC01), 0x6500);
        assert_eq!(c.read_fan_duty(Sensor::CpuFan), None);
        // A model without duty sensors: nothing detected, nothing read.
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((GetGamingSysInfo, 0x1101), 0x1);
        assert_eq!(Capabilities::detect(&hw, pt515()).fan_duty, [Sensor::CpuFan, Sensor::GpuFan]);
    }

    #[test]
    fn untouched_keyboard_lighting_is_not_restored() {
        let sends_kb =
            |sets: &[(Method, u64)]| sets.iter().any(|(m, _)| matches!(m, SetGamingKbBacklight | SetGamingRgbKb));
        // First start: the effect can't be read, so the snapshot must not be restored over it.
        let mut c = ctl();
        c.settings = c.read_state();
        assert!(!c.settings.restore_kb_lighting);
        c.hw.take();
        c.restore().unwrap();
        assert!(!sends_kb(&c.hw.sets()), "{:?}", c.hw.sets());
        // Once the user sets the lighting, it is restored.
        c.set_kb(KbBacklight { effect: KbEffect::Wave, ..c.settings.kb }).unwrap();
        assert!(c.settings.restore_kb_lighting);
        c.hw.take();
        c.restore().unwrap();
        assert!(sends_kb(&c.hw.sets()));
        // A zone color counts as setting it too.
        let mut c = ctl();
        c.settings = c.read_state();
        c.set_zone_color(1, Rgb::new(1, 2, 3)).unwrap();
        assert!(c.settings.restore_kb_lighting);
    }

    #[test]
    fn rejected_keyboard_change_does_not_mark_it_set() {
        let mut c = ctl();
        c.settings = c.read_state();
        *c.hw.fail.borrow_mut() = Some((SetGamingRgbKb, 0x2));
        assert!(c.set_zone_color(0, Rgb::new(1, 2, 3)).is_err());
        assert!(!c.settings.restore_kb_lighting);
    }

    #[test]
    fn usb_charge_set_and_firmware_owned() {
        let mut c = ctl();
        c.settings.usb_charge = 30;
        c.set_usb_charge(20).unwrap();
        assert_eq!(c.hw.sets(), vec![(ApgeSetFunction, 0x14_0F04)]);
        assert_eq!(c.read_state().usb_charge, 20);
        c.set_usb_charge(0).unwrap();
        assert_eq!(c.hw.sets(), vec![(ApgeSetFunction, 0x0A_1F04)]);
        assert_eq!(c.set_usb_charge(15), Err(Error::Range("USB charging floor")));
        // Changed elsewhere (Care Center): taken at start, never restored over.
        c.hw.replies.borrow_mut().insert((ApgeGetFunction, 0x204), 0x1E_0F00);
        assert!(c.sync_firmware_owned());
        assert_eq!(c.settings.usb_charge, 30);
        c.settings.usb_charge = 10;
        c.hw.take();
        c.apply(part::RESTORE).unwrap();
        assert!(!c.hw.sets().iter().any(|&(m, i)| m == ApgeSetFunction && i & 0xFF == 4));
        c.caps.usb_charge = false;
        assert_eq!(c.set_usb_charge(30), Err(Error::NotPresent("Power-off USB charging")));
    }

    /// A firmware that answers "unsupported" (status 1) to every probe.
    fn bare_hw() -> Mock {
        let hw = Mock::default();
        Capabilities::detect(&hw, pt515());
        for call in hw.take() {
            hw.replies.borrow_mut().insert(call, 0x1);
        }
        hw.replies.borrow_mut().insert((ApgeGetFunction, COOLBOOST_GET), 0x1);
        hw
    }

    #[test]
    fn empty_machine_refuses_every_feature_and_writes_nothing() {
        let hw = bare_hw();
        let caps = Capabilities::detect(&hw, &GENERIC);
        assert_eq!(caps, Capabilities::default());
        hw.take();
        let mut c = Controller::new(hw, caps, Settings::default());
        assert_eq!(c.set_fan_pct(FanGroup::Gpu, 50), Err(Error::NotPresent("fan")));
        assert_eq!(c.set_balanced(true), Err(Error::NotPresent("fan control")));
        assert_eq!(c.set_gpu_oc(GpuOc::Faster), Err(Error::NotPresent("GPU overclocking")));
        assert_eq!(c.set_coolboost(true), Err(Error::NotPresent("CoolBoost")));
        assert_eq!(c.set_win_key(false), Err(Error::NotPresent("Win key lock")));
        assert_eq!(c.set_boot_animation(false), Err(Error::NotPresent("Boot animation")));
        assert_eq!(c.set_kb_timeout(30), Err(Error::NotPresent("Backlight timeout")));
        assert_eq!(c.set_usb_charge(10), Err(Error::NotPresent("Power-off USB charging")));
        assert_eq!(c.set_gpu_mode(GpuMode::Hybrid), Err(Error::NotPresent("GPU mode switch")));
        // Range is checked before presence.
        assert_eq!(c.set_fan_pct(FanGroup::Cpu, 101), Err(Error::Range("fan speed")));
        assert_eq!(c.set_kb_timeout(45), Err(Error::Range("backlight timeout")));
        assert_eq!(c.set_usb_charge(15), Err(Error::Range("USB charging floor")));
        assert_eq!(c.settings, Settings::default());
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        assert_eq!(c.curve_tick(), Ok(None));
        assert_eq!(c.apply(0), Ok(()));
        assert_eq!(c.restore(), Ok(()));
        assert!(!c.sync_firmware_owned());
        assert_eq!(c.read_state(), Settings { restore_kb_lighting: false, ..Settings::default() });
        assert!(c.read_sensors().is_empty() && c.read_fan_duty(Sensor::CpuFan).is_none());
        assert_eq!(c.gpu_mode_setting(), None);
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn detect_machine_without_gpu_fans_or_lighting() {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((GetGamingFanBehavior, 0x8), 0x0);
        hw.replies.borrow_mut().insert((GetGamingFanBehavior, 0x10), 0x0);
        for z in 0..KB_ZONES {
            hw.replies.borrow_mut().insert((GetGamingRgbKb, 1 << z), 0x1);
        }
        let caps = Capabilities::detect(&hw, pt515());
        assert_eq!((caps.fan_slots, caps.zones), (0b1, 0));
        assert!(caps.has_group(FanGroup::Cpu) && !caps.has_group(FanGroup::Gpu));
        assert!(!caps.kb_effects);
        assert!(caps.turbo_led && caps.turbo_flag && caps.gpu_oc && caps.coolboost);
        hw.take();
        let mut c = Controller::new(hw, caps, Settings::default());
        assert_eq!(c.set_fan_mode(FanGroup::Gpu, FanMode::Max), Err(Error::NotPresent("fan")));
        assert_eq!(c.set_fan_pct(FanGroup::Gpu, 10), Err(Error::NotPresent("fan")));
        assert_eq!(c.set_kb(KbBacklight::default()), Err(Error::NotPresent("keyboard lighting")));
        assert_eq!(c.set_zone_color(0, Rgb::default()), Err(Error::NotPresent("keyboard zone")));
        // Turbo and Balanced drive the CPU fan alone.
        c.set_turbo(true).unwrap();
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, 0x1 | (0b10 << 16))));
        c.set_balanced(true).unwrap();
        let sets = c.hw.sets();
        assert!(sets.contains(&(SetGamingFanBehavior, 0x1 | (0b11 << 16))));
        let speeds: Vec<_> = sets.into_iter().filter(|(m, _)| *m == SetGamingFanSpeed).collect();
        assert_eq!(speeds, vec![(SetGamingFanSpeed, fan_speed_input(0, 27).unwrap())]);
        assert_eq!(c.curve_status(), "Fans: CPU 27% (77 °C)");
        // Restoring skips the missing lighting.
        c.restore().unwrap();
        assert!(c.hw.byte_calls.borrow().is_empty());
    }

    #[test]
    fn gpu_fans_follow_cpu_temperature_without_gpu_sensor() {
        let mut c = ctl();
        c.caps.sensors.retain(|&s| s != Sensor::GpuTemp);
        // Would force Auto if it were read.
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0xA01), 0x1);
        temp(&c, 80);
        c.set_balanced(true).unwrap();
        assert!(!c.curve_fell_back_to_auto);
        assert_eq!(c.tracks.map(|t| t.pct()), [32, 32]);
    }

    #[test]
    fn turbo_on_a_machine_with_fans_only() {
        let mut c = ctl();
        (c.caps.turbo_led, c.caps.turbo_flag, c.caps.gpu_oc) = (false, false, false);
        c.set_turbo(true).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_MAX)]);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
        assert_eq!(c.hw.take(), []);
        c.set_turbo(false).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
    }

    #[test]
    fn setting_the_current_value_makes_no_calls() {
        let (mut c, calls) = eco_ctl();
        c.set_fan_mode(FanGroup::Cpu, FanMode::Auto).unwrap();
        c.set_fan_pct(FanGroup::Gpu, 50).unwrap();
        c.set_gpu_oc(GpuOc::Normal).unwrap();
        c.set_turbo(false).unwrap();
        c.set_balanced(false).unwrap();
        assert_eq!(c.set_eco(false), Ok(None));
        c.set_coolboost(false).unwrap();
        c.set_lcd_overdrive(true).unwrap();
        c.set_win_key(true).unwrap();
        c.set_boot_animation(true).unwrap();
        c.set_kb_timeout(120).unwrap();
        c.set_usb_charge(0).unwrap();
        c.set_kb(KbBacklight::default()).unwrap();
        c.set_zone_color(2, Rgb::ACER_CYAN).unwrap();
        assert_eq!(c.settings, Settings::default());
        // Same Custom speed while it is live.
        c.settings.fan_mode[0] = FanMode::Custom;
        c.set_fan_pct(FanGroup::Cpu, 50).unwrap();
        assert_eq!(c.hw.take(), []);
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn range_limits_accept_the_maximum_and_refuse_beyond() {
        let mut c = ctl();
        c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
        c.hw.take();
        c.set_fan_pct(FanGroup::Cpu, 100).unwrap();
        assert_eq!(c.hw.sets(), [(SetGamingFanSpeed, 0x6401)], "the speed alone");
        let kb = KbBacklight {
            effect: KbEffect::Wave,
            speed: KB_MAX_SPEED,
            brightness: KB_MAX_BRIGHTNESS,
            ..KbBacklight::default()
        };
        c.set_kb(kb).unwrap();
        assert_eq!(c.hw.byte_calls.borrow().last().unwrap()[..3], [3, 9, 100]);
        c.hw.take();
        assert_eq!(c.set_fan_pct(FanGroup::Cpu, u8::MAX), Err(Error::Range("fan speed")));
        for secs in [1, 29, 31, 121, u8::MAX] {
            assert_eq!(c.set_kb_timeout(secs), Err(Error::Range("backlight timeout")), "{secs}");
        }
        for floor in [5, 31, 40, u8::MAX] {
            assert_eq!(c.set_usb_charge(floor), Err(Error::Range("USB charging floor")), "{floor}");
        }
        assert_eq!(c.set_kb(KbBacklight { speed: u8::MAX, ..kb }), Err(Error::Range("lighting speed")));
        assert_eq!((c.settings.fan_pct[0], c.settings.kb), (100, kb));
        assert_eq!((c.settings.kb_timeout, c.settings.usb_charge), (120, 0));
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn zone_index_limits_and_failures() {
        let mut c = ctl();
        c.caps.zones = 0b1111;
        c.set_zone_color(3, Rgb::new(0xFF, 0, 0)).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingRgbKb, 0xFF08)]);
        c.set_zone_color(3, Rgb::new(0xFF, 0, 0)).unwrap();
        assert_eq!(c.hw.take(), []);
        assert_eq!(c.set_zone_color(KB_ZONES, Rgb::default()), Err(Error::NotPresent("keyboard zone")));
        assert_eq!(c.set_zone_color(usize::MAX, Rgb::default()), Err(Error::NotPresent("keyboard zone")));
        *c.hw.wmi_down.borrow_mut() = true;
        assert!(matches!(c.set_zone_color(0, Rgb::new(1, 2, 3)), Err(Error::Wmi(_))));
        assert_eq!(c.settings.zones[0], Rgb::ACER_CYAN);
    }

    #[test]
    fn every_setter_rolls_back_when_the_firmware_refuses() {
        type Setter = fn(&mut Controller<Mock>) -> Result<()>;
        // Each changes a value the firmware does not hold yet, so it has to write.
        let cases: [(Method, Setter); 12] = [
            (ApgeSetFunction, |c| c.set_coolboost(true)),
            (SetGamingProfile, |c| c.set_lcd_overdrive(false)),
            (SetGamingProfile, |c| c.set_win_key(true)),
            (SetGamingMiscSetting, |c| c.set_boot_animation(true)),
            (ApgeSetFunction, |c| c.set_kb_timeout(30)),
            (ApgeSetFunction, |c| c.set_usb_charge(20)),
            (SetGamingMiscSetting, |c| c.set_gpu_oc(GpuOc::Faster)),
            (SetGamingFanBehavior, |c| c.set_fan_mode(FanGroup::Gpu, FanMode::Max)),
            (SetGamingLed, |c| c.set_turbo(true)),
            (SetGamingFanBehavior, |c| c.set_balanced(true)),
            (SetGamingFanBehavior, |c| c.set_eco(true).map(drop)),
            (SetGamingKbBacklight, |c| c.set_kb(KbBacklight { effect: KbEffect::Neon, ..KbBacklight::default() })),
        ];
        let refusals = [
            (0x1, FirmwareError::Unsupported),
            (0x2, FirmwareError::InvalidParam),
            (0xE2, FirmwareError::Status(0xE2)),
        ];
        for (i, (method, change)) in cases.into_iter().enumerate() {
            for (status, err) in refusals {
                let mut c = ctl();
                c.settings = c.read_state();
                let (settings, firmware) = (c.settings.clone(), c.hw.replies.borrow().clone());
                *c.hw.fail.borrow_mut() = Some((method, status));
                assert_eq!(change(&mut c), Err(Error::Hw(method, err)), "case {i}, status {status:#x}");
                assert_eq!(c.settings, settings, "case {i}, status {status:#x}");
                assert_eq!(*c.hw.replies.borrow(), firmware, "case {i}, status {status:#x}");
            }
            let mut c = ctl();
            c.settings = c.read_state();
            let settings = c.settings.clone();
            *c.hw.wmi_down.borrow_mut() = true;
            assert!(matches!(change(&mut c), Err(Error::Wmi(_))), "case {i}");
            assert_eq!(c.settings, settings, "case {i}");
        }
    }

    #[test]
    fn turbo_rejected_midway_leaves_firmware_as_it_was() {
        let mut c = ctl();
        let firmware = c.hw.replies.borrow().clone();
        *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x2));
        assert!(c.set_turbo(true).is_err());
        // LED and turbo flag were switched on, then back off; the GPU level was never raised.
        assert_eq!(*c.hw.replies.borrow(), firmware);
        assert!(!c.hw.sets().iter().any(|&(m, i)| m == SetGamingMiscSetting && i & 0xFF == 5));
    }

    #[test]
    fn keyboard_change_refused_at_a_zone_is_rolled_back() {
        let mut c = ctl();
        c.settings.restore_kb_lighting = false;
        let before = c.settings.clone();
        c.hw.replies.borrow_mut().insert((SetGamingRgbKb, 0xC7AE_0002), 0x2);
        let kb = KbBacklight { brightness: 50, ..KbBacklight::default() };
        assert_eq!(c.set_kb(kb), Err(Error::Hw(SetGamingRgbKb, FirmwareError::InvalidParam)));
        assert_eq!(c.settings, before);
        // The rollback sent the old payload again.
        assert_eq!(c.hw.byte_calls.borrow().last().unwrap()[2], 100);
    }

    #[test]
    fn power_gate_boundaries_and_repeats() {
        let mut g = PowerGate::default();
        // (on AC, battery, changed, allowed afterwards)
        let steps = [
            (true, Some(30), false, true),
            (true, Some(30), false, true),
            (true, Some(29), true, false),
            (true, Some(29), false, false),
            (true, Some(30), false, false),
            (true, Some(39), false, false),
            (true, Some(40), true, true),
            (true, Some(40), false, true),
            (false, Some(100), true, false),
            (false, Some(100), false, false),
            (false, None, false, false),
            (true, Some(100), true, true),
            (true, Some(0), true, false),
            (true, None, true, true),
            (false, None, true, false),
            (true, Some(40), true, true),
        ];
        for (i, (on_ac, battery, changed, allowed)) in steps.into_iter().enumerate() {
            assert_eq!(g.update(on_ac, battery), changed, "step {i}");
            assert_eq!(g.allowed(), allowed, "step {i}");
        }
    }

    #[test]
    fn turbo_kept_down_to_30_percent_and_not_resumed_by_charging() {
        let mut c = ctl();
        c.set_turbo(true).unwrap();
        assert_eq!(c.on_power(true, Some(30)), Ok(None));
        assert!(c.settings.turbo);
        assert_eq!(c.on_power(true, Some(29)), Ok(Some("Turbo stopped: on battery or low battery")));
        assert!(!c.settings.turbo);
        assert_eq!(c.set_turbo(true), Err(Error::NeedsAc));
        assert_eq!(c.on_power(true, Some(39)), Ok(None));
        c.hw.take();
        assert_eq!(c.on_power(true, Some(40)), Ok(Some("Overclocking resumed")));
        assert!(!c.settings.turbo);
        assert_eq!(c.hw.sets(), []);
        assert_eq!(c.set_turbo(true), Ok(()));
    }

    #[test]
    fn battery_change_during_eco_keeps_eco_and_its_limits() {
        let (mut c, calls) = eco_ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        c.set_eco(true).unwrap();
        c.hw.take();
        assert_eq!(c.on_power(false, Some(80)), Ok(Some("Overclocking paused: on battery or low battery")));
        assert_eq!(c.on_power(true, Some(80)), Ok(Some("Overclocking resumed")));
        assert!(c.settings.eco);
        assert_eq!(c.settings.gpu_oc, GpuOc::Faster);
        // The GPU stays Normal under Eco either way; fans and limits are untouched.
        assert_eq!(c.hw.sets(), []);
        assert_eq!(*calls.borrow(), vec![(true, 1000)]);
    }

    #[test]
    fn battery_change_during_balanced_pauses_only_the_gpu() {
        let mut c = ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        c.set_balanced(true).unwrap();
        c.hw.take();
        c.on_power(false, Some(80)).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x005)]);
        assert!(c.settings.balanced);
        c.on_power(true, Some(80)).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x105)]);
    }

    #[test]
    fn turbo_button_on_battery_keeps_eco() {
        let (mut c, calls) = eco_ctl();
        c.set_eco(true).unwrap();
        c.on_power(false, Some(80)).unwrap();
        c.hw.take();
        // The button flips the firmware flag and GPU level anyway.
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2200);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::RefusedOnBattery));
        assert!(c.settings.eco && !c.settings.turbo);
        let sets = c.hw.sets();
        assert!(sets.contains(&(SetGamingMiscSetting, 0x001)) && sets.contains(&(SetGamingMiscSetting, 0x005)));
        assert!(sets.contains(&(SetGamingFanBehavior, ALL_CUSTOM)));
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
    }

    #[test]
    fn unreadable_turbo_flag_leaves_the_active_mode_alone() {
        let (mut c, calls) = eco_ctl();
        c.set_eco(true).unwrap();
        c.hw.take();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x2);
        assert_eq!(c.poll_turbo_button(), Err(Error::Hw(GetGamingMiscSetting, FirmwareError::InvalidParam)));
        *c.hw.wmi_down.borrow_mut() = true;
        assert!(matches!(c.poll_turbo_button(), Err(Error::Wmi(_))));
        *c.hw.wmi_down.borrow_mut() = false;
        assert!(c.settings.eco && !c.settings.turbo);
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(c.hw.sets(), []);
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Mode {
        Turbo,
        Balanced,
        Eco,
    }

    fn set_mode(c: &mut Controller<Mock>, m: Mode, on: bool) -> Result<()> {
        match m {
            Mode::Turbo => c.set_turbo(on),
            Mode::Balanced => c.set_balanced(on),
            Mode::Eco => c.set_eco(on).map(drop),
        }
    }

    /// Turbo LED, turbo flag and GPU level bits the firmware holds.
    fn turbo_firmware(c: &Controller<Mock>) -> [u64; 3] {
        let r = c.hw.replies.borrow();
        [r[&(GetGamingLed, 1)], r[&(GetGamingMiscSetting, 1)], r[&(GetGamingMiscSetting, 5)] & 0xF00]
    }

    #[test]
    fn every_mode_switch_leaves_exactly_one_mode_on() {
        use Mode::*;
        let last_fans =
            |sets: &[(Method, u64)]| sets.iter().rev().find(|(m, _)| *m == SetGamingFanBehavior).map(|s| s.1);
        for from in [Turbo, Balanced, Eco] {
            for to in [Turbo, Balanced, Eco] {
                let case = format!("{from:?} -> {to:?}");
                let (mut c, calls) = eco_ctl();
                let limits_on = || calls.borrow().last().is_some_and(|&(on, _)| on);
                set_mode(&mut c, from, true).unwrap();
                set_mode(&mut c, to, true).unwrap();
                let modes = |c: &Controller<Mock>| [c.settings.turbo, c.settings.balanced, c.settings.eco];
                assert_eq!(modes(&c), [to == Turbo, to == Balanced, to == Eco], "{case}");
                assert_eq!(limits_on(), to == Eco, "{case}");
                assert_eq!(last_fans(&c.hw.sets()), Some(if to == Turbo { ALL_MAX } else { ALL_CUSTOM }), "{case}");
                let turbo = if to == Turbo { [0x100, 0x100, 0x200] } else { [0; 3] };
                assert_eq!(turbo_firmware(&c), turbo, "{case}");
                // Off again: back to the user's own fans and GPU level.
                set_mode(&mut c, to, false).unwrap();
                assert_eq!(modes(&c), [false; 3], "{case}");
                assert!(!limits_on(), "{case}");
                assert_eq!(last_fans(&c.hw.sets()), Some(ALL_AUTO), "{case}");
                assert_eq!(turbo_firmware(&c), [0; 3], "{case}");
            }
        }
    }

    #[test]
    fn turning_an_inactive_mode_off_does_not_end_the_active_one() {
        let (mut c, calls) = eco_ctl();
        c.set_eco(true).unwrap();
        c.hw.take();
        c.set_turbo(false).unwrap();
        c.set_balanced(false).unwrap();
        assert!(c.settings.eco);
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn eco_stays_when_windows_refuses_to_lift_its_limits() {
        let (mut c, _) = eco_ctl();
        c.set_eco(true).unwrap();
        let calls = Calls::default();
        c.limiter = Box::new(RecLimiter { calls: calls.clone(), fail: true, note: None });
        let (settings, tracks) = (c.settings.clone(), c.tracks);
        c.hw.take();
        assert!(matches!(c.set_eco(false), Err(Error::Os(_))));
        assert!(matches!(c.toggle_eco(), Err(Error::Os(_))));
        assert!(matches!(c.set_turbo(true), Err(Error::Os(_))));
        assert!(matches!(c.set_balanced(true), Err(Error::Os(_))));
        assert!(matches!(c.set_fan_mode(FanGroup::Cpu, FanMode::Max), Err(Error::Os(_))));
        assert!(matches!(c.set_gpu_oc(GpuOc::Faster), Err(Error::Os(_))));
        assert_eq!(c.settings, settings);
        assert_eq!(c.tracks, tracks);
        assert_eq!(c.hw.sets(), []);
        assert_eq!(*calls.borrow(), vec![(false, 1000); 6]);
    }

    #[test]
    fn firmware_failure_while_leaving_eco_puts_its_limits_back() {
        type Leave = fn(&mut Controller<Mock>) -> Result<()>;
        let cases: [Leave; 4] = [
            |c| c.set_eco(false).map(drop),
            |c| c.set_turbo(true),
            |c| c.set_balanced(true),
            |c| c.set_fan_mode(FanGroup::Cpu, FanMode::Max),
        ];
        for (i, leave) in cases.into_iter().enumerate() {
            let (mut c, calls) = eco_ctl();
            c.set_eco(true).unwrap();
            let (settings, tracks) = (c.settings.clone(), c.tracks);
            *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x2));
            assert_eq!(leave(&mut c), Err(Error::Hw(SetGamingFanBehavior, FirmwareError::InvalidParam)), "case {i}");
            assert_eq!(c.settings, settings, "case {i}");
            assert_eq!(c.tracks, tracks, "case {i}");
            assert_eq!(*calls.borrow(), vec![(true, 1000), (false, 1000), (true, 1000)], "case {i}");
        }
    }

    #[test]
    fn gpu_level_choice_leaves_turbo_and_balanced() {
        let mut c = ctl();
        c.set_turbo(true).unwrap();
        c.hw.take();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        assert!(!c.settings.turbo);
        let sets = c.hw.sets();
        assert_eq!(sets.first(), Some(&(SetGamingLed, TURBO_LED_OFF)));
        assert_eq!(sets.last(), Some(&(SetGamingMiscSetting, 0x105)));
        c.set_balanced(true).unwrap();
        c.hw.take();
        // Even the level it already has.
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        assert!(!c.settings.balanced);
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
    }

    #[test]
    fn fan_percentage_during_a_curve_mode_is_stored_not_sent() {
        let mut c = ctl();
        c.settings.fan_mode[0] = FanMode::Custom;
        c.set_balanced(true).unwrap();
        c.hw.take();
        c.set_fan_pct(FanGroup::Cpu, 90).unwrap();
        assert!(c.settings.balanced);
        assert_eq!(c.settings.fan_pct[0], 90);
        let user = (SetGamingFanSpeed, fan_speed_input(0, 90).unwrap());
        assert!(!speeds(&c).contains(&user));
        c.set_balanced(false).unwrap();
        assert!(speeds(&c).contains(&user));
    }

    #[test]
    fn curve_starts_fans_exactly_at_the_start_temperature() {
        let mut c = ctl();
        temp(&c, 60);
        gpu_temp(&c, 60);
        c.set_balanced(true).unwrap();
        assert_eq!(c.tracks.map(|t| t.pct()), [10, 10]);
        let want: Vec<_> = [0, 3, 4].map(|slot| (SetGamingFanSpeed, fan_speed_input(slot, 10).unwrap())).into();
        assert_eq!(speeds(&c), want);
        let mut c = ctl();
        temp(&c, 59);
        gpu_temp(&c, 59);
        c.set_balanced(true).unwrap();
        assert_eq!(c.tracks.map(|t| t.pct()), [0, 0]);
    }

    #[test]
    fn curve_stops_fans_only_below_the_hysteresis_edge() {
        let mut c = ctl();
        temp(&c, 60);
        gpu_temp(&c, 40);
        c.set_balanced(true).unwrap();
        c.hw.take();
        // Start minus `STOP_HYSTERESIS`: the smoothed temperature never gets below it.
        temp(&c, 57);
        for _ in 0..30 {
            assert_eq!(c.curve_tick(), Ok(None));
        }
        assert_eq!(c.tracks[0].pct(), 10);
        assert_eq!(c.hw.sets(), []);
        temp(&c, 56);
        for _ in 0..10 {
            c.curve_tick().unwrap();
        }
        assert_eq!(c.tracks[0].pct(), 0);
        assert_eq!(speeds(&c), vec![(SetGamingFanSpeed, 0x0001)]);
    }

    #[test]
    fn curve_reacts_at_once_from_the_fast_threshold() {
        let mut c = ctl();
        temp(&c, 50);
        gpu_temp(&c, 50);
        c.set_balanced(true).unwrap();
        c.hw.take();
        // Just below: smoothed, still under the start temperature.
        temp(&c, 89);
        assert_eq!(c.curve_tick(), Ok(None));
        temp(&c, 90);
        assert!(c.curve_tick().unwrap().is_some());
        assert_eq!(c.tracks[0].pct(), 85);
        // Hottest plausible reading.
        temp(&c, 125);
        c.curve_tick().unwrap();
        assert_eq!(
            speeds(&c),
            vec![
                (SetGamingFanSpeed, fan_speed_input(0, 85).unwrap()),
                (SetGamingFanSpeed, fan_speed_input(0, 100).unwrap())
            ]
        );
        temp(&c, 126);
        c.curve_tick().unwrap();
        assert!(c.curve_fell_back_to_auto);
    }

    #[test]
    fn one_unreadable_group_sends_all_fans_to_auto() {
        let mut c = ctl();
        c.set_balanced(true).unwrap();
        c.hw.take();
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0xA01), 0x1);
        assert_eq!(c.curve_tick(), Ok(Some("Fans on Auto (temperature unreadable)".into())));
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
        assert_eq!(c.effective_fan_mode(FanGroup::Cpu), FanMode::Auto);
    }

    #[test]
    fn curve_resumes_all_fans_when_both_temperatures_return() {
        let mut c = ctl();
        c.set_balanced(true).unwrap();
        c.hw.take();
        temp(&c, 0);
        gpu_temp(&c, 0);
        c.curve_tick().unwrap();
        for _ in 0..3 {
            assert_eq!(c.curve_tick(), Ok(None));
        }
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
        temp(&c, 80);
        gpu_temp(&c, 80);
        assert!(c.curve_tick().unwrap().is_some());
        let sets = c.hw.sets();
        assert_eq!(sets[0], (SetGamingFanBehavior, ALL_CUSTOM));
        assert_eq!(sets[1..].iter().filter(|(m, _)| *m == SetGamingFanSpeed).count(), 3);
        assert!(!c.curve_fell_back_to_auto);
    }

    #[test]
    fn curve_mode_started_without_temperatures_runs_on_auto() {
        let mut c = ctl();
        temp(&c, 0);
        c.set_balanced(true).unwrap();
        assert!(c.settings.balanced && c.curve_fell_back_to_auto);
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
        assert_eq!(c.curve_status(), "Fans on Auto (temperature unreadable)");
        temp(&c, 70);
        assert!(c.curve_tick().unwrap().is_some());
        assert_eq!(c.hw.sets()[0], (SetGamingFanBehavior, ALL_CUSTOM));
    }

    #[test]
    fn curve_tick_without_a_curve_mode_reads_nothing() {
        let mut c = ctl();
        assert_eq!(c.curve_tick(), Ok(None));
        c.set_turbo(true).unwrap();
        c.hw.take();
        assert_eq!(c.curve_tick(), Ok(None));
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn read_state_with_dead_wmi_gives_safe_defaults() {
        let mut c = ctl();
        c.settings.usb_charge = 20;
        let settings = c.settings.clone();
        *c.hw.wmi_down.borrow_mut() = true;
        assert_eq!(c.read_state(), Settings { restore_kb_lighting: false, ..Settings::default() });
        assert!(!c.sync_firmware_owned());
        assert_eq!(c.settings, settings);
    }

    #[test]
    fn read_state_keeps_defaults_for_single_failed_reads() {
        let c = ctl();
        {
            let mut r = c.hw.replies.borrow_mut();
            // First GPU fan does not answer: the second (Max) stands for the group.
            r.insert((GetGamingFanBehavior, 0x8), 0x1);
            r.insert((GetGamingFanBehavior, 0x10), 0x2_0000);
            r.insert((GetGamingRgbKb, 0x1), 0xE1);
            r.insert((GetGamingRgbKb, 0x2), 0xFF00);
            r.insert((GetGamingMiscSetting, 5), 0x1);
            r.insert((ApgeGetFunction, USB_CHARGE_GET), 0xE2);
            // Flag unreadable: not Turbo, even with the LED on.
            r.insert((GetGamingMiscSetting, 1), 0x1);
            r.insert((GetGamingLed, 1), 0x100);
        }
        let s = c.read_state();
        assert!(!s.turbo);
        assert_eq!(s.fan_mode, [FanMode::Auto, FanMode::Max]);
        assert_eq!(s.zones[..3], [Rgb::ACER_CYAN, Rgb::new(0xFF, 0, 0), Rgb::ACER_CYAN]);
        assert_eq!((s.gpu_oc, s.usb_charge), (GpuOc::Normal, 0));
        assert!(s.lcd_overdrive && !s.restore_kb_lighting);
    }

    #[test]
    fn apply_nothing_makes_no_calls() {
        let mut c = ctl();
        c.settings.turbo = true;
        c.settings.coolboost = true;
        c.apply(0).unwrap();
        assert_eq!(c.hw.take(), []);
    }

    #[test]
    fn restore_stops_at_the_first_refused_part() {
        let mut c = ctl();
        c.settings.turbo = true;
        c.settings.coolboost = true;
        *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x1));
        assert_eq!(c.restore(), Err(Error::Hw(SetGamingFanBehavior, FirmwareError::Unsupported)));
        assert_eq!(
            c.hw.sets(),
            vec![(SetGamingLed, TURBO_LED_ON), (SetGamingMiscSetting, 0x101), (SetGamingFanBehavior, ALL_MAX)]
        );
    }

    #[test]
    fn restore_completes_turbo_without_touching_a_flag_already_on() {
        let mut c = ctl();
        c.settings.turbo = true;
        c.hw.replies.borrow_mut().insert((GetGamingLed, 1), 0x100);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2200);
        c.restore().unwrap();
        let sets = c.hw.sets();
        assert_eq!(sets[0], (SetGamingFanBehavior, ALL_MAX));
        assert!(!sets.iter().any(|(m, _)| matches!(m, SetGamingLed | SetGamingMiscSetting)), "{sets:?}");
    }

    #[test]
    fn exit_under_turbo_touches_nothing_and_refused_limits_still_free_the_fans() {
        let mut c = ctl();
        c.set_turbo(true).unwrap();
        c.hw.take();
        c.release_modes_on_exit();
        assert!(c.settings.turbo);
        assert_eq!(c.hw.take(), []);
        let (mut c, _) = eco_ctl();
        c.set_eco(true).unwrap();
        c.limiter = Box::new(RecLimiter { calls: Calls::default(), fail: true, note: None });
        c.hw.take();
        c.release_modes_on_exit();
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
    }

    // Suspected bugs: state is committed before a write that can fail, and the next call compares
    // against that state, so the failed write is never retried.

    #[test]
    fn failed_fall_back_to_auto_is_retried() {
        let mut c = ctl();
        temp(&c, 50);
        gpu_temp(&c, 48);
        c.set_balanced(true).unwrap();
        temp(&c, 0);
        *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x2));
        assert!(c.curve_tick().is_err());
        *c.hw.fail.borrow_mut() = None;
        c.hw.take();
        c.curve_tick().unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingFanBehavior, ALL_AUTO)]);
    }

    #[test]
    fn failed_return_from_auto_is_retried() {
        let mut c = ctl();
        c.set_balanced(true).unwrap();
        temp(&c, 0);
        c.curve_tick().unwrap();
        temp(&c, 80);
        *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x2));
        assert!(c.curve_tick().is_err());
        *c.hw.fail.borrow_mut() = None;
        c.hw.take();
        c.curve_tick().unwrap();
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, ALL_CUSTOM)));
    }

    #[test]
    fn failed_curve_speed_write_is_retried() {
        let mut c = ctl();
        temp(&c, 50);
        gpu_temp(&c, 48);
        c.set_balanced(true).unwrap();
        temp(&c, 95);
        *c.hw.fail.borrow_mut() = Some((SetGamingFanSpeed, 0x2));
        assert!(c.curve_tick().is_err());
        *c.hw.fail.borrow_mut() = None;
        c.hw.take();
        c.curve_tick().unwrap();
        assert_eq!(speeds(&c), vec![(SetGamingFanSpeed, fan_speed_input(0, 100).unwrap())]);
    }

    #[test]
    fn failed_turbo_button_completion_is_retried() {
        let mut c = ctl();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        *c.hw.fail.borrow_mut() = Some((SetGamingFanBehavior, 0x2));
        assert!(c.poll_turbo_button().is_err());
        *c.hw.fail.borrow_mut() = None;
        c.hw.take();
        c.poll_turbo_button().unwrap();
        assert!(c.hw.sets().contains(&(SetGamingFanBehavior, ALL_MAX)));
    }

    #[test]
    fn turbo_button_with_stuck_eco_limits_keeps_modes_exclusive() {
        let (mut c, _) = eco_ctl();
        c.set_eco(true).unwrap();
        c.limiter = Box::new(RecLimiter { calls: Calls::default(), fail: true, note: None });
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        assert!(c.poll_turbo_button().is_err());
        assert!(!(c.settings.turbo && c.settings.eco), "Turbo and Eco both on");
    }

    #[test]
    fn failed_turbo_button_undo_on_battery_is_retried() {
        let mut c = ctl();
        c.on_power(false, Some(80)).unwrap();
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
        *c.hw.fail.borrow_mut() = Some((SetGamingMiscSetting, 0x2));
        assert!(c.poll_turbo_button().is_err());
        assert!(!c.settings.turbo);
        *c.hw.fail.borrow_mut() = None;
        c.hw.take();
        assert_eq!(c.poll_turbo_button(), Ok(TurboButton::RefusedOnBattery));
        assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x001)));
    }

    #[test]
    fn failed_power_change_write_is_retried() {
        let mut c = ctl();
        c.set_gpu_oc(GpuOc::Faster).unwrap();
        *c.hw.fail.borrow_mut() = Some((SetGamingMiscSetting, 0x2));
        assert!(c.on_power(false, Some(80)).is_err());
        *c.hw.fail.borrow_mut() = None;
        c.hw.take();
        c.on_power(false, Some(80)).unwrap();
        assert_eq!(c.hw.sets(), vec![(SetGamingMiscSetting, 0x005)]);
    }
}
