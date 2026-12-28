//! Bit-level encoding of Acer's BIOS WMI interface: the `ROOT\WMI` classes
//! `AcerGamingFunction` (fans, sensors, Turbo, lighting, misc settings) and `APGeAction`
//! (CoolBoost, keyboard backlight timeout, power-off USB charging).
//!
//! Derived from PredatorSense v3.0.3136 (PSSvc.exe / PSAdminAgent.exe) and checked
//! on a Predator Triton 500 (PT515-51). Almost every method takes one packed integer
//! (`gmInput` / `uiInput`) and returns one (`gmOutput` / `uiOutput`) whose low byte is a
//! status code; see `check`. This module is pure: it only builds and decodes the integers,
//! `wmi` sends them and `controller` decides what to send.

use std::fmt;
use std::ops::RangeInclusive;

/// A firmware method. `name` and `class` give its WMI identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Method {
    SetGamingProfile,
    GetGamingProfile,
    SetGamingLed,
    GetGamingLed,
    GetGamingSysInfo,
    SetGamingRgbKb,
    GetGamingRgbKb,
    SetGamingFanBehavior,
    GetGamingFanBehavior,
    SetGamingFanSpeed,
    GetGamingFanSpeed,
    SetGamingKbBacklight,
    GetGamingKbBacklight,
    SetGamingMiscSetting,
    GetGamingMiscSetting,
    /// `GetGamingFanTable`: byte 1 is the table last chosen (0 never set, 1 standard, 2 faster, 3
    /// fastest; `OpenSense`, `OpenPredator`). Only shown in the detect report.
    GetGamingFanTable,
    /// `GetGamingLEDBehavior` / `SetGamingLEDBehavior`: lid or keyboard logo effect (2023+ models).
    GetGamingLedBehavior,
    SetGamingLedBehavior,
    /// `GetGamingLEDColor` / `SetGamingLEDColor`: logo colour and brightness.
    GetGamingLedColor,
    SetGamingLedColor,
    /// `APGeAction.GetFunction` (CoolBoost, keyboard backlight timeout, ...).
    ApgeGetFunction,
    /// `APGeAction.SetFunction`.
    ApgeSetFunction,
    /// `BatteryControl.GetBatteryHealthControlStatus`: several parameters, see `arg_names`.
    GetBatteryHealthControlStatus,
    /// `BatteryControl.SetBatteryHealthControl`.
    SetBatteryHealthControl,
    /// `BatteryControl.GetBatteryFunctionData`: Acer Adaptive Charging state and learned window.
    GetBatteryFunctionData,
    /// `BatteryControl.GetBattInfoInterface`: one Smart Battery value, see `BATTERY_CYCLES`.
    GetBattInfoInterface,
}

/// One input of a multi-parameter method (`Backend::call_args`). The WMI layer converts it to the
/// CIM type the method's signature declares.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Arg {
    /// An integer parameter (uint8 ... uint64).
    Int(u64),
    /// A `uint8[]` parameter.
    Bytes(Vec<u8>),
}

impl Method {
    /// Number of variants (size of per-method caches).
    pub const COUNT: usize = 26;

    /// WMI method name, exactly as the class declares it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Method::SetGamingProfile => "SetGamingProfile",
            Method::GetGamingProfile => "GetGamingProfile",
            Method::SetGamingLed => "SetGamingLED",
            Method::GetGamingLed => "GetGamingLED",
            Method::GetGamingSysInfo => "GetGamingSysInfo",
            Method::SetGamingRgbKb => "SetGamingRgbKb",
            Method::GetGamingRgbKb => "GetGamingRgbKb",
            Method::SetGamingFanBehavior => "SetGamingFanBehavior",
            Method::GetGamingFanBehavior => "GetGamingFanBehavior",
            Method::SetGamingFanSpeed => "SetGamingFanSpeed",
            Method::GetGamingFanSpeed => "GetGamingFanSpeed",
            Method::SetGamingKbBacklight => "SetGamingKBBacklight",
            Method::GetGamingKbBacklight => "GetGamingKBBacklight",
            Method::SetGamingMiscSetting => "SetGamingMiscSetting",
            Method::GetGamingMiscSetting => "GetGamingMiscSetting",
            Method::GetGamingFanTable => "GetGamingFanTable",
            Method::GetGamingLedBehavior => "GetGamingLEDBehavior",
            Method::SetGamingLedBehavior => "SetGamingLEDBehavior",
            Method::GetGamingLedColor => "GetGamingLEDColor",
            Method::SetGamingLedColor => "SetGamingLEDColor",
            Method::ApgeGetFunction => "GetFunction",
            Method::ApgeSetFunction => "SetFunction",
            Method::GetBatteryHealthControlStatus => "GetBatteryHealthControlStatus",
            Method::SetBatteryHealthControl => "SetBatteryHealthControl",
            Method::GetBatteryFunctionData => "GetBatteryFunctionData",
            Method::GetBattInfoInterface => "GetBattInfoInterface",
        }
    }

    /// WMI class (ROOT\WMI) that implements the method.
    #[must_use]
    pub const fn class(self) -> &'static str {
        match self {
            Method::ApgeGetFunction | Method::ApgeSetFunction => "APGeAction",
            Method::GetBatteryHealthControlStatus
            | Method::SetBatteryHealthControl
            | Method::GetBatteryFunctionData
            | Method::GetBattInfoInterface => "BatteryControl",
            _ => "AcerGamingFunction",
        }
    }

    /// Input and output parameter names, in signature order (the MOF's `WmiDataId` order). The
    /// CIM type of each is read from the class at run time: the same method takes uint32 on one
    /// firmware and uint64 on another (`SetGamingRgbKb` from WMI 2.86 on).
    #[must_use]
    pub const fn arg_names(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Method::ApgeGetFunction | Method::ApgeSetFunction => (&["uiInput"], &["uiOutput"]),
            Method::GetBatteryHealthControlStatus => {
                (&["uBatteryNo", "uFunctionQuery", "uReserved"], &["uFunctionList", "uReturn", "uFunctionStatus"])
            }
            Method::SetBatteryHealthControl => {
                (&["uBatteryNo", "uFunctionMask", "uFunctionStatus", "uReservedIn"], &["uReturn", "uReservedOut"])
            }
            Method::GetBatteryFunctionData => {
                (&["uFunctionMask", "uReservedIn"], &["uReturnCode", "uBACStatus", "uBACStartTime", "uBACStopTime"])
            }
            Method::GetBattInfoInterface => (&["uBatteryInfoIndex", "uBatteryNo"], &["uReturn"]),
            _ => (&["gmInput"], &["gmOutput"]),
        }
    }

    /// Names of the first input and first output parameter (the single-value methods).
    #[must_use]
    pub const fn params(self) -> (&'static str, &'static str) {
        let (ins, outs) = self.arg_names();
        (ins[0], outs[0])
    }

    /// Position in `0..COUNT`, for array-backed caches.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// Non-zero status byte returned by the firmware. `APGeAction` methods also use their own codes
/// (e.g. 0xE2), which end up in `Status`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareError {
    /// Status 1: the laptop does not have this function.
    Unsupported,
    /// Status 2: the function exists but refused this input.
    InvalidParam,
    /// Any other status code.
    Status(u8),
}

impl fmt::Display for FirmwareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FirmwareError::Unsupported => f.write_str("not supported by this model"),
            FirmwareError::InvalidParam => f.write_str("invalid parameter"),
            FirmwareError::Status(s) => write!(f, "firmware status {s:#04x}"),
        }
    }
}

/// Byte `n` of a firmware value, counting from the least significant byte.
#[must_use]
pub const fn byte(value: u64, n: usize) -> u8 {
    value.to_le_bytes()[n]
}

/// `x` rounded to the nearest integer and clamped to `0..=255`.
#[must_use]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to the u8 range first"
)]
pub fn round_to_u8(x: f32) -> u8 {
    x.round().clamp(0.0, 255.0) as u8
}

/// Split a method's output (`gmOutput` / `uiOutput`) into status and payload (`output >> 8`).
///
/// # Errors
/// `Unsupported` (status 1), `InvalidParam` (status 2) or `Status` for any other non-zero status
/// byte.
pub fn check(output: u64) -> Result<u64, FirmwareError> {
    match byte(output, 0) {
        0 => Ok(output >> 8),
        1 => Err(FirmwareError::Unsupported),
        2 => Err(FirmwareError::InvalidParam),
        s => Err(FirmwareError::Status(s)),
    }
}

// ---------------------------------------------------------------- sensors

/// Temperatures outside this range (°C) are not real readings.
pub const VALID_TEMP_C: RangeInclusive<u16> = 1..=125;
/// Fan speeds above this (RPM) are not real readings.
pub const MAX_FAN_RPM: u16 = 12000;

/// A `GetGamingSysInfo` sensor; the discriminant is its sensor id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sensor {
    CpuTemp = 0x01,
    CpuFan = 0x02,
    SysTemp = 0x03,
    GpuFan = 0x06,
    Fan3 = 0x09,
    GpuTemp = 0x0A,
}

impl Sensor {
    /// Every known sensor, in display order (temperatures first).
    pub const ALL: [Sensor; 6] =
        [Sensor::CpuTemp, Sensor::GpuTemp, Sensor::SysTemp, Sensor::CpuFan, Sensor::GpuFan, Sensor::Fan3];

    /// `GetGamingSysInfo` input: sensor id in bits 8..16, command 1 (read) in bits 0..8.
    #[must_use]
    pub const fn input(self) -> u64 {
        ((self as u64) << 8) | 1
    }

    /// Fan-behavior slot of a fan sensor.
    #[must_use]
    pub const fn slot(self) -> Option<u32> {
        match self {
            Sensor::CpuFan => Some(0),
            Sensor::GpuFan => Some(3),
            Sensor::Fan3 => Some(4),
            _ => None,
        }
    }

    /// `list` (the output of `GetGamingSysInfo(SENSOR_LIST_GET)`) has other sensors but not this
    /// one. False when the firmware gives no list.
    #[must_use]
    pub fn missing_from(self, list: u64) -> bool {
        let bits = check(list).unwrap_or(0) >> 16;
        bits != 0 && bits & (1 << (self as u32 - 1)) == 0
    }

    /// Temperature (°C) rather than fan speed (RPM).
    #[must_use]
    pub const fn is_temp(self) -> bool {
        matches!(self, Sensor::CpuTemp | Sensor::SysTemp | Sensor::GpuTemp)
    }

    /// `GetGamingSysInfo` input of the fan's duty cycle in percent, a separate sensor id that
    /// PredatorSense reads next to each RPM (`MainWindow.get_fan_info_data`, `data_Rate_pool`).
    #[must_use]
    pub const fn duty_input(self) -> Option<u64> {
        let id = match self {
            Sensor::CpuFan => 0x0C,
            Sensor::GpuFan => 0x10,
            Sensor::Fan3 => 0x11,
            _ => return None,
        };
        Some((id << 8) | 1)
    }

    /// Name shown in the window and the status report.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Sensor::CpuTemp => "CPU",
            Sensor::GpuTemp => "GPU",
            Sensor::SysTemp => "System",
            Sensor::CpuFan => "CPU fan",
            Sensor::GpuFan => "GPU fan",
            Sensor::Fan3 => "Fan 3",
        }
    }
}

/// `GetGamingSysInfo` input for the list of supported sensors: bit n of bits 24.. = sensor id n + 1.
pub const SENSOR_LIST_GET: u64 = 0;

/// `GetGamingSysInfo` input for a sensor no laptop has (id 4). Firmware that refuses it can be
/// trusted when it answers another one.
pub const SENSOR_ABSENT_GET: u64 = 0x0401;

/// `GetGamingSysInfo` input for the power state; byte 5 of the answer is 1 while the adapter and
/// battery are strong enough for the higher operating modes (`PredatorSense` 5, `OpenSense`).
pub const POWER_STATE_GET: u64 = 2;

/// `GetGamingSysInfo(POWER_STATE_GET)`: the higher operating modes are allowed.
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_battery_boost(output: u64) -> Result<bool, FirmwareError> {
    check(output).map(|v| byte(v, 4) == 1)
}

/// `GetFunction` input for the kind of adapter (byte 1: 0 none, 1 barrel, 4 USB-C). Only for laptops
/// with `AcerSmbios::reports_adapter`: on the PT515-51 it makes the firmware write to address 0.
pub const ADAPTER_GET: u64 = 0x0A;
/// The answer for a USB-C charger.
pub const ADAPTER_USB_C: u8 = 4;

/// Reading is a 16-bit value (°C or RPM) right above the status byte.
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_sensor(output: u64) -> Result<u16, FirmwareError> {
    check(output).map(|v| (v & 0xFFFF) as u16)
}

/// Fan duty cycle, 0..=100 %.
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_duty(output: u64) -> Result<Option<u8>, FirmwareError> {
    decode_sensor(output).map(|v| u8::try_from(v).ok().filter(|&p| p <= 100))
}

/// Format a reading for display, rejecting values no real sensor produces. `duty` is shown after
/// a fan's RPM.
#[must_use]
pub fn format_sensor(s: Sensor, value: Option<u16>, duty: Option<u8>) -> String {
    match value {
        // Windows powers an unused NVIDIA GPU down, and the firmware then reads 0.
        Some(0) if s == Sensor::GpuTemp => format!("{}: asleep", s.label()),
        Some(v) if s.is_temp() && VALID_TEMP_C.contains(&v) => format!("{}: {} °C", s.label(), v),
        Some(v) if !s.is_temp() && v <= MAX_FAN_RPM => match duty {
            Some(d) => format!("{}: {} RPM, {}%", s.label(), v, d),
            None => format!("{}: {} RPM", s.label(), v),
        },
        _ => format!("{}: --", s.label()),
    }
}

// ---------------------------------------------------------------- fans

/// Fan behavior of one slot; the discriminant is the firmware's 2-bit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanMode {
    /// The firmware's own curve.
    Auto = 1,
    /// Full speed.
    Max = 2,
    /// Fixed speed set with `SetGamingFanSpeed`.
    Custom = 3,
}

impl FanMode {
    /// Decode the low 2 bits. 0 is a slot without a fan, or one never set, which runs on Auto
    /// (AN515-58 after a cold start).
    #[must_use]
    pub const fn from_bits(b: u64) -> Option<FanMode> {
        match b & 3 {
            1 => Some(FanMode::Auto),
            2 => Some(FanMode::Max),
            3 => Some(FanMode::Custom),
            _ => None,
        }
    }

    /// Parse the settings-file name (`as_str`).
    #[must_use]
    pub fn parse(s: &str) -> Option<FanMode> {
        match s {
            "auto" => Some(FanMode::Auto),
            "max" => Some(FanMode::Max),
            "custom" => Some(FanMode::Custom),
            _ => None,
        }
    }

    /// Lower-case name used in the settings file and status messages.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            FanMode::Auto => "auto",
            FanMode::Max => "max",
            FanMode::Custom => "custom",
        }
    }
}

/// A fan group as PredatorSense exposes it: one CPU group, one GPU group (which may hold two fans).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanGroup {
    Cpu,
    Gpu,
}

impl FanGroup {
    /// Both groups, in `index` order.
    pub const ALL: [FanGroup; 2] = [FanGroup::Cpu, FanGroup::Gpu];

    /// Fan-behavior slots belonging to this group (slot n = bit n of the bitmap).
    #[must_use]
    pub const fn slots(self) -> &'static [u32] {
        match self {
            FanGroup::Cpu => &[0],
            FanGroup::Gpu => &[3, 4],
        }
    }

    /// Index into per-group arrays (`Settings::fan_mode`, `fan_pct`, ...): CPU 0, GPU 1.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Short name for the window and status messages.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            FanGroup::Cpu => "CPU",
            FanGroup::Gpu => "GPU",
        }
    }
}

/// Fan-behavior slots probed for a fan (slots `0..FAN_SLOTS`).
pub const FAN_SLOTS: u32 = 8;

/// `SetGamingFanBehavior` input: bitmap of slots in bits 0..16, 2-bit mode per slot at bit 16 + 2*slot.
/// `present` masks out slots this machine does not have.
#[must_use]
pub fn fan_behavior_input(items: &[(FanGroup, FanMode)], present: u32) -> u64 {
    let mut bitmap = 0u64;
    let mut modes = 0u64;
    for &(group, mode) in items {
        for &slot in group.slots() {
            if present & (1 << slot) == 0 {
                continue;
            }
            bitmap |= 1 << slot;
            modes |= (mode as u64) << (2 * slot);
        }
    }
    bitmap | (modes << 16)
}

/// GetGamingFanBehavior(1 << slot) -> mode of that slot, `None` when it has no fan or was never set.
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_fan_mode(slot: u32, output: u64) -> Result<Option<FanMode>, FirmwareError> {
    check(output).map(|v| FanMode::from_bits(v >> (2 * slot)))
}

/// `SetGamingFanSpeed` / `GetGamingFanSpeed` fan id: slot + 1. Probed on a PT515-51: ids 1 (CPU,
/// slot 0), 4 and 5 (the two GPU-side fans, slots 3 and 4) exist; every other id is unsupported.
#[must_use]
pub const fn fan_speed_id(slot: u32) -> u64 {
    slot as u64 + 1
}

/// Firmware Custom % -> duty % the fan really runs at (duty sensors, settled), measured on the
/// PT515-51 by stepping every slot through the Custom values. The firmware value is not a duty
/// cycle: the response is roughly quadratic, and the GPU fans run a few points lower than the CPU
/// fan. The GPU's 20 % point is estimated from the CPU fan's shape (the run stopped at 30 % on
/// temperature).
/// Points are `(firmware %, duty %)`.
const CPU_FAN_DUTY: [(u8, u8); 10] =
    [(0, 0), (20, 7), (30, 13), (40, 19), (50, 28), (60, 35), (70, 46), (80, 62), (90, 78), (100, 100)];
const GPU_FAN_DUTY: [(u8, u8); 10] =
    [(0, 0), (20, 6), (30, 11), (40, 16), (50, 22), (60, 31), (70, 41), (80, 55), (90, 74), (100, 100)];

/// Slot 0 is the CPU fan; every other slot is a GPU-side fan.
fn fan_duty_table(slot: u32) -> &'static [(u8, u8)] {
    if slot == 0 {
        &CPU_FAN_DUTY
    } else {
        &GPU_FAN_DUTY
    }
}

/// Linear interpolation through a table rising in both columns; `inverse` reads it right to left.
fn interpolate(table: &[(u8, u8)], x: u8, inverse: bool) -> u8 {
    let point = |p: (u8, u8)| if inverse { (p.1, p.0) } else { p };
    let mut prev = point(table[0]);
    for &p in &table[1..] {
        let (x1, y1) = point(p);
        if x <= x1 {
            let (x0, y0) = prev;
            let f = f32::from(x - x0) / f32::from(x1 - x0);
            return round_to_u8(f32::from(y0) + f * (f32::from(y1) - f32::from(y0)));
        }
        prev = (x1, y1);
    }
    prev.1
}

/// Firmware Custom % that makes the fan in `slot` run at `duty` %.
#[must_use]
pub fn firmware_fan_pct(slot: u32, duty: u8) -> u8 {
    interpolate(fan_duty_table(slot), duty.min(100), true)
}

/// Duty % the fan in `slot` runs at for a firmware Custom % (for converting old settings).
#[must_use]
pub fn fan_duty_of(slot: u32, firmware_pct: u8) -> u8 {
    interpolate(fan_duty_table(slot), firmware_pct.min(100), false)
}

/// `SetGamingFanSpeed` input: fan id in bits 0..8, firmware Custom % in bits 8..16. `duty` is the
/// duty cycle wanted, converted through the measured response.
#[must_use]
pub fn fan_speed_input(slot: u32, duty: u8) -> Option<u64> {
    (duty <= 100).then(|| fan_speed_id(slot) | (u64::from(firmware_fan_pct(slot, duty)) << 8))
}

/// `SetGamingFanSpeed` input with `duty` sent as is, on every model but the PT515-51, whose
/// calibration applies to nothing else (PreySense and OpenSense send it this way everywhere).
#[must_use]
pub fn fan_speed_direct_input(slot: u32, duty: u8) -> Option<u64> {
    (duty <= 100).then(|| fan_speed_id(slot) | (u64::from(duty) << 8))
}

// ---------------------------------------------------------------- turbo / misc settings

/// `SetGamingLED` input that turns the Turbo LED on (LED id 1, state in bits 16..).
pub const TURBO_LED_ON: u64 = 0x1_0001;
/// `SetGamingLED` input that turns the Turbo LED off.
pub const TURBO_LED_OFF: u64 = 0x0_0001;
/// `GetGamingLED` input for the Turbo LED.
pub const TURBO_LED_ID: u64 = 0x1;

/// GetGamingLED(1) -> Turbo LED state (bits 0..2 of payload, 1 = on).
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_turbo_led(output: u64) -> Result<bool, FirmwareError> {
    check(output).map(|v| v & 3 == 1)
}

/// Index of a Get/SetGamingMiscSetting value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiscSetting {
    /// Firmware turbo flag toggled together with the Turbo LED.
    Turbo = 1,
    /// GPU mode (MUX): 1 hybrid, 2 discrete only; takes effect after a restart.
    GpuMode = 2,
    /// The PH717-71's sliding keyboard, 1 = open.
    KeyboardOpen = 3,
    /// GPU overclock level (0 normal, 1 faster, 2 turbo; the PH717-71 also reads 3).
    GpuOc = 5,
    /// Boot (POST) animation and sound, 1 = on (`CommonFunction.Set_Post_AnimationSound`;
    /// `PSAdminAgent` keeps it as `post_animation_support`). From interface 2.96 also 2 (animation on,
    /// muted) and 3 (animation off, sound on), see `decode_boot_animation`.
    BootAnimation = 6,
    /// GPU modes offered: bit 0 Hybrid, bit 1 Discrete, bit 2 Automatic. Absent on older firmware.
    GpuModeCapability = 9,
    /// Operating modes offered: bit n set = mode value n (see `OpTransport::Misc`).
    OpModeCapability = 10,
    /// Current operating mode (see `OpTransport::Misc`).
    OpMode = 11,
    /// Fn lock: 1 = F1-F12 first, 2 = media keys first (AN515-58's BIOS, OpenSense).
    FnLock = 15,
}

/// Misc setting 6 as "the animation is shown". `sound_apart`: interface 2.96 or later, which also
/// has the values 2 and 3.
#[must_use]
pub const fn decode_boot_animation(v: u8, sound_apart: bool) -> Option<bool> {
    match v {
        0 | 1 => Some(v == 1),
        2 | 3 if sound_apart => Some(v == 2),
        _ => None,
    }
}

/// Display MUX setting, as PredatorSense's "Discrete GPU only" checkbox
/// (`CommonFunction.Set_System_GPUMode` / `Get_GPUMode_Support`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuMode {
    /// Optimus: the Intel GPU drives the screen, NVIDIA renders on demand.
    Hybrid = 1,
    /// The NVIDIA GPU drives the screen directly; the Intel GPU is switched off.
    Discrete = 2,
    /// The firmware picks (newer models; misc 2 value 3 in PredatorSense 5 and OpenSense).
    Auto = 3,
}

impl GpuMode {
    /// Decode misc setting 2; anything but 1, 2 or 3 means the switch is not supported.
    #[must_use]
    pub const fn from_u8(v: u8) -> Option<GpuMode> {
        match v {
            1 => Some(GpuMode::Hybrid),
            2 => Some(GpuMode::Discrete),
            3 => Some(GpuMode::Auto),
            _ => None,
        }
    }

    /// Name shown in the window.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            GpuMode::Hybrid => "Hybrid (Optimus)",
            GpuMode::Discrete => "Discrete only",
            GpuMode::Auto => "Automatic",
        }
    }
}

/// `SetGamingMiscSetting` status some firmware returns for an accepted GPU mode change (OpenSense
/// `AcerDevice`): not an error.
pub const GPU_MODE_ACCEPTED: u8 = 8;

// ---------------------------------------------------------------- operating modes

/// A firmware operating mode (power and thermal profile), by meaning. Laptops from about 2022 have
/// these instead of a Turbo flag; each transport numbers them differently (`OpTransport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpMode {
    Quiet,
    Balanced,
    Performance,
    Turbo,
    /// Battery-only power saving.
    Eco,
    /// Acer's stronger Auto fan curve, a mode of its own on the APGe transport.
    CoolBoost,
}

impl OpMode {
    /// Every mode.
    pub const ALL: [OpMode; 6] =
        [OpMode::Quiet, OpMode::Balanced, OpMode::Performance, OpMode::Turbo, OpMode::Eco, OpMode::CoolBoost];

    /// Name shown in the window, and in the settings file in lower case.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            OpMode::Quiet => "Quiet",
            OpMode::Balanced => "Balanced",
            OpMode::Performance => "Performance",
            OpMode::Turbo => "Turbo",
            OpMode::Eco => "Eco",
            OpMode::CoolBoost => "CoolBoost",
        }
    }
}

/// How a laptop's operating modes are read and written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpTransport {
    /// Misc setting 11 holds the current mode and misc 10 the offered ones (bit n = mode value n):
    /// Quiet 0, Balanced 1, Performance 4, Turbo 5, Eco 6. Compal and Quanta firmware from WMI
    /// 2.86 on (PredatorSense 5 `0x14000d8e6`, OpenSense `AcerProtocol`).
    Misc,
    /// `APGeAction` function 7: `GetFunction(0x207)` byte 1 is the current mode,
    /// `SetFunction(7 | mode << 16)` switches: Normal 0, CoolBoost 1, Silent 2, Performance 3,
    /// Turbo 4 (Quick Access `SystemUsage`, OpenSense).
    Apge,
    /// The EC HID interface of 2025+ models (`hid::ec_hid`), whose values depend on the offered
    /// modes; `mode`, `value` and `set_input` don't apply.
    EcHid,
}

impl OpTransport {
    /// `(mode, value)` pairs of this transport.
    const fn table(self) -> &'static [(OpMode, u8)] {
        match self {
            OpTransport::Misc => &[
                (OpMode::Quiet, 0),
                (OpMode::Balanced, 1),
                (OpMode::Performance, 4),
                (OpMode::Turbo, 5),
                (OpMode::Eco, 6),
            ],
            OpTransport::Apge => &[
                (OpMode::Balanced, 0),
                (OpMode::CoolBoost, 1),
                (OpMode::Quiet, 2),
                (OpMode::Performance, 3),
                (OpMode::Turbo, 4),
            ],
            OpTransport::EcHid => &[],
        }
    }

    /// The mode a firmware value means, if any.
    #[must_use]
    pub fn mode(self, value: u8) -> Option<OpMode> {
        // Some Quanta firmware reports Balanced as 2; it is never sent.
        let value = if self == OpTransport::Misc && value == MISC_BALANCED_ALIAS { 1 } else { value };
        self.table().iter().find(|(_, v)| *v == value).map(|(m, _)| *m)
    }

    /// The firmware value of `mode`, if this transport has it.
    #[must_use]
    pub fn value(self, mode: OpMode) -> Option<u8> {
        self.table().iter().find(|(m, _)| *m == mode).map(|(_, v)| *v)
    }

    /// Input that switches to `mode` (`SetGamingMiscSetting` or `SetFunction`).
    #[must_use]
    pub fn set_input(self, mode: OpMode) -> Option<u64> {
        let v = self.value(mode)?;
        Some(match self {
            OpTransport::Misc => misc_input(MiscSetting::OpMode, v),
            OpTransport::Apge => 7 | (u64::from(v) << 16),
            OpTransport::EcHid => return None,
        })
    }
}

/// Misc 11 value that also means Balanced (PHN16-73 class firmware). It only shows that the setting
/// exists when misc 10 lists modes.
pub const MISC_BALANCED_ALIAS: u8 = 2;

/// The operating modes a power source allows on the WMI transports, as Acer's app offers them: on
/// battery Eco, Quiet and Balanced; on the adapter without `boost` (a weak adapter or a low battery)
/// Quiet and Balanced. The firmware itself takes every mode.
#[must_use]
pub fn op_modes_for_power(offered: &[OpMode], on_ac: bool, boost: bool) -> Vec<OpMode> {
    let allowed = |m: &OpMode| match m {
        OpMode::Quiet | OpMode::Balanced => true,
        OpMode::Eco => !on_ac || boost,
        _ => on_ac && boost,
    };
    offered.iter().copied().filter(allowed).collect()
}

/// Modes offered by misc 10's mask (bit n = mode value n), in `OpTransport::Misc` order.
#[must_use]
pub fn misc_modes_offered(mask: u8) -> Vec<OpMode> {
    OpTransport::Misc.table().iter().filter(|(_, v)| mask & (1 << v) != 0).map(|(m, _)| *m).collect()
}

/// Modes offered by `GetFunction(7)`'s output. Where the bitmap sits depends on the gaming-interface
/// version (Quick Access `SystemUsage::GetFanStatus`): before 2.62 only CoolBoost (byte 1 == 1);
/// 2.62-2.75 bits 0-1 of byte 2 (CoolBoost, Silent); from 2.76 (or unknown) byte 2 with bit 0
/// CoolBoost, 1 Silent, 2 Performance, 3 Turbo. Normal (Balanced) comes with any other mode.
#[must_use]
pub fn apge_modes_offered(output: u64, version: Option<(u8, u8)>) -> Vec<OpMode> {
    if byte(output, 0) != 0 {
        return Vec::new();
    }
    let bits = match version {
        Some(v) if v < (2, 62) => u8::from(byte(output, 1) == 1),
        Some(v) if v < (2, 76) => byte(output, 2) & 0b11,
        _ => byte(output, 2) & 0b1111,
    };
    let mut modes = Vec::new();
    if bits & 0b1110 != 0 {
        modes.push(OpMode::Balanced);
    }
    let flagged = [(0, OpMode::CoolBoost), (1, OpMode::Quiet), (2, OpMode::Performance), (3, OpMode::Turbo)];
    modes.extend(flagged.iter().filter(|(bit, _)| bits & (1 << bit) != 0).map(|(_, m)| *m));
    modes
}

/// The mode the mode key switches to, in PredatorSense 5's order: on AC Balanced, Performance,
/// Turbo, Quiet and around; on battery Balanced and Eco (Quiet when there is no Eco). Modes the
/// laptop doesn't offer are skipped; `None` when it offers none of them.
#[must_use]
pub fn next_op_mode(current: Option<OpMode>, offered: &[OpMode], on_ac: bool) -> Option<OpMode> {
    let order: &[OpMode] = if on_ac {
        &[OpMode::Balanced, OpMode::Performance, OpMode::Turbo, OpMode::Quiet]
    } else if offered.contains(&OpMode::Eco) {
        &[OpMode::Balanced, OpMode::Eco]
    } else {
        &[OpMode::Balanced, OpMode::Quiet]
    };
    let cycle: Vec<OpMode> = order.iter().copied().filter(|m| offered.contains(m)).collect();
    let next = current.and_then(|c| cycle.iter().position(|m| *m == c)).map_or(0, |i| i + 1);
    cycle.get(next % cycle.len().max(1)).copied()
}

// ---------------------------------------------------------------- battery and logo

/// `BatteryControl.GetBatteryHealthControlStatus` inputs: battery 1, query 1, 2 reserved bytes.
#[must_use]
pub fn battery_status_args() -> [Arg; 3] {
    [Arg::Int(1), Arg::Int(1), Arg::Bytes(vec![0, 0])]
}

/// Charge limit (health mode, 80 %) from the status outputs `[uFunctionList]`, `uReturn[2]`,
/// `uFunctionStatus[5]`: `Some(on)` when health mode (bit 0 of the list) is supported and every
/// `uReturn` byte is 0 (Care Center `BatteryElementCtl`, OpenSense `BatteryProtocol`).
#[must_use]
pub fn decode_battery_limit(outs: &[Vec<u64>]) -> Option<BatteryHealth> {
    let [list, ret, status] = outs else { return None };
    let list = *list.first()?;
    (list & 1 != 0 && ret.iter().all(|&r| r == 0)).then(|| BatteryHealth {
        limit: status.first() == Some(&1),
        calibrating: list & 2 != 0 && status.get(1) == Some(&1),
    })
}

/// What `GetBatteryHealthControlStatus` reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BatteryHealth {
    /// Charging stops at 80 %.
    pub limit: bool,
    /// A battery calibration (started in Acer Care Center) is running.
    pub calibrating: bool,
}

/// `GetBattInfoInterface` index of the charge-cycle count: the Smart Battery command number. Unknown
/// indexes may answer nonsense with status 0, so only listed ones are asked.
pub const BATTERY_CYCLES: u64 = 0x17;

/// `GetBattInfoInterface` index of the battery temperature, in tenths of a kelvin.
pub const BATTERY_TEMPERATURE: u64 = 0x08;

/// `GetBattInfoInterface` index of the battery's design capacity.
pub const BATTERY_DESIGN: u64 = 0x18;

/// `GetBattInfoInterface` inputs: the value's index, battery 1.
#[must_use]
pub const fn battery_info_args(index: u64) -> [Arg; 2] {
    [Arg::Int(index), Arg::Int(1)]
}

/// The value in `GetBattInfoInterface`'s `uReturn`: low word, when the high word (status) is 0.
#[must_use]
pub fn decode_battery_info(outs: &[Vec<u64>]) -> Option<u16> {
    let v = *outs.first()?.first()?;
    u16::try_from(v).ok()
}

/// `BatteryControl.SetBatteryHealthControl` inputs switching the charge limit: battery 1, mask 1
/// (health mode), status, 5 reserved bytes.
#[must_use]
pub fn battery_limit_args(on: bool) -> [Arg; 4] {
    [Arg::Int(1), Arg::Int(1), Arg::Int(u64::from(on)), Arg::Bytes(vec![0; 5])]
}

/// Lid or keyboard logo effect (`SetGamingLEDBehavior` value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogoEffect {
    Off,
    Static,
    Breathing,
    Neon,
}

impl LogoEffect {
    /// All effects, in combo-box order.
    pub const ALL: [LogoEffect; 4] = [LogoEffect::Off, LogoEffect::Static, LogoEffect::Breathing, LogoEffect::Neon];

    /// Name shown in the window.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            LogoEffect::Off => "Off",
            LogoEffect::Static => "Static",
            LogoEffect::Breathing => "Breathing",
            LogoEffect::Neon => "Neon",
        }
    }

    /// Settings-file value (the combo index).
    #[must_use]
    pub const fn from_u8(v: u8) -> Option<LogoEffect> {
        match v {
            0 => Some(LogoEffect::Off),
            1 => Some(LogoEffect::Static),
            2 => Some(LogoEffect::Breathing),
            3 => Some(LogoEffect::Neon),
            _ => None,
        }
    }
}

/// `SetGamingLEDColor` input: logo 1, colour (none for Neon, which has its own), brightness 0-100,
/// speed 1-5 (Acer's default 3, also sent for Static) (`AcerECLightbarController.dll` `0x180014a4c`,
/// OpenSense `LogoProtocol`). Off is brightness 0.
#[must_use]
pub fn logo_color_input(c: Rgb, effect: LogoEffect) -> u64 {
    let brightness: u64 = if effect == LogoEffect::Off { 0 } else { 100 };
    let c = if effect == LogoEffect::Neon { Rgb::new(0, 0, 0) } else { c };
    1 | (u64::from(c.r) << 8) | (u64::from(c.g) << 16) | (u64::from(c.b) << 24) | (brightness << 32) | (3 << 40)
}

/// `SetGamingLEDBehavior` input: logo 1, behavior Static 1, Breathing 3, Neon 4 (Off stays Static).
#[must_use]
pub const fn logo_behavior_input(effect: LogoEffect) -> u64 {
    let b = match effect {
        LogoEffect::Off | LogoEffect::Static => 1,
        LogoEffect::Breathing => 3,
        LogoEffect::Neon => 4,
    };
    1 | (b << 16)
}

/// `GetGamingLEDBehavior` input probing the logo.
pub const LOGO_ID: u64 = 1;

/// `GetGamingLED` input of the EC light bar (its layout is in bytes 5-8 or 5-12 of the answer).
pub const LIGHT_BAR_ID: u64 = 0x10;

/// `GetFunction` input reporting Dust Defender support: byte 3 from interface 2.62 on. Older firmware
/// starts it with another value, which only Acer's code has, so it isn't offered there.
pub const DUST_DEFENDER_GET: u64 = 0x107;

/// `SetFunction` input starting Dust Defender: the fans run backwards for a while to blow dust out,
/// then the firmware stops them by itself (there is no stop command). PredatorSense 5's QA agent
/// `AcerWMI::SetFanControl(1)` and OpenSense `DustDefenderStartInput` agree.
pub const DUST_DEFENDER_START: u64 = 0x107;

/// `SetFunction` status meaning the firmware can't start Dust Defender now (Acer logs "EC Bypass
/// Request", OpenSense calls it busy).
pub const DUST_DEFENDER_BUSY: u8 = 0xE5;

/// `GetFunction` input reporting whether Dust Defender is running (byte 3 = 1).
pub const DUST_DEFENDER_STATUS: u64 = 0x307;

/// `GetFunction(0x307)`: Dust Defender running (byte 3 of the output is 1).
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_dust_defender_running(output: u64) -> Result<bool, FirmwareError> {
    check(output).map(|v| byte(v, 2) == 1)
}

// ---------------------------------------------------------------- EC light bar

/// One EC light bar from `GetGamingLED(0x10)`: its id bit (front 1, left 2, right 4, rear 8), which
/// `SetGamingRgbKb` and the on/off array use, and its zone count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LightBar {
    pub id: u8,
    pub zones: u8,
}

/// The light bars in a `GetGamingLED(0x10)` `gmOutput` array (`AcerECLightbarController.dll`
/// `0x18001f9c0` and the bar constructors; OpenSense `LightBarProtocol.DecodeLayout`). Bars are in
/// bytes 5-8, one per bar, or from interface 2.91 (`wide`) in bytes 5-12, two per bar. Each byte holds
/// four 2-bit fields; every field that is not `11` is a zone. A bar whose bytes are all 0 is absent
/// (Acer's narrow check; OpenSense applies it to both layouts, which this follows: the reading of
/// Acer's wide check, "absent when either byte is 0xFF", would hide every bar of up to 4 zones).
#[must_use]
pub fn decode_light_bars(out: &[u8], wide: bool) -> Vec<LightBar> {
    let zones_in = |b: u8| (0..4u8).map(|f| u8::from((b >> (2 * f)) & 3 != 3)).sum::<u8>();
    let per = if wide { 2 } else { 1 };
    (0..4u8)
        .filter_map(|i| {
            let at = 5 + usize::from(i) * per;
            let bytes = out.get(at..at + per)?;
            let zones: u8 = bytes.iter().map(|&b| zones_in(b)).sum();
            (bytes.iter().any(|&b| b != 0) && zones > 0).then_some(LightBar { id: 1 << i, zones })
        })
        .collect()
}

/// `SetGamingLED` input lighting the bars below interface 2.86. It is the same for every bar and
/// can't switch zones off (byte 6 `0xF5`: zones 0-1 on, the rest unchanged).
pub const LIGHT_BAR_ON_LEGACY: u64 = 0xFFF5_0000_0000_0010;

/// `SetGamingLED` byte array switching every zone of `bar` on or off, from interface 2.86 (Acer
/// `SetLightBarOnOff286` / `291`, OpenSense `OnOffArray`): byte 0 = 0x10, the bars' fields from byte 6
/// (one byte each, 12 bytes; from 2.91 two bytes each, 16 bytes), field `01` on and `00` off, the
/// fields of zones it doesn't have `11` (Compal firmware refuses the array otherwise) and the other
/// bars `0xFF` (unchanged).
#[must_use]
pub fn light_bar_switch(bar: LightBar, on: bool, wide: bool) -> Vec<u8> {
    let per = if wide { 2 } else { 1 };
    let mut v = vec![0u8; if wide { 16 } else { 12 }];
    v[0] = 0x10;
    v[6..6 + 4 * per].fill(0xFF);
    let max_zones: u8 = if wide { 8 } else { 4 };
    let zones = 0..bar.zones.min(max_zones);
    let fields = zones.fold(u16::MAX, |w, z| w & !(3 << (2 * z)) | u16::from(on) << (2 * z));
    let i = 6 + per * bar.id.trailing_zeros() as usize;
    v[i..i + per].copy_from_slice(&fields.to_le_bytes()[..per]);
    v
}

/// `SetGamingRgbKb` input for one light-bar zone (`zone` from 1): `[0]` = 0 (a keyboard zone puts
/// its bit there), RGB in bytes 1-3, the bar id in byte 4, the zone bit in byte 5 (Acer
/// `SetLightBarColors` `0x180007220`, OpenSense `ZoneColorInput`).
#[must_use]
pub fn light_bar_color_input(bar: LightBar, zone: u8, c: Rgb) -> u64 {
    (u64::from(c.r) << 8)
        | (u64::from(c.g) << 16)
        | (u64::from(c.b) << 24)
        | (u64::from(bar.id) << 32)
        | (1u64 << (39 + u32::from(zone)))
}

/// Light-bar effect, as PredatorSense 5 offers it for the EC bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightBarEffect {
    Off,
    Static,
    Breathing,
    Neon,
    Wave,
    Twinkling,
    // The rear bar with the Infinity Mirror has these instead of Twinkling.
    Snake,
    Lightning,
    Stack,
    MotionPoint,
    ZoomIn,
}

impl LightBarEffect {
    /// All effects; the index is the settings-file value.
    pub const ALL: [LightBarEffect; 11] = [
        LightBarEffect::Off,
        LightBarEffect::Static,
        LightBarEffect::Breathing,
        LightBarEffect::Neon,
        LightBarEffect::Wave,
        LightBarEffect::Twinkling,
        LightBarEffect::Snake,
        LightBarEffect::Lightning,
        LightBarEffect::Stack,
        LightBarEffect::MotionPoint,
        LightBarEffect::ZoomIn,
    ];

    /// The effects of `bars`, in combo-box order. A rear bar with 5 or more zones is the Infinity
    /// Mirror (PredatorSense 5, OpenSense).
    #[must_use]
    pub fn offered(bars: &[LightBar]) -> Vec<LightBarEffect> {
        let mirror = bars.iter().any(|b| b.id == 8 && b.zones >= 5);
        let hidden = |e: &LightBarEffect| if mirror { *e == LightBarEffect::Twinkling } else { e.wire() > 7 };
        LightBarEffect::ALL.into_iter().filter(|e| !hidden(e)).collect()
    }

    /// Name shown in the window.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            LightBarEffect::Off => "Off",
            LightBarEffect::Static => "Static",
            LightBarEffect::Breathing => "Breathing",
            LightBarEffect::Neon => "Neon",
            LightBarEffect::Wave => "Wave",
            LightBarEffect::Twinkling => "Twinkling",
            LightBarEffect::Snake => "Snake",
            LightBarEffect::Lightning => "Lightning",
            LightBarEffect::Stack => "Stack",
            LightBarEffect::MotionPoint => "Motion point",
            LightBarEffect::ZoomIn => "Zoom in",
        }
    }

    /// Decode the settings-file value.
    #[must_use]
    pub fn from_u8(v: u8) -> Option<LightBarEffect> {
        LightBarEffect::ALL.get(usize::from(v)).copied()
    }

    /// Effect id in byte 0 of the light-bar record (Off and Static are sent as static colours).
    #[must_use]
    pub const fn wire(self) -> u8 {
        match self {
            LightBarEffect::Off | LightBarEffect::Static => 0,
            LightBarEffect::Breathing => 1,
            LightBarEffect::Neon => 2,
            LightBarEffect::Wave => 3,
            LightBarEffect::Twinkling => 7,
            LightBarEffect::Snake => 9,
            LightBarEffect::Lightning => 10,
            LightBarEffect::Stack => 11,
            LightBarEffect::MotionPoint => 12,
            LightBarEffect::ZoomIn => 13,
        }
    }

    /// The effect uses the chosen colour (Neon and Wave cycle through colours by themselves).
    #[must_use]
    pub const fn takes_color(self) -> bool {
        !matches!(self, LightBarEffect::Off | LightBarEffect::Neon | LightBarEffect::Wave)
    }
}

/// Light-bar speed sent with effects (Acer's range 1-5, default 3).
pub const LIGHT_BAR_SPEED: u8 = 3;

/// `SetGamingKBBacklight` record for the light bar (Acer `SetMode` `0x180007990`): effect, speed
/// 1-5, brightness 0-100, direction (1 left to right), RGB, then `[8]=3 [9]=2` (byte 9 selects the
/// light bar; the keyboard uses 1). Static colours send effect 0 with only the brightness.
#[must_use]
pub fn light_bar_record(effect: u8, speed: u8, brightness: u8, c: Rgb) -> [u8; 16] {
    let mut r = [0u8; 16];
    r[..10].copy_from_slice(&[effect, speed, brightness.min(100), 0, 1, c.r, c.g, c.b, 3, 2]);
    r
}

// ---------------------------------------------------------------- adaptive charging

/// Acer Adaptive Charging: on or off, and the daily window the firmware learned (hours and
/// minutes; an hour of 24 or more means it is still learning).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdaptiveCharging {
    pub on: bool,
    pub start: (u8, u8),
    pub stop: (u8, u8),
}

/// `GetBatteryFunctionData` inputs: function mask 1 (adaptive charging), 3 reserved values.
#[must_use]
pub fn adaptive_charging_args() -> [Arg; 2] {
    [Arg::Int(1), Arg::Bytes(vec![0; 3])]
}

/// `GetBatteryFunctionData` outputs `uReturnCode`, `uBACStatus`, `uBACStartTime`, `uBACStopTime` (Care
/// Center `OnGetBatteryAdaptiveChargingPacket`): the code is 0, or 1 on laptops without the feature,
/// whose other outputs are 0 too; status 1 on, 0 off, 0xFF error; each time is `[hour, minute]`, or
/// one integer with the hour in its low byte.
#[must_use]
pub fn decode_adaptive_charging(outs: &[Vec<u64>]) -> Option<AdaptiveCharging> {
    let [code, status, start, stop] = outs else { return None };
    if code.is_empty() || code.iter().any(|&c| c != 0) {
        return None;
    }
    let status = status.first()? & 0xFF;
    let time = |v: &[u64]| match v {
        [h, m, ..] => Some((byte(*h, 0), byte(*m, 0))),
        [w] => Some((byte(*w, 0), byte(*w, 1))),
        [] => None,
    };
    if status == 0xFF {
        return None;
    }
    Some(AdaptiveCharging { on: status == 1, start: time(start)?, stop: time(stop)? })
}

/// GPU mode the machine is running in, from the display adapters Windows sees: in Hybrid the
/// integrated GPU is on (Intel, PCI vendor 8086, or AMD, 1002, next to an NVIDIA one, 10DE); in
/// Discrete only the firmware hides it.
pub fn running_gpu_mode<S: AsRef<str>>(adapter_ids: &[S]) -> GpuMode {
    let vendor = |id: &str| adapter_ids.iter().any(|a| a.as_ref().to_ascii_uppercase().starts_with(id));
    if vendor("PCI\\VEN_8086") || (vendor("PCI\\VEN_1002") && vendor("PCI\\VEN_10DE")) {
        GpuMode::Hybrid
    } else {
        GpuMode::Discrete
    }
}

/// GPU mode for the next start: the one chosen since Windows started (`pending`, a
/// `GpuMode as u8`), or else the firmware's `setting`, or else the running one. `setting` is only
/// for firmware that lists its GPU modes: on the PT515-51 it reads Discrete after every start,
/// whichever mode is running.
pub fn next_gpu_mode(running: GpuMode, pending: Option<u8>, setting: Option<GpuMode>) -> GpuMode {
    pending.and_then(GpuMode::from_u8).or(setting).unwrap_or(running)
}

/// `SetFunction` inputs for Launch Manager mode (EC bit `LMIB`; function 1, all devices kept,
/// status, mask 1), as Linux `acer_wmi_enable_lm`. While it is on, the Turbo button sends
/// `APGeEvent [7, 4, state]`. It can't be read back: `GetFunction(1)` answers `0xE2`.
pub const LAUNCH_MANAGER_ON: u64 = 0x0001_01FF_FFFF_FF01;
pub const LAUNCH_MANAGER_OFF: u64 = 0x0001_00FF_FFFF_FF01;

/// CoolBoost (`APGeAction` function 7): Acer's stronger Auto fan curve. PredatorSense reads it
/// with GetFunction(0x207) and writes it with SetFunction(7 | on << 16)
/// (`CommonFunction.get_coolboost_state` / `set_coolboost_state`).
pub const COOLBOOST_GET: u64 = 0x207;

/// `SetFunction` input switching CoolBoost on or off.
#[must_use]
pub const fn coolboost_set_input(on: bool) -> u64 {
    7 | ((on as u64) << 16)
}

/// GetFunction(0x207): status in byte 0, state in byte 1 (1 = on).
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_coolboost(output: u64) -> Result<bool, FirmwareError> {
    check(output).map(|v| v & 0xFF == 1)
}

/// Gaming-profile word (PredatorSense "ProfileConfiguration"): GetGamingProfile(0) returns status
/// in byte 0 and one setting per byte. `SetGamingProfile`'s byte 0 selects which bytes to write
/// (bit n = byte n + 2), so the rest of the word is left alone.
pub const PROFILE_GET: u64 = 0;

/// Win key (PredatorSense "Windows and menu key", 4-zone keyboards): byte 3, 1 = the Windows and
/// Menu keys work (`Advanced_Setting_CheckBox.SetWinMenuKey`; `PSAdminAgent` restores it at start).
#[must_use]
pub const fn win_key_set_input(on: bool) -> u64 {
    0x2 | ((on as u64) << 24)
}

/// `GetGamingProfile(PROFILE_GET)` -> Win key state (byte 3, true = keys work). The status is that of
/// the overdrive byte: a panel without overdrive answers 1 with `0xFF` there and a good Win key byte
/// (PT515-51, PT515-52).
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`); `Unsupported` for 0xFF.
pub fn decode_win_key(output: u64) -> Result<bool, FirmwareError> {
    if byte(output, 0) == 1 && byte(output, 6) == 0xFF && byte(output, 3) <= 1 {
        return Ok(byte(output, 3) == 1);
    }
    check(output).and_then(|v| switch_value(byte(v, 2)))
}

/// A profile byte that is a switch. Firmware answers `0xFF` for one the laptop doesn't have, e.g.
/// overdrive on a panel without it.
fn switch_value(b: u8) -> Result<bool, FirmwareError> {
    match b {
        0xFF => Err(FirmwareError::Unsupported),
        _ => Ok(b == 1),
    }
}

/// LCD overdrive: byte 6, 1 = on (`CommonFunction.set_lcd_over_drive` / `get_lcd_over_drive`).
#[must_use]
pub const fn lcd_overdrive_set_input(on: bool) -> u64 {
    0x10 | ((on as u64) << 48)
}

/// `GetGamingProfile(PROFILE_GET)` -> LCD overdrive state (byte 6).
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`); `Unsupported` for 0xFF.
pub fn decode_lcd_overdrive(output: u64) -> Result<bool, FirmwareError> {
    check(output).and_then(|v| switch_value(byte(v, 5)))
}

/// Keyboard backlight timeout (PredatorSense "Backlight" checkbox, 4-zone keyboards): `APGeAction`
/// with 0x01 (read) or 0x02 (write) in byte 0, a keyboard selector in byte 1 (`BK_Hotkey_Number` on
/// Acer's factory image; see `AcerSmbios::backlight_selector`) and 0x08 in byte 2. Get returns
/// brightness in byte 4 and the idle seconds before the backlight goes off in byte 5 (0 = never).
/// Set sends both back; PredatorSense uses 30 and 0.
#[must_use]
pub const fn kb_timeout_get_input(selector: u8) -> u64 {
    0x8_0001 | ((selector as u64) << 8)
}

/// The usual selector, and the only one the PT515-51 accepts.
pub const KB_TIMEOUT_SELECTOR: u8 = 0x84;

/// Timeouts offered (seconds); 120 is what the PT515-51 firmware held out of the box.
pub const KB_TIMEOUTS: [u8; 4] = [0, 30, 60, 120];

/// `SetFunction` input for the backlight timeout: brightness in byte 4, seconds in byte 5. The
/// brightness goes out as the nearest of the five levels, because some firmware (AN515-57) turns
/// any other value into 50 %.
#[must_use]
pub const fn kb_timeout_set_input(selector: u8, brightness: u8, secs: u8) -> u64 {
    let b = if brightness > KB_MAX_BRIGHTNESS { KB_MAX_BRIGHTNESS } else { brightness };
    let level = (b + KB_BRIGHTNESS_STEP / 2) / KB_BRIGHTNESS_STEP * KB_BRIGHTNESS_STEP;
    0x8_0002 | ((selector as u64) << 8) | ((level as u64) << 32) | ((secs as u64) << 40)
}

/// `GetFunction(kb_timeout_get_input(..))` -> (brightness, timeout seconds).
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_kb_timeout(output: u64) -> Result<(u8, u8), FirmwareError> {
    check(output).map(|v| (byte(v, 3), byte(v, 4)))
}

/// Power-off USB charging (Acer Care Center's setting; same layout in opensense and
/// Acer-Predator-Scripts, checked with writes on the PT515-51): `APGeAction` function 4. The USB ports
/// stay powered while the laptop is off until the battery falls to the floor. Get returns the
/// state in byte 1 (0x0F on, 0x1F off) and the floor in byte 2. Byte 1 of the get input is
/// ignored: 0x004, 0x104 and 0x204 return the same answer.
pub const USB_CHARGE_GET: u64 = 0x204;

/// Choices: 0 = off, otherwise the battery floor in percent.
pub const USB_CHARGE_FLOORS: [u8; 4] = [0, 10, 20, 30];

/// SetFunction(0x04 | state << 8 | floor << 16); off is sent with floor 10, as the other tools do.
#[must_use]
pub const fn usb_charge_set_input(floor: u8) -> u64 {
    if floor == 0 {
        0x04 | (0x1F << 8) | (10 << 16)
    } else {
        0x04 | (0x0F << 8) | ((floor as u64) << 16)
    }
}

/// -> 0 when off, else the floor in percent.
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_usb_charge(output: u64) -> Result<u8, FirmwareError> {
    check(output).map(|v| if byte(v, 0) == 0x0F { byte(v, 1) } else { 0 })
}

/// Text for a `USB_CHARGE_FLOORS` choice.
#[must_use]
pub fn usb_charge_label(floor: u8) -> String {
    if floor == 0 {
        "Off".into()
    } else {
        format!("Until {floor}%")
    }
}

/// Text for a `KB_TIMEOUTS` choice.
#[must_use]
pub fn kb_timeout_label(secs: u8) -> String {
    match secs {
        0 => "Never".into(),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// `SetGamingMiscSetting` input: index in bits 0..8, value in bits 8..16.
#[must_use]
pub const fn misc_input(idx: MiscSetting, value: u8) -> u64 {
    (idx as u64) | ((value as u64) << 8)
}

/// GetGamingMiscSetting(index) -> value (one byte).
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_misc(output: u64) -> Result<u8, FirmwareError> {
    check(output).map(|v| byte(v, 0))
}

/// GPU overclock level (misc setting 5), ordered from lowest to highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GpuOc {
    Normal = 0,
    Faster = 1,
    Turbo = 2,
}

impl GpuOc {
    /// All levels, in combo-box order (the index is the level).
    pub const ALL: [GpuOc; 3] = [GpuOc::Normal, GpuOc::Faster, GpuOc::Turbo];

    /// Decode a level; the caller masks off the 0x20 the firmware reads back with it.
    #[must_use]
    pub const fn from_u8(v: u8) -> Option<GpuOc> {
        match v {
            0 => Some(GpuOc::Normal),
            1 => Some(GpuOc::Faster),
            2 => Some(GpuOc::Turbo),
            _ => None,
        }
    }

    /// Name shown in the window.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            GpuOc::Normal => "Normal",
            GpuOc::Faster => "Faster",
            GpuOc::Turbo => "Turbo",
        }
    }
}

// ---------------------------------------------------------------- keyboard lighting

/// 24-bit color of a keyboard zone or lighting effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    /// A color from its red, green and blue parts.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    /// Acer's default zone color (`HW_Support.ini`).
    pub const ACER_CYAN: Rgb = Rgb::new(0x00, 0xAE, 0xC7);

    /// Parse `#RRGGBB` (the `#` is optional).
    #[must_use]
    pub fn parse_hex(s: &str) -> Option<Rgb> {
        let s = s.strip_prefix('#').unwrap_or(s);
        // from_str_radix alone would accept a leading '+'.
        if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(s, 16).ok()?;
        let [blue, green, red, _] = v.to_le_bytes();
        Some(Rgb::new(red, green, blue))
    }

    /// Format as `#RRGGBB` (upper case).
    #[must_use]
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    /// Win32 COLORREF (0x00BBGGRR).
    #[must_use]
    pub const fn colorref(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }

    /// Inverse of `colorref`.
    #[must_use]
    pub const fn from_colorref(c: u32) -> Rgb {
        let [red, green, blue, _] = c.to_le_bytes();
        Rgb::new(red, green, blue)
    }
}

/// Keyboard color zones the protocol can address (the PT515-51 has 3).
pub const KB_ZONES: usize = 4;

/// `SetGamingRgbKb` input: zone bitmap in bits 0..8, then R, G, B bytes.
#[must_use]
pub fn rgb_zone_input(zone_mask: u8, c: Rgb) -> Option<u64> {
    (zone_mask != 0 && zone_mask < (1 << KB_ZONES))
        .then_some(u64::from(zone_mask) | u64::from(c.r) << 8 | u64::from(c.g) << 16 | u64::from(c.b) << 24)
}

/// GetGamingRgbKb(zone bit) -> color of that zone.
///
/// # Errors
/// The firmware's status when it is not 0 (see `check`).
pub fn decode_rgb(output: u64) -> Result<Rgb, FirmwareError> {
    check(output).map(|v| Rgb::new(byte(v, 0), byte(v, 1), byte(v, 2)))
}

/// Keyboard lighting effect (byte 0 of the backlight payload).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KbEffect {
    /// Per-zone colors, sent separately with `SetGamingRgbKb`.
    Static = 0,
    Breathing = 1,
    Neon = 2,
    Wave = 3,
    Shifting = 4,
    Zoom = 5,
    /// From `PredatorSense` 5 on (`KbLayout::effects`), like Twinkling.
    Meteor = 6,
    Twinkling = 7,
}

/// How a laptop's firmware reads the 16 bytes of `SetGamingKBBacklight` (`kb_backlight_payload`):
/// each generation of Acer's software fills them differently for the models it was made for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KbLayout {
    /// The PT515-51 (checked on it): the 8-byte record twice, and effects of its own under the codes
    /// 1-5 (`KbEffect::label`).
    Predator3,
    /// Every other laptop before interface 2.86 (`NitroSense` 3, and `PredatorSense` 3 on its other
    /// models): the record twice with 1 in byte 9, and the pattern flag on Wave alone. Some of these
    /// keyboards stay dark until their zones are switched on (PH315-53).
    #[default]
    Nitro3,
    /// `PredatorSense` and `NitroSense` 5: the record, then `03 01`. From interface 2.86 byte 9
    /// selects the device, 1 for the keyboard and 2 for the light bar
    /// (`AcerECKeyboardController.dll` `0x1800064e0`, Linuwu-Sense, OpenSense).
    Sense5,
}

impl KbLayout {
    /// The effects the firmware has, in combo-box order (the index is the effect code). A keyboard
    /// without Meteor and Twinkling goes dark on them (AN515-45).
    #[must_use]
    pub fn effects(self) -> &'static [KbEffect] {
        match self {
            KbLayout::Sense5 => &KbEffect::ALL,
            KbLayout::Predator3 | KbLayout::Nitro3 => &KbEffect::ALL[..6],
        }
    }
}

impl KbEffect {
    /// Every effect; the index is the effect code. `KbLayout::effects` has a laptop's own.
    pub const ALL: [KbEffect; 8] = [
        KbEffect::Static,
        KbEffect::Breathing,
        KbEffect::Neon,
        KbEffect::Wave,
        KbEffect::Shifting,
        KbEffect::Zoom,
        KbEffect::Meteor,
        KbEffect::Twinkling,
    ];

    /// Decode an effect number (byte 0 of the backlight payload).
    #[must_use]
    pub const fn from_u8(v: u8) -> Option<KbEffect> {
        match v {
            0 => Some(KbEffect::Static),
            1 => Some(KbEffect::Breathing),
            2 => Some(KbEffect::Neon),
            3 => Some(KbEffect::Wave),
            4 => Some(KbEffect::Shifting),
            5 => Some(KbEffect::Zoom),
            6 => Some(KbEffect::Meteor),
            7 => Some(KbEffect::Twinkling),
            _ => None,
        }
    }

    /// Name shown in the window. The PT515-51 has other effects under the same codes.
    #[must_use]
    pub const fn label(self, layout: KbLayout) -> &'static str {
        if matches!(layout, KbLayout::Predator3) {
            match self {
                KbEffect::Breathing => return "Twinkling",
                KbEffect::Neon => return "Breathing",
                KbEffect::Shifting => return "Zoom",
                KbEffect::Zoom => return "Meteor",
                _ => {}
            }
        }
        match self {
            KbEffect::Static => "Static",
            KbEffect::Breathing => "Breathing",
            KbEffect::Neon => "Neon",
            KbEffect::Wave => "Wave",
            KbEffect::Shifting => "Shifting",
            KbEffect::Zoom => "Zoom",
            KbEffect::Meteor => "Meteor",
            KbEffect::Twinkling => "Twinkling",
        }
    }

    /// Effects that use the single effect color. On the PT515-51 those are the codes 1, 2 and 5
    /// (its Twinkling, Breathing and Meteor), which stay dark without one. Elsewhere Neon and Wave
    /// have their own colours.
    #[must_use]
    pub const fn uses_color(self, layout: KbLayout) -> bool {
        match layout {
            KbLayout::Predator3 => matches!(self, KbEffect::Breathing | KbEffect::Neon | KbEffect::Zoom),
            KbLayout::Nitro3 | KbLayout::Sense5 => !matches!(self, KbEffect::Static | KbEffect::Neon | KbEffect::Wave),
        }
    }

    /// Effects that move across the keyboard and take a `Direction`.
    #[must_use]
    pub const fn uses_direction(self, layout: KbLayout) -> bool {
        match layout {
            KbLayout::Predator3 => matches!(self, KbEffect::Wave),
            KbLayout::Nitro3 | KbLayout::Sense5 => matches!(self, KbEffect::Wave | KbEffect::Shifting),
        }
    }

    /// Byte 3: the pattern flag (0x08; `PredatorSense` 3 also offers 0x09/0x0A).
    #[must_use]
    pub const fn pattern(self, layout: KbLayout) -> u8 {
        match (layout, self) {
            (KbLayout::Predator3, KbEffect::Wave | KbEffect::Shifting) | (KbLayout::Nitro3, KbEffect::Wave) => 0x08,
            _ => 0,
        }
    }
}

/// Direction of a moving effect (byte 4 of the backlight payload).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    LeftToRight = 1,
    RightToLeft = 2,
}

/// Everything `SetGamingKBBacklight` sets in one call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KbBacklight {
    pub effect: KbEffect,
    /// `0..=KB_MAX_SPEED`; ignored (sent as 0) for Static.
    pub speed: u8,
    /// `0..=KB_MAX_BRIGHTNESS` percent.
    pub brightness: u8,
    /// Used only by effects with `uses_direction`.
    pub direction: Direction,
    /// Used only by effects with `uses_color`.
    pub color: Rgb,
}

impl Default for KbBacklight {
    fn default() -> Self {
        KbBacklight {
            effect: KbEffect::Static,
            speed: 4,
            brightness: 100,
            direction: Direction::LeftToRight,
            color: Rgb::ACER_CYAN,
        }
    }
}

/// Highest lighting-effect speed.
pub const KB_MAX_SPEED: u8 = 9;
/// Highest keyboard brightness (percent).
pub const KB_MAX_BRIGHTNESS: u8 = 100;
/// PredatorSense offers five brightness levels: 0, 25, 50, 75, 100.
pub const KB_BRIGHTNESS_STEP: u8 = 25;

/// `SetGamingKBBacklight` payload (uint8[16]): bytes 0..8 =
/// `[effect, speed, brightness, pattern, direction, r, g, b]`, and bytes 8..16 as `layout` says
/// (`PSAdminAgent` repeats bytes 0..8: it expands a u64 with 64-bit shifts that wrap at 64).
#[must_use]
pub fn kb_backlight_payload(kb: &KbBacklight, layout: KbLayout) -> [u8; 16] {
    let mut p = [0u8; 16];
    p[0] = kb.effect as u8;
    p[1] = if kb.effect == KbEffect::Static { 0 } else { kb.speed.min(KB_MAX_SPEED) };
    p[2] = kb.brightness.min(KB_MAX_BRIGHTNESS);
    p[3] = kb.effect.pattern(layout);
    p[4] = if kb.effect.uses_direction(layout) { kb.direction as u8 } else { 0 };
    if kb.effect.uses_color(layout) {
        p[5] = kb.color.r;
        p[6] = kb.color.g;
        p[7] = kb.color.b;
    }
    match layout {
        KbLayout::Predator3 => p.copy_within(0..8, 8),
        // The two newer effects want the newer tail: Twinkling stays dark without it (AN515-57).
        KbLayout::Nitro3 if matches!(kb.effect, KbEffect::Meteor | KbEffect::Twinkling) => {
            p[8..10].copy_from_slice(&[3, 1]);
        }
        KbLayout::Nitro3 => {
            p.copy_within(0..8, 8);
            p[9] = 1;
        }
        KbLayout::Sense5 => p[8..10].copy_from_slice(&[3, 1]),
    }
    p
}

/// The lighting in a `GetGamingKBBacklight` answer (`[effect, speed, brightness, _, direction, r, g,
/// b, _]`), or `None` when a field makes no sense.
#[must_use]
pub fn decode_kb_backlight(r: &[u8]) -> Option<KbBacklight> {
    let &[effect, speed, brightness, _, direction, red, green, blue, _, ..] = r else { return None };
    (speed <= KB_MAX_SPEED && brightness <= KB_MAX_BRIGHTNESS).then_some(KbBacklight {
        effect: KbEffect::from_u8(effect)?,
        speed,
        brightness,
        direction: if direction == Direction::RightToLeft as u8 {
            Direction::RightToLeft
        } else {
            Direction::LeftToRight
        },
        color: Rgb::new(red, green, blue),
    })
}

/// `SetGamingLED` input lighting the keyboard zones in `zones` (bit n = zone n + 1) and turning the
/// others off: group 8 in byte 0, the zones in byte 5 (`AcerECKeyboardController.dll`
/// `0x180005d30`, Linuwu-Sense, OpenSense). From interface 2.86 the method takes these bytes as an
/// array (`kb_zone_switch_bytes`).
#[must_use]
pub const fn kb_zone_switch_input(zones: u8) -> u64 {
    0x08 | ((zones as u64) << 40)
}

/// `kb_zone_switch_input` as the array of `len` bytes (`AcerSmbios::led_array_len`).
#[must_use]
pub fn kb_zone_switch_bytes(zones: u8, len: usize) -> Vec<u8> {
    let mut v = kb_zone_switch_input(zones).to_le_bytes().to_vec();
    v.resize(len.max(8), 0);
    v
}

// ---------------------------------------------------------------- events

/// `GetGamingLED` input of the keyboard zones; byte 4 of the array it answers is the switch of
/// `kb_zone_switch_input`.
pub const KB_ZONE_SWITCH_ID: u64 = 8;

/// Decoded `APGeEvent.EventDetail` (uint8[8]); only the first two bytes matter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwEvent {
    /// `[7, 4, state]`: the Turbo button, sent only in Launch Manager mode. Some firmware has already
    /// flipped Turbo, some leaves it to the app (see `Controller::turbo_key`). On Compal firmware
    /// with operating modes it is the mode key instead, sent every time, and switches nothing.
    TurboKey,
    /// `[7, 5, ..]`: the mode key of Quanta firmware (2023+); the app picks the next mode.
    ModeKey,
    /// `[8, state]`: the adapter was plugged in or out (0 battery, 1 barrel, 4 USB-C), and `[9, _]`:
    /// the higher operating modes became allowed or not (`POWER_STATE_GET`).
    PowerChanged,
    /// `[6, 0, 0, mode]`: the operating mode changed (ANV17-I31, instead of a mode key event).
    ModeChanged,
    /// `[0x0C, open]`: the PH717-71's keyboard was slid open or shut.
    KeyboardSlid,
    /// `[0x0B, ok]`: a battery calibration ended (which also switches the charge limit off).
    BatteryChanged,
    /// Hotkeys the firmware or Windows handles itself: `[1, _]` keyboard backlight, touchpad, panel
    /// and others, `[2, _]`, `[4, _]` screen brightness, `[5, _]` USB-C and posture, `[6, _]` Dust Defender,
    /// `[7, 1 | 2]` macro keys, `[0x10, _]` charging.
    Handled,
    /// Anything else: the first two bytes.
    Other(u8, u8),
}

/// The PredatorSense button is an ordinary keyboard key: scan code E0 75, virtual key 0xFF
/// (captured on a PT515-51). With tools\install-predatorsense-button.ps1 it is remapped to
/// "Launch App 1" (`VK_LAUNCH_APP1` 0xB6). Raw input then reports the remapped virtual key with the
/// *original* scan code (E0 75, logged on the PT515-51), while hooks see E0 6B; all are accepted.
/// `e0` is the extended flag.
#[must_use]
pub const fn is_predator_key(scan: u16, e0: bool, vkey: u16) -> bool {
    let original = scan == SCAN_PREDATOR_KEY && vkey == VK_PREDATOR_KEY;
    let remapped = (scan == SCAN_LAUNCH_APP1 || scan == SCAN_PREDATOR_KEY) && vkey == VK_LAUNCH_APP1;
    e0 && (original || remapped)
}

/// Scan code (with the E0 prefix) of the PredatorSense button.
pub const SCAN_PREDATOR_KEY: u16 = 0x75;
/// Virtual key Windows gives the unmapped button (0xFF, "no virtual key").
pub const VK_PREDATOR_KEY: u16 = 0xFF;
/// Scan code (with the E0 prefix) of "Launch App 1", which the setup script maps the button to.
pub const SCAN_LAUNCH_APP1: u16 = 0x6B;
/// `VK_LAUNCH_APP1`.
pub const VK_LAUNCH_APP1: u16 = 0xB6;

/// Scan code (with the E0 prefix) of Fn+F, the mode key of the ANV15-51 and PHN16-71.
pub const SCAN_MODE_KEY: u16 = 0x67;

/// HID usage page of the keys newer laptops send as input report 4, `[4, code, 0xFF]`, once per
/// press (PHN16-73's controller; PredatorSense 5, PreySense).
pub const HOTKEY_USAGE_PAGE: u16 = 0x88;

/// A key from `HOTKEY_USAGE_PAGE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidKey {
    /// The mode key.
    Mode,
    /// The PredatorSense or NitroSense key.
    Sense,
}

/// Decode one input report of `HOTKEY_USAGE_PAGE`.
#[must_use]
pub const fn decode_hid_key(report: &[u8]) -> Option<HidKey> {
    match report {
        [_, 0x85, 0xFF, ..] => Some(HidKey::Mode),
        [_, 0x81, 0xFF, ..] => Some(HidKey::Sense),
        _ => None,
    }
}

/// `None` when the detail is shorter than two bytes.
#[must_use]
pub fn decode_event(detail: &[u8]) -> Option<HwEvent> {
    match detail {
        [7, 4, ..] => Some(HwEvent::TurboKey),
        [7, 5, ..] => Some(HwEvent::ModeKey),
        [8 | 9, _, ..] => Some(HwEvent::PowerChanged),
        [6, 0, ..] => Some(HwEvent::ModeChanged),
        [0x0B, _, ..] => Some(HwEvent::BatteryChanged),
        [0x0C, _, ..] => Some(HwEvent::KeyboardSlid),
        [1 | 2 | 4 | 5 | 6 | 0x10, _, ..] | [7, 1 | 2, ..] => Some(HwEvent::Handled),
        [a, b, ..] => Some(HwEvent::Other(*a, *b)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Values captured from the read-only probe on a PT515-51.
    #[test]
    fn status_byte() {
        assert_eq!(check(0x4D00), Ok(0x4D));
        assert_eq!(check(0x1), Err(FirmwareError::Unsupported));
        assert_eq!(check(0x2), Err(FirmwareError::InvalidParam));
        assert_eq!(check(0x7F), Err(FirmwareError::Status(0x7F)));
        assert_eq!(check(0), Ok(0));
    }

    #[test]
    fn sensors_from_probe() {
        assert_eq!(Sensor::CpuTemp.input(), 0x101);
        assert_eq!(Sensor::GpuTemp.input(), 0xA01);
        assert_eq!(decode_sensor(0x4D00), Ok(77));
        assert_eq!(decode_sensor(0x0B_9000), Ok(2960));
        assert_eq!(decode_sensor(0x10_B200), Ok(4274));
        assert_eq!(decode_sensor(0x1), Err(FirmwareError::Unsupported));
        // Bits above the 16-bit reading are ignored.
        assert_eq!(decode_sensor(0xFF_0000_4D00), Ok(77));
    }

    #[test]
    fn sensor_formatting_rejects_garbage() {
        assert_eq!(format_sensor(Sensor::CpuTemp, Some(77), None), "CPU: 77 °C");
        assert_eq!(format_sensor(Sensor::CpuTemp, Some(0), None), "CPU: --");
        assert_eq!(format_sensor(Sensor::GpuTemp, Some(0), None), "GPU: asleep");
        assert_eq!(format_sensor(Sensor::GpuTemp, None, None), "GPU: --");
        assert_eq!(format_sensor(Sensor::CpuTemp, Some(255), None), "CPU: --");
        assert_eq!(format_sensor(Sensor::CpuFan, Some(0), None), "CPU fan: 0 RPM");
        assert_eq!(format_sensor(Sensor::CpuFan, Some(65535), Some(40)), "CPU fan: --");
        assert_eq!(format_sensor(Sensor::GpuFan, None, None), "GPU fan: --");
        assert_eq!(format_sensor(Sensor::CpuFan, Some(3413), Some(38)), "CPU fan: 3413 RPM, 38%");
    }

    #[test]
    fn fan_mode_from_probe() {
        // GetGamingFanBehavior(0x1) = 0x100, (0x8) = 0x4000, (0x10) = 0x10000, (0x2) = 0.
        assert_eq!(decode_fan_mode(0, 0x100), Ok(Some(FanMode::Auto)));
        assert_eq!(decode_fan_mode(3, 0x4000), Ok(Some(FanMode::Auto)));
        assert_eq!(decode_fan_mode(4, 0x1_0000), Ok(Some(FanMode::Auto)));
        assert_eq!(decode_fan_mode(1, 0x0), Ok(None));
        assert_eq!(decode_fan_mode(0, 0x1), Err(FirmwareError::Unsupported));
    }

    #[test]
    fn fan_behavior_encoding() {
        let all = 0b11001; // slots 0, 3, 4
        assert_eq!(
            fan_behavior_input(&[(FanGroup::Cpu, FanMode::Auto), (FanGroup::Gpu, FanMode::Auto)], all),
            0x19 | (0b01_01_00_00_01 << 16)
        );
        assert_eq!(
            fan_behavior_input(&[(FanGroup::Cpu, FanMode::Max), (FanGroup::Gpu, FanMode::Max)], all),
            0x19 | (0b10_10_00_00_10 << 16)
        );
        assert_eq!(fan_behavior_input(&[(FanGroup::Gpu, FanMode::Custom)], all), 0x18 | (0b11_11_00_00_00 << 16));
        // Machine with a single GPU fan in slot 3.
        assert_eq!(fan_behavior_input(&[(FanGroup::Gpu, FanMode::Max)], 0b01001), 0x8 | (0b10 << 22));
        // No fans present -> nothing is addressed.
        assert_eq!(fan_behavior_input(&[(FanGroup::Cpu, FanMode::Max)], 0), 0);
        assert_eq!(fan_behavior_input(&[], all), 0);
    }

    #[test]
    fn fan_speed_encoding_and_bounds() {
        assert_eq!(fan_speed_input(0, 0), Some(0x0001));
        // 35 % duty needs firmware 60 % on the CPU fan, 31 % duty does on the GPU fans.
        assert_eq!(fan_speed_input(0, 35), Some(0x3C01));
        assert_eq!(fan_speed_input(3, 31), Some(0x3C04));
        assert_eq!(fan_speed_input(3, 100), Some(0x6404));
        // Regression: fan 3 (slot 4) has its own id 5; it kept spinning when only id 4 was set.
        assert_eq!(fan_speed_input(4, 0), Some(0x0005));
        assert_eq!(fan_speed_input(3, 101), None);
        assert_eq!(fan_speed_input(0, 255), None);
    }

    #[test]
    fn fan_duty_calibration() {
        // Measured points come back exactly.
        assert_eq!(fan_duty_of(0, 80), 62);
        assert_eq!(fan_duty_of(3, 80), 55);
        assert_eq!(firmware_fan_pct(0, 62), 80);
        assert_eq!(firmware_fan_pct(4, 55), 80);
        // Between points: linear.
        assert_eq!(fan_duty_of(0, 25), 10);
        assert_eq!(firmware_fan_pct(0, 10), 25);
        for slot in [0, 3, 4] {
            assert_eq!((firmware_fan_pct(slot, 0), firmware_fan_pct(slot, 100)), (0, 100));
            let mut last = 0;
            for d in 0..=100u8 {
                let p = firmware_fan_pct(slot, d);
                assert!(p >= last, "slot {slot} duty {d}");
                last = p;
                // Converting there and back stays within one point.
                assert!(fan_duty_of(slot, p).abs_diff(d) <= 1, "slot {slot} duty {d} -> {p}");
            }
        }
    }

    #[test]
    fn turbo_led_and_misc() {
        assert_eq!(decode_turbo_led(0x0), Ok(false));
        assert_eq!(decode_turbo_led(0x100), Ok(true));
        assert_eq!(decode_turbo_led(0x1), Err(FirmwareError::Unsupported));
        // Constants observed in PSSvc / PSAdminAgent.
        assert_eq!(misc_input(MiscSetting::GpuOc, GpuOc::Normal as u8), 0x005);
        assert_eq!(misc_input(MiscSetting::GpuOc, GpuOc::Faster as u8), 0x105);
        assert_eq!(misc_input(MiscSetting::GpuOc, GpuOc::Turbo as u8), 0x205);
        assert_eq!(misc_input(MiscSetting::Turbo, 1), 0x101);
        assert_eq!(misc_input(MiscSetting::Turbo, 0), 0x001);
        assert_eq!(misc_input(MiscSetting::BootAnimation, 1), 0x106);
        // GPU mode, as Set_System_GPUMode builds it.
        assert_eq!(misc_input(MiscSetting::GpuMode, GpuMode::Hybrid as u8), 0x102);
        assert_eq!(misc_input(MiscSetting::GpuMode, GpuMode::Discrete as u8), 0x202);
        assert_eq!(GpuMode::from_u8(2), Some(GpuMode::Discrete));
        assert_eq!(GpuMode::from_u8(0), None);
        assert_eq!(GpuMode::from_u8(3), Some(GpuMode::Auto));
        assert_eq!(GpuMode::from_u8(4), None);
        assert_eq!(decode_misc(0x0), Ok(0));
        assert_eq!(decode_misc(0x200), Ok(2));
        assert_eq!(GpuOc::from_u8(3), None);
    }

    #[test]
    fn rgb_from_probe() {
        assert_eq!(decode_rgb(0xC7AE_0000), Ok(Rgb::ACER_CYAN));
        assert_eq!(rgb_zone_input(0x1, Rgb::ACER_CYAN), Some(0xC7AE_0001));
        assert_eq!(rgb_zone_input(0xF, Rgb::new(0xFF, 0, 0)), Some(0x0000_FF0F));
        assert_eq!(rgb_zone_input(0, Rgb::ACER_CYAN), None);
        assert_eq!(rgb_zone_input(0x10, Rgb::ACER_CYAN), None);
        assert_eq!(decode_rgb(0x1), Err(FirmwareError::Unsupported));
    }

    #[test]
    fn rgb_hex_and_colorref() {
        assert_eq!(Rgb::parse_hex("#00AEC7"), Some(Rgb::ACER_CYAN));
        assert_eq!(Rgb::parse_hex("00aec7"), Some(Rgb::ACER_CYAN));
        assert_eq!(Rgb::parse_hex("#00AEC"), None);
        assert_eq!(Rgb::parse_hex("#00AEC7FF"), None);
        assert_eq!(Rgb::parse_hex("#GGAEC7"), None);
        assert_eq!(Rgb::parse_hex("+0AEC7"), None);
        assert_eq!(Rgb::parse_hex("#é0AEC"), None);
        assert_eq!(Rgb::parse_hex(""), None);
        assert_eq!(Rgb::ACER_CYAN.to_hex(), "#00AEC7");
        let c = Rgb::new(1, 2, 3);
        assert_eq!(c.colorref(), 0x0003_0201);
        assert_eq!(Rgb::from_colorref(c.colorref()), c);
    }

    #[test]
    fn kb_payload_layout_and_clamping() {
        let kb = KbBacklight {
            effect: KbEffect::Wave,
            speed: 50,
            brightness: 250,
            direction: Direction::RightToLeft,
            color: Rgb::new(9, 8, 7),
        };
        // Layouts match the u64 values PSAdminAgent builds for each effect.
        let wave = kb_backlight_payload(&kb, KbLayout::Predator3);
        assert_eq!(wave[..8], [3, 9, 100, 8, 2, 0, 0, 0]);
        assert_eq!(wave[8..], wave[..8]);

        let p = kb_backlight_payload(&KbBacklight { effect: KbEffect::Breathing, ..kb }, KbLayout::Predator3);
        assert_eq!(p[..8], [1, 9, 100, 0, 0, 9, 8, 7]);
        let p = kb_backlight_payload(&KbBacklight { effect: KbEffect::Zoom, ..kb }, KbLayout::Predator3);
        assert_eq!(p[..8], [5, 9, 100, 0, 0, 9, 8, 7]);
        // Regression (PT515-51): Shifting needs pattern 0x08 and no color; Neon needs the color,
        // otherwise it is sent black and the keyboard stays dark.
        let p = kb_backlight_payload(&KbBacklight { effect: KbEffect::Shifting, ..kb }, KbLayout::Predator3);
        assert_eq!(p[..8], [4, 9, 100, 8, 0, 0, 0, 0]);
        let p = kb_backlight_payload(&KbBacklight { effect: KbEffect::Neon, ..kb }, KbLayout::Predator3);
        assert_eq!(p[..8], [2, 9, 100, 0, 0, 9, 8, 7]);

        // Static: PSAdminAgent sends just `brightness << 16`.
        let p = kb_backlight_payload(&KbBacklight { brightness: 75, ..KbBacklight::default() }, KbLayout::Predator3);
        assert_eq!(u64::from_le_bytes(p[..8].try_into().unwrap()), 75 << 16);
        assert_eq!(p[8..], p[..8]);
    }

    #[test]
    fn operating_mode_transports() {
        use OpMode::{Balanced, CoolBoost, Eco, Performance, Quiet, Turbo};
        // Misc 11: Quiet 0, Balanced 1, Performance 4, Turbo 5, Eco 6; written as `11 | value << 8`.
        assert_eq!(OpTransport::Misc.set_input(Turbo), Some(0x50B));
        assert_eq!(OpTransport::Misc.set_input(Quiet), Some(0x00B));
        assert_eq!(OpTransport::Misc.mode(6), Some(Eco));
        assert_eq!(OpTransport::Misc.mode(3), None);
        assert_eq!(OpTransport::Misc.set_input(CoolBoost), None);
        // APGe function 7: Normal 0, CoolBoost 1, Silent 2, Performance 3, Turbo 4; `7 | value << 16`.
        assert_eq!(OpTransport::Apge.set_input(Quiet), Some(0x2_0007));
        assert_eq!(OpTransport::Apge.set_input(CoolBoost), Some(0x1_0007));
        assert_eq!(OpTransport::Apge.mode(0), Some(Balanced));
        assert_eq!(OpTransport::Apge.set_input(Eco), None);
        for t in [OpTransport::Misc, OpTransport::Apge] {
            for (m, v) in t.table() {
                assert_eq!((t.mode(*v), t.value(*m)), (Some(*m), Some(*v)));
            }
        }
        // Misc 10: bit n = mode value n.
        assert_eq!(misc_modes_offered(0b0111_0011), [Quiet, Balanced, Performance, Turbo, Eco]);
        assert_eq!(misc_modes_offered(0b0001_0011), [Quiet, Balanced, Performance]);
        assert_eq!(misc_modes_offered(0), []);
        assert_eq!(misc_modes_offered(0b1000_1100), [], "values 2, 3 and 7 are not modes");
        assert_eq!(Performance.label(), "Performance");
    }

    #[test]
    fn apge_mode_bitmap_follows_the_interface_version() {
        use OpMode::{Balanced, CoolBoost, Performance, Quiet, Turbo};
        // The PT515-51 (2.68): byte 2 = 1, only CoolBoost: no mode selector.
        assert_eq!(apge_modes_offered(0x1_0000, Some((2, 68))), [CoolBoost]);
        // 2.62-2.75 only looks at bits 0-1.
        assert_eq!(apge_modes_offered(0x0F_0000, Some((2, 70))), [Balanced, CoolBoost, Quiet]);
        // From 2.76 (and when unknown) bits 1-3 are Silent, Performance, Turbo.
        assert_eq!(apge_modes_offered(0x0E_0000, Some((2, 80))), [Balanced, Quiet, Performance, Turbo]);
        assert_eq!(apge_modes_offered(0x0C_0000, None), [Balanced, Performance, Turbo]);
        // Before 2.62 only CoolBoost (byte 1 == 1).
        assert_eq!(apge_modes_offered(0x100, Some((2, 50))), [CoolBoost]);
        assert_eq!(apge_modes_offered(0x0E_0000, Some((2, 50))), []);
        // A failing status offers nothing.
        assert_eq!(apge_modes_offered(0x0E_00E1, Some((2, 80))), []);
    }

    #[test]
    fn mode_key_cycles_through_offered_modes() {
        use OpMode::{Balanced, Eco, Performance, Quiet, Turbo};
        let all = [Quiet, Balanced, Performance, Turbo, Eco];
        // On AC: Balanced, Performance, Turbo, Quiet, around.
        assert_eq!(next_op_mode(Some(Balanced), &all, true), Some(Performance));
        assert_eq!(next_op_mode(Some(Performance), &all, true), Some(Turbo));
        assert_eq!(next_op_mode(Some(Turbo), &all, true), Some(Quiet));
        assert_eq!(next_op_mode(Some(Quiet), &all, true), Some(Balanced));
        // Unknown or off-cycle current mode starts at Balanced.
        assert_eq!(next_op_mode(None, &all, true), Some(Balanced));
        assert_eq!(next_op_mode(Some(Eco), &all, true), Some(Balanced));
        // On battery: Balanced and Eco, or Quiet without Eco.
        assert_eq!(next_op_mode(Some(Balanced), &all, false), Some(Eco));
        assert_eq!(next_op_mode(Some(Eco), &all, false), Some(Balanced));
        assert_eq!(next_op_mode(Some(Balanced), &[Quiet, Balanced, Performance], false), Some(Quiet));
        // Missing modes are skipped; nothing offered, nothing to go to.
        assert_eq!(next_op_mode(Some(Balanced), &[Quiet, Balanced, Performance], true), Some(Performance));
        assert_eq!(next_op_mode(Some(Performance), &[Quiet, Balanced, Performance], true), Some(Quiet));
        assert_eq!(next_op_mode(Some(Balanced), &[], true), None);
    }

    #[test]
    fn battery_and_logo_encodings() {
        let health = |limit, calibrating| Some(BatteryHealth { limit, calibrating });
        // The PT515-51's real answer: list 0, uReturn [1, 0]: not supported.
        assert_eq!(decode_battery_limit(&[vec![0], vec![1, 0], vec![0; 5]]), None);
        assert_eq!(decode_battery_limit(&[vec![3], vec![0, 0], vec![1, 0, 0, 0, 0]]), health(true, false));
        assert_eq!(decode_battery_limit(&[vec![3], vec![0, 0], vec![0, 1, 0, 0, 0]]), health(false, true));
        assert_eq!(decode_battery_limit(&[vec![1], vec![0, 0], vec![0; 5]]), health(false, false));
        assert_eq!(decode_battery_limit(&[vec![2], vec![0, 0], vec![1, 0, 0, 0, 0]]), None, "calibration only");
        assert_eq!(decode_battery_limit(&[vec![1], vec![0, 1], vec![1; 5]]), None);
        assert_eq!(decode_battery_limit(&[vec![1], vec![0, 0]]), None);
        assert_eq!(battery_status_args(), [Arg::Int(1), Arg::Int(1), Arg::Bytes(vec![0, 0])]);
        assert_eq!(battery_limit_args(true)[2], Arg::Int(1));
        assert_eq!(battery_limit_args(false)[3], Arg::Bytes(vec![0; 5]));
        // Logo: `1 | R << 8 | G << 16 | B << 24 | brightness << 32`, then `1 | behavior << 16`.
        let c = Rgb::new(0x11, 0x22, 0x33);
        assert_eq!(logo_color_input(c, LogoEffect::Static), 0x0364_3322_1101);
        assert_eq!(logo_color_input(c, LogoEffect::Neon), 0x0364_0000_0001);
        assert_eq!(logo_color_input(c, LogoEffect::Off), 0x0300_3322_1101);
        assert_eq!(logo_behavior_input(LogoEffect::Static), 0x1_0001);
        assert_eq!(logo_behavior_input(LogoEffect::Off), 0x1_0001);
        assert_eq!(logo_behavior_input(LogoEffect::Breathing), 0x3_0001);
        assert_eq!(logo_behavior_input(LogoEffect::Neon), 0x4_0001);
        for (i, e) in (0..).zip(LogoEffect::ALL) {
            assert_eq!(LogoEffect::from_u8(i), Some(e));
        }
        assert_eq!(LogoEffect::from_u8(4), None);
    }

    #[test]
    fn light_bar_layout_and_writes_follow_acer() {
        // Narrow (< 2.91): front byte 0xF5 = two zones, left 0xFF absent, right 0xC0 = 3 zones,
        // rear 0x00 absent.
        let out = [0, 0, 0, 0, 0, 0xF5, 0xFF, 0xC0, 0x00, 0, 0];
        let bars = decode_light_bars(&out, false);
        assert_eq!(bars, [LightBar { id: 1, zones: 2 }, LightBar { id: 4, zones: 3 }]);
        // Wide (>= 2.91): two bytes per bar; left 0xFF 0xFF has no zone, right 0x00 0xFC = 4 + 1.
        let out = [0, 0, 0, 0, 0, 0xFC, 0xFF, 0xFF, 0xFF, 0x00, 0xFC, 0xF0, 0xFF, 0, 0, 0];
        let bars = [LightBar { id: 1, zones: 1 }, LightBar { id: 4, zones: 5 }, LightBar { id: 8, zones: 2 }];
        assert_eq!(decode_light_bars(&out, true), bars);
        assert_eq!(decode_light_bars(&[0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF], true), []);
        let out = [0, 0, 0, 0, 0, 0xFC, 0xFE, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF];
        assert_eq!(decode_light_bars(&out, true), [LightBar { id: 1, zones: 2 }]);
        assert_eq!(decode_light_bars(&[0; 3], false), []);

        let right = LightBar { id: 4, zones: 3 };
        assert_eq!(light_bar_switch(right, true, false), [0x10, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xD5, 0xFF, 0, 0]);
        assert_eq!(light_bar_switch(right, false, false)[8], 0xC0);
        let rear = LightBar { id: 8, zones: 5 };
        assert_eq!(
            light_bar_switch(rear, true, true),
            [0x10, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x55, 0xFD, 0, 0]
        );
        // R 0x11, G 0x22, B 0x33 on the right bar's zone 2: bar 4 in byte 4, zone bit 2 in byte 5.
        assert_eq!(light_bar_color_input(right, 2, Rgb::new(0x11, 0x22, 0x33)), 0x0204_3322_1100);
        assert_eq!(light_bar_color_input(LightBar { id: 1, zones: 2 }, 1, Rgb::new(0, 0, 0)), 0x0101_0000_0000);
        assert_eq!(
            light_bar_record(LightBarEffect::Breathing.wire(), 3, 100, Rgb::new(1, 2, 3)),
            [1, 3, 100, 0, 1, 1, 2, 3, 3, 2, 0, 0, 0, 0, 0, 0]
        );
        for (i, e) in (0..).zip(LightBarEffect::ALL) {
            assert_eq!(LightBarEffect::from_u8(i), Some(e));
        }
        assert_eq!(LightBarEffect::from_u8(11), None);
        assert_eq!(LightBarEffect::Twinkling.wire(), 7);
        assert!(!LightBarEffect::Neon.takes_color() && LightBarEffect::Twinkling.takes_color());
    }

    #[test]
    fn dust_defender_and_adaptive_charging_decode() {
        assert_eq!(decode_dust_defender_running(0x0100_0000), Ok(true));
        assert_eq!(decode_dust_defender_running(0x0200_0000), Ok(false));
        assert_eq!(decode_dust_defender_running(0x0100_0001), Err(FirmwareError::Unsupported));
        let on = AdaptiveCharging { on: true, start: (23, 30), stop: (7, 0) };
        assert_eq!(decode_adaptive_charging(&[vec![0, 0], vec![1], vec![23, 30], vec![7, 0]]), Some(on));
        assert_eq!(decode_adaptive_charging(&[vec![0], vec![1], vec![0x1E17], vec![7]]), Some(on));
        assert_eq!(decode_adaptive_charging(&[vec![0], vec![0xFF], vec![0, 0], vec![0, 0]]), None);
        assert_eq!(decode_adaptive_charging(&[vec![0], vec![0], vec![], vec![0, 0]]), None);
        assert!(!decode_adaptive_charging(&[vec![0], vec![0], vec![255, 255], vec![255, 255]]).unwrap().on);
    }

    #[test]
    fn direct_fan_speed_sends_the_percentage() {
        assert_eq!(fan_speed_direct_input(0, 50), Some(0x3201));
        assert_eq!(fan_speed_direct_input(3, 100), Some(0x6404));
        assert_eq!(fan_speed_direct_input(4, 0), Some(0x0005));
        assert_eq!(fan_speed_direct_input(0, 101), None);
        // The calibrated form differs (50 % duty needs 60 % on the PT515-51's CPU fan).
        assert_ne!(fan_speed_input(0, 50), fan_speed_direct_input(0, 50));
    }

    #[test]
    fn events() {
        assert_eq!(decode_event(&[7, 4, 0, 0, 0, 0, 0, 0]), Some(HwEvent::TurboKey));
        assert_eq!(decode_event(&[7, 4]), Some(HwEvent::TurboKey));
        assert_eq!(decode_event(&[7, 5, 1]), Some(HwEvent::ModeKey));
        assert_eq!(decode_event(&[7, 6, 0]), Some(HwEvent::Other(7, 6)));
        assert_eq!(decode_event(&[1, 0, 0]), Some(HwEvent::Handled));
        assert_eq!(decode_event(&[7]), None);
        assert_eq!(decode_event(&[]), None);
    }

    #[test]
    fn predator_key() {
        assert!(is_predator_key(0x75, true, 0xFF));
        assert!(!is_predator_key(0x75, false, 0xFF)); // plain 0x75 is not extended
        assert!(!is_predator_key(0x75, true, 0x2E));
        assert!(!is_predator_key(0x74, true, 0xFF));
        // Remapped to Launch App 1 (captured after the remap).
        assert!(is_predator_key(0x6B, true, 0xB6));
        assert!(!is_predator_key(0x6B, false, 0xB6));
        assert!(!is_predator_key(0x6B, true, 0xFF));
        // Regression: what raw input actually delivers after the remap (original scan, new key).
        assert!(is_predator_key(0x75, true, 0xB6));
        assert!(!is_predator_key(0x75, false, 0xB6));
        assert!(!is_predator_key(0x30, true, 0xB6));
    }

    #[test]
    fn running_gpu_mode_from_adapters() {
        // Seen on the PT515-51 in Discrete mode: NVIDIA plus a virtual adapter, no Intel.
        let discrete = ["PCI\\VEN_10DE&DEV_1ED0&SUBSYS_132D1025&REV_A1", "ROOT\\DISPLAY\\0000"];
        assert_eq!(running_gpu_mode(&discrete), GpuMode::Discrete);
        let hybrid = ["PCI\\VEN_8086&DEV_3E9B&SUBSYS_132D1025&REV_02", "PCI\\VEN_10DE&DEV_1ED0"];
        assert_eq!(running_gpu_mode(&hybrid), GpuMode::Hybrid);
        assert_eq!(running_gpu_mode(&["pci\\ven_8086&dev_3e9b"]), GpuMode::Hybrid);
        assert_eq!(running_gpu_mode::<&str>(&[]), GpuMode::Discrete);
    }

    #[test]
    fn coolboost_encoding() {
        assert_eq!(coolboost_set_input(true), 0x1_0007);
        assert_eq!(coolboost_set_input(false), 0x0_0007);
        // Probe on the PT515-51: 0x10000 = OK, off.
        assert_eq!(decode_coolboost(0x1_0000), Ok(false));
        assert_eq!(decode_coolboost(0x1_0100), Ok(true));
        // APGeAction error codes.
        assert_eq!(decode_coolboost(0xE2), Err(FirmwareError::Status(0xE2)));
    }

    #[test]
    fn win_key_encoding() {
        assert_eq!(win_key_set_input(true), 0x0100_0002);
        assert_eq!(win_key_set_input(false), 0x0000_0002);
        // PT515-51 before and after enabling the keys (byte 6, LCD overdrive, untouched).
        assert_eq!(decode_win_key(0x0001_0000_0000_0100), Ok(false));
        assert_eq!(decode_win_key(0x0001_0000_0100_0100), Ok(true));
        assert_eq!(decode_win_key(0x1), Err(FirmwareError::Unsupported));
    }

    #[test]
    fn lcd_overdrive_encoding() {
        assert_eq!(lcd_overdrive_set_input(true), 0x1_0000_0000_0010);
        assert_eq!(lcd_overdrive_set_input(false), 0x10);
        // PT515-51: overdrive on, Win key off.
        assert_eq!(decode_lcd_overdrive(0x0001_0000_0000_0100), Ok(true));
        assert_eq!(decode_lcd_overdrive(0x0000_0000_0100_0100), Ok(false));
    }

    #[test]
    fn fan_duty_encoding() {
        assert_eq!(Sensor::CpuFan.duty_input(), Some(0xC01));
        assert_eq!(Sensor::GpuFan.duty_input(), Some(0x1001));
        assert_eq!(Sensor::Fan3.duty_input(), Some(0x1101));
        assert_eq!(Sensor::CpuTemp.duty_input(), None);
        // PT515-51 readings: 38 %; out of range; unsupported.
        assert_eq!(decode_duty(0x2600), Ok(Some(38)));
        assert_eq!(decode_duty(0x6500), Ok(None));
        assert_eq!(decode_duty(0x1), Err(FirmwareError::Unsupported));
    }

    #[test]
    fn usb_charge_encoding() {
        // Writes and read-backs captured on the PT515-51.
        assert_eq!(usb_charge_set_input(20), 0x14_0F04);
        assert_eq!(usb_charge_set_input(30), 0x1E_0F04);
        assert_eq!(usb_charge_set_input(0), 0x0A_1F04);
        assert_eq!(decode_usb_charge(0x1E_0F00), Ok(30));
        assert_eq!(decode_usb_charge(0x0A_1F00), Ok(0));
        // AN515-57 before the first write (opensense): neither on nor off, shown as off.
        assert_eq!(decode_usb_charge(0x6400), Ok(0));
        assert_eq!(USB_CHARGE_FLOORS.map(usb_charge_label), ["Off", "Until 10%", "Until 20%", "Until 30%"]);
    }

    #[test]
    fn kb_timeout_encoding() {
        // Captured on the PT515-51 (brightness 100, then timeouts 120 and 30).
        assert_eq!(decode_kb_timeout(0x7864_0008_0000), Ok((100, 120)));
        let set = |b, s| kb_timeout_set_input(KB_TIMEOUT_SELECTOR, b, s);
        assert_eq!(kb_timeout_get_input(KB_TIMEOUT_SELECTOR), 0x8_8401);
        assert_eq!(set(100, 30), 0x1E64_0008_8402);
        assert_eq!(kb_timeout_set_input(0x88, 100, 30), 0x1E64_0008_8802);
        // The nearest brightness level.
        assert_eq!([13, 40, 87, 88, 255].map(|b| byte(set(b, 0), 4)), [25, 50, 75, 100, 100]);
        assert_eq!(set(100, 0), 0x0064_0008_8402);
        assert_eq!(decode_kb_timeout(0xE2), Err(FirmwareError::Status(0xE2)));
        assert_eq!(KB_TIMEOUTS.map(kb_timeout_label), ["Never", "30 s", "1 min", "2 min"]);
    }

    #[test]
    fn enum_round_trips() {
        for m in [FanMode::Auto, FanMode::Max, FanMode::Custom] {
            assert_eq!(FanMode::parse(m.as_str()), Some(m));
            assert_eq!(FanMode::from_bits(m as u64), Some(m));
        }
        assert_eq!(FanMode::parse("Auto"), None);
        assert_eq!(FanMode::from_bits(0), None);
        for e in KbEffect::ALL {
            assert_eq!(KbEffect::from_u8(e as u8), Some(e));
        }
        assert_eq!(KbEffect::from_u8(8), None);
        for g in GpuOc::ALL {
            assert_eq!(GpuOc::from_u8(g as u8), Some(g));
        }
    }

    fn all_distinct<T: PartialEq>(v: &[T]) -> bool {
        v.iter().enumerate().all(|(i, a)| v[i + 1..].iter().all(|b| a != b))
    }

    const METHODS: [Method; Method::COUNT] = [
        Method::SetGamingProfile,
        Method::GetGamingProfile,
        Method::SetGamingLed,
        Method::GetGamingLed,
        Method::GetGamingSysInfo,
        Method::SetGamingRgbKb,
        Method::GetGamingRgbKb,
        Method::SetGamingFanBehavior,
        Method::GetGamingFanBehavior,
        Method::SetGamingFanSpeed,
        Method::GetGamingFanSpeed,
        Method::SetGamingKbBacklight,
        Method::GetGamingKbBacklight,
        Method::SetGamingMiscSetting,
        Method::GetGamingMiscSetting,
        Method::GetGamingFanTable,
        Method::GetGamingLedBehavior,
        Method::SetGamingLedBehavior,
        Method::GetGamingLedColor,
        Method::SetGamingLedColor,
        Method::ApgeGetFunction,
        Method::ApgeSetFunction,
        Method::GetBatteryHealthControlStatus,
        Method::SetBatteryHealthControl,
        Method::GetBatteryFunctionData,
        Method::GetBattInfoInterface,
    ];

    #[test]
    fn method_table() {
        for (i, m) in METHODS.iter().enumerate() {
            assert_eq!(m.index(), i, "{m:?}");
        }
        assert!(all_distinct(&METHODS.map(Method::name)));
        for m in METHODS {
            let class = match m {
                Method::ApgeGetFunction | Method::ApgeSetFunction => "APGeAction",
                Method::GetBatteryHealthControlStatus
                | Method::SetBatteryHealthControl
                | Method::GetBatteryFunctionData
                | Method::GetBattInfoInterface => "BatteryControl",
                _ => "AcerGamingFunction",
            };
            assert_eq!(m.class(), class, "{m:?}");
            let (ins, outs) = m.arg_names();
            assert_eq!(m.params(), (ins[0], outs[0]));
            if class != "BatteryControl" {
                assert_eq!((ins.len(), outs.len()), (1, 1), "{m:?}");
            }
        }
        assert_eq!(Method::ApgeGetFunction.params(), ("uiInput", "uiOutput"));
        assert_eq!(Method::SetGamingRgbKb.params(), ("gmInput", "gmOutput"));
        assert_eq!(
            Method::GetBatteryHealthControlStatus.arg_names(),
            (&["uBatteryNo", "uFunctionQuery", "uReserved"][..], &["uFunctionList", "uReturn", "uFunctionStatus"][..])
        );
        assert_eq!(Method::SetBatteryHealthControl.arg_names().0.len(), 4);
    }

    #[test]
    fn status_byte_limits() {
        assert_eq!(check(0x100), Ok(1));
        assert_eq!(check(0xFF00), Ok(0xFF));
        assert_eq!(check(!0xFF), Ok(u64::MAX >> 8));
        assert_eq!(check(3), Err(FirmwareError::Status(3)));
        assert_eq!(check(0xFF), Err(FirmwareError::Status(0xFF)));
        assert_eq!(check(u64::MAX), Err(FirmwareError::Status(0xFF)));
        // A non-zero status wins over any payload.
        assert_eq!(check(0xDEAD_BEEF_0001), Err(FirmwareError::Unsupported));
        assert_eq!(check(0xDEAD_BEEF_0002), Err(FirmwareError::InvalidParam));
    }

    #[test]
    fn firmware_error_display() {
        assert_eq!(FirmwareError::Unsupported.to_string(), "not supported by this model");
        assert_eq!(FirmwareError::InvalidParam.to_string(), "invalid parameter");
        assert_eq!(FirmwareError::Status(0xE2).to_string(), "firmware status 0xe2");
        assert_eq!(FirmwareError::Status(3).to_string(), "firmware status 0x03");
    }

    #[test]
    fn every_decoder_reports_status_errors() {
        let decoders: [fn(u64) -> Result<(), FirmwareError>; 12] = [
            |o| decode_sensor(o).map(|_| ()),
            |o| decode_duty(o).map(|_| ()),
            |o| decode_fan_mode(0, o).map(|_| ()),
            |o| decode_fan_mode(FAN_SLOTS - 1, o).map(|_| ()),
            |o| decode_turbo_led(o).map(|_| ()),
            |o| decode_coolboost(o).map(|_| ()),
            |o| decode_win_key(o).map(|_| ()),
            |o| decode_lcd_overdrive(o).map(|_| ()),
            |o| decode_kb_timeout(o).map(|_| ()),
            |o| decode_usb_charge(o).map(|_| ()),
            |o| decode_misc(o).map(|_| ()),
            |o| decode_rgb(o).map(|_| ()),
        ];
        for (i, decode) in decoders.iter().enumerate() {
            assert_eq!(decode(0), Ok(()), "decoder {i}");
            assert_eq!(decode(0xFEFE_FEFE_FEFE_FE00), Ok(()), "decoder {i}");
            assert_eq!(decode(0xFFFF_0001), Err(FirmwareError::Unsupported), "decoder {i}");
            assert_eq!(decode(0xFFFF_0002), Err(FirmwareError::InvalidParam), "decoder {i}");
            for s in [3u8, 0x7F, 0xE2, 0xFF] {
                assert_eq!(decode(0xFFFF_0000 | u64::from(s)), Err(FirmwareError::Status(s)), "decoder {i}");
            }
        }
    }

    #[test]
    fn decoders_on_zero_payload() {
        assert_eq!(decode_sensor(0), Ok(0));
        assert_eq!(decode_duty(0), Ok(Some(0)));
        assert_eq!(decode_coolboost(0), Ok(false));
        assert_eq!(decode_win_key(0), Ok(false));
        assert_eq!(decode_lcd_overdrive(0), Ok(false));
        assert_eq!(decode_kb_timeout(0), Ok((0, 0)));
        assert_eq!(decode_usb_charge(0), Ok(0));
        assert_eq!(decode_misc(0), Ok(0));
        assert_eq!(decode_rgb(0), Ok(Rgb::default()));
        for slot in 0..FAN_SLOTS {
            assert_eq!(decode_fan_mode(slot, 0), Ok(None), "slot {slot}");
        }
    }

    #[test]
    fn sensor_reading_limits() {
        assert_eq!(decode_sensor(0xFF_FF00), Ok(u16::MAX));
        assert_eq!(decode_sensor(!0xFF), Ok(u16::MAX));
        // Bit 16 of the reading is dropped.
        assert_eq!(decode_sensor(0x0100_0000), Ok(0));
        assert_eq!(decode_duty(0x6400), Ok(Some(100)));
        assert_eq!(decode_duty(0xFF00), Ok(None));
        // 256 does not fit a percentage.
        assert_eq!(decode_duty(0x1_0000), Ok(None));
        assert_eq!(decode_duty(0xFFFF_0000_2600), Ok(Some(38)));
        assert_eq!(decode_duty(0x2), Err(FirmwareError::InvalidParam));
    }

    #[test]
    fn sensor_formatting_limits() {
        assert_eq!(format_sensor(Sensor::CpuTemp, Some(1), None), "CPU: 1 °C");
        assert_eq!(format_sensor(Sensor::GpuTemp, Some(125), None), "GPU: 125 °C");
        assert_eq!(format_sensor(Sensor::SysTemp, Some(126), None), "System: --");
        assert_eq!(format_sensor(Sensor::SysTemp, None, None), "System: --");
        // A temperature has no duty, and a fan-sized reading is not a temperature.
        assert_eq!(format_sensor(Sensor::CpuTemp, Some(77), Some(50)), "CPU: 77 °C");
        assert_eq!(format_sensor(Sensor::CpuTemp, Some(3000), None), "CPU: --");
        assert_eq!(format_sensor(Sensor::CpuFan, Some(12000), Some(100)), "CPU fan: 12000 RPM, 100%");
        assert_eq!(format_sensor(Sensor::GpuFan, Some(12001), None), "GPU fan: --");
        assert_eq!(format_sensor(Sensor::Fan3, Some(2000), Some(0)), "Fan 3: 2000 RPM, 0%");
        assert_eq!(format_sensor(Sensor::Fan3, None, Some(40)), "Fan 3: --");
    }

    #[test]
    fn sensor_table() {
        assert_eq!(Sensor::ALL.map(|s| s as u8), [0x01, 0x0A, 0x03, 0x02, 0x06, 0x09]);
        assert_eq!(Sensor::ALL.map(Sensor::is_temp), [true, true, true, false, false, false]);
        assert_eq!(Sensor::ALL.map(Sensor::label), ["CPU", "GPU", "System", "CPU fan", "GPU fan", "Fan 3"]);
        for s in Sensor::ALL {
            assert_eq!(s.input(), (u64::from(s as u8) << 8) | 1);
            assert_eq!(s.duty_input().is_some(), !s.is_temp(), "{s:?}");
        }
        // Duty ids never collide with each other or with the sensors themselves.
        let inputs: Vec<u64> = Sensor::ALL
            .map(Sensor::input)
            .into_iter()
            .chain(Sensor::ALL.into_iter().filter_map(Sensor::duty_input))
            .collect();
        assert_eq!(inputs.len(), 9);
        assert!(all_distinct(&inputs));
    }

    #[test]
    fn fan_mode_bits_and_names() {
        assert_eq!(FanMode::from_bits(0b101), Some(FanMode::Auto));
        assert_eq!(FanMode::from_bits(0b100), None);
        assert_eq!(FanMode::from_bits(u64::MAX), Some(FanMode::Custom));
        for s in ["", "AUTO", "Max", " auto", "auto ", "custom\n", "manual"] {
            assert_eq!(FanMode::parse(s), None, "{s:?}");
        }
    }

    #[test]
    fn fan_mode_of_each_slot() {
        // Every slot holds a different code; neighbours' bits must not leak into a slot.
        let codes = [1u64, 2, 3, 0, 3, 2, 1, 3];
        let payload = codes.iter().enumerate().fold(0, |acc, (slot, c)| acc | c << (2 * slot));
        // Bits past the last slot are ignored.
        let output = (payload | 0xFF << 16) << 8;
        for slot in 0..FAN_SLOTS {
            assert_eq!(decode_fan_mode(slot, output), Ok(FanMode::from_bits(codes[slot as usize])), "slot {slot}");
        }
    }

    #[test]
    fn fan_behavior_reads_back_per_slot() {
        let all = 0b11001;
        let modes = [FanMode::Auto, FanMode::Max, FanMode::Custom];
        for cpu_mode in modes {
            for gpu_mode in modes {
                let input = fan_behavior_input(&[(FanGroup::Cpu, cpu_mode), (FanGroup::Gpu, gpu_mode)], all);
                assert_eq!(input & 0xFFFF, u64::from(all));
                // GetGamingFanBehavior returns the same 2-bit codes right above the status byte.
                let output = (input >> 16) << 8;
                assert_eq!(decode_fan_mode(0, output), Ok(Some(cpu_mode)));
                assert_eq!(decode_fan_mode(3, output), Ok(Some(gpu_mode)));
                assert_eq!(decode_fan_mode(4, output), Ok(Some(gpu_mode)));
                assert_eq!(decode_fan_mode(1, output), Ok(None));
                assert_eq!(decode_fan_mode(2, output), Ok(None));
            }
        }
    }

    #[test]
    fn fan_behavior_present_mask() {
        let items = [(FanGroup::Cpu, FanMode::Max), (FanGroup::Gpu, FanMode::Custom)];
        assert_eq!(fan_behavior_input(&items, u32::MAX), fan_behavior_input(&items, 0b11001));
        // Slots no group uses address nothing.
        assert_eq!(fan_behavior_input(&items, 0b1110_0110), 0);
        // Only the second GPU-side fan.
        assert_eq!(fan_behavior_input(&items, 0b10000), 0x10 | (0b11 << 24));
        assert_eq!(fan_behavior_input(&items, 0b00001), 0x01 | (0b10 << 16));
    }

    #[test]
    fn fan_group_table() {
        for (i, g) in FanGroup::ALL.iter().enumerate() {
            assert_eq!(g.index(), i);
        }
        assert_eq!(FanGroup::ALL.map(FanGroup::label), ["CPU", "GPU"]);
        let slots: Vec<u32> = FanGroup::ALL.iter().flat_map(|g| g.slots().iter().copied()).collect();
        assert!(all_distinct(&slots));
        assert!(slots.iter().all(|&s| s < FAN_SLOTS));
        assert_eq!(slots.iter().map(|&s| fan_speed_id(s)).collect::<Vec<_>>(), [1, 4, 5]);
        assert_eq!(fan_speed_id(FAN_SLOTS - 1), 8);
        assert_eq!(fan_speed_id(u32::MAX), 1 << 32);
    }

    #[test]
    fn fan_duty_tables_are_well_formed() {
        for table in [&CPU_FAN_DUTY, &GPU_FAN_DUTY] {
            assert_eq!((table[0], table[table.len() - 1]), ((0, 0), (100, 100)));
            // interpolate divides by each segment's width in both directions.
            for w in table.windows(2) {
                assert!(w[0].0 < w[1].0 && w[0].1 < w[1].1, "{w:?}");
            }
        }
        for (c, g) in CPU_FAN_DUTY.iter().zip(&GPU_FAN_DUTY) {
            assert_eq!(c.0, g.0);
            assert!(g.1 <= c.1, "GPU fans run lower: {c:?} {g:?}");
        }
    }

    #[test]
    fn fan_duty_at_and_between_table_points() {
        for (slot, table) in [(0, &CPU_FAN_DUTY), (3, &GPU_FAN_DUTY), (4, &GPU_FAN_DUTY)] {
            for &(fw, duty) in table {
                assert_eq!(fan_duty_of(slot, fw), duty, "slot {slot} firmware {fw}");
                assert_eq!(firmware_fan_pct(slot, duty), fw, "slot {slot} duty {duty}");
            }
        }
        assert_eq!(fan_duty_of(0, 85), 70);
        assert_eq!(fan_duty_of(3, 95), 87);
        assert_eq!(fan_duty_of(0, 15), 5);
        // 3.5 rounds up.
        assert_eq!(fan_duty_of(0, 10), 4);
        assert_eq!(firmware_fan_pct(0, 70), 85);
        assert_eq!(firmware_fan_pct(3, 3), 10);
        assert_eq!(firmware_fan_pct(0, 1), 3);
        assert_eq!(firmware_fan_pct(0, 99), 100);
    }

    #[test]
    fn fan_duty_outside_calibrated_range() {
        for slot in [0, 3, 4] {
            for v in [101, 200, u8::MAX] {
                assert_eq!(fan_duty_of(slot, v), 100, "slot {slot} firmware {v}");
                assert_eq!(firmware_fan_pct(slot, v), 100, "slot {slot} duty {v}");
            }
        }
        // Every slot but 0 is a GPU-side fan.
        for slot in [1, 2, 5, FAN_SLOTS - 1, u32::MAX] {
            assert_eq!(fan_duty_of(slot, 80), 55, "slot {slot}");
            assert_eq!(firmware_fan_pct(slot, 55), 80, "slot {slot}");
        }
    }

    #[test]
    fn fan_duty_of_is_monotonic_and_invertible() {
        for slot in [0, 3] {
            let mut last = 0;
            for fw in 0..=100u8 {
                let d = fan_duty_of(slot, fw);
                assert!(d >= last && d <= 100, "slot {slot} firmware {fw}");
                last = d;
                // The low end is flat (0.3 duty points per firmware point), so a duty rounded to
                // a whole point can land up to 2 firmware points away.
                assert!(firmware_fan_pct(slot, d).abs_diff(fw) <= 2, "slot {slot} firmware {fw} -> {d}");
            }
        }
        for v in 0..=u8::MAX {
            assert!(fan_duty_of(3, v) <= fan_duty_of(0, v), "firmware {v}");
            assert!(firmware_fan_pct(3, v) >= firmware_fan_pct(0, v), "duty {v}");
        }
    }

    #[test]
    fn interpolate_both_directions() {
        let t = [(0, 0), (10, 100)];
        assert_eq!(interpolate(&t, 0, false), 0);
        assert_eq!(interpolate(&t, 5, false), 50);
        assert_eq!(interpolate(&t, 10, false), 100);
        assert_eq!(interpolate(&t, 50, true), 5);
        // Past the last point: its value.
        assert_eq!(interpolate(&t, 11, false), 100);
        assert_eq!(interpolate(&t, u8::MAX, true), 10);
    }

    #[test]
    fn fan_speed_input_for_every_duty() {
        for slot in [0, 3, 4] {
            for d in 0..=100 {
                let v = fan_speed_input(slot, d).unwrap();
                assert_eq!(v & 0xFF, fan_speed_id(slot));
                assert_eq!(v >> 8, u64::from(firmware_fan_pct(slot, d)));
                assert!(v >> 8 <= 100);
            }
            for d in 101..=u8::MAX {
                assert_eq!(fan_speed_input(slot, d), None);
            }
        }
        assert_eq!(fan_speed_input(0, 100), Some(0x6401));
        assert_eq!(fan_speed_input(4, 100), Some(0x6405));
    }

    #[test]
    fn turbo_led_reads_two_bits() {
        assert_eq!(decode_turbo_led(0x200), Ok(false));
        assert_eq!(decode_turbo_led(0x300), Ok(false));
        // Bits above bit 1 are ignored.
        assert_eq!(decode_turbo_led(0x500), Ok(true));
        assert_eq!(decode_turbo_led(0xFFFF_FD00), Ok(true));
        assert_eq!(decode_turbo_led(0xFFFF_FC00), Ok(false));
        assert_eq!(decode_turbo_led(0x2), Err(FirmwareError::InvalidParam));
        assert_eq!((TURBO_LED_ON & 0xFFFF, TURBO_LED_OFF & 0xFFFF), (TURBO_LED_ID, TURBO_LED_ID));
        assert_eq!((TURBO_LED_ON >> 16, TURBO_LED_OFF >> 16), (1, 0));
    }

    #[test]
    fn misc_round_trip_and_masking() {
        for idx in [MiscSetting::Turbo, MiscSetting::GpuMode, MiscSetting::GpuOc, MiscSetting::BootAnimation] {
            for v in 0..=u8::MAX {
                let input = misc_input(idx, v);
                assert_eq!(input & 0xFF, idx as u64);
                assert_eq!(decode_misc(input & !0xFF), Ok(v), "{idx:?} {v}");
            }
        }
        // One byte is read back.
        assert_eq!(decode_misc(0xFFFF_FF00), Ok(0xFF));
        assert_eq!(decode_misc(0x1_2300), Ok(0x23));
        // GPU OC is read back with 0x20 set; the caller masks it off.
        assert_eq!(decode_misc(0x2200).map(GpuOc::from_u8), Ok(None));
        assert_eq!(decode_misc(0x2200).map(|v| GpuOc::from_u8(v & 0x0F)), Ok(Some(GpuOc::Turbo)));
    }

    #[test]
    fn gpu_mode_and_oc_values() {
        for m in [GpuMode::Hybrid, GpuMode::Discrete] {
            assert_eq!(GpuMode::from_u8(m as u8), Some(m));
        }
        assert_eq!(GpuMode::from_u8(1), Some(GpuMode::Hybrid));
        assert_eq!(GpuMode::from_u8(u8::MAX), None);
        assert_eq!((GpuMode::Hybrid.label(), GpuMode::Discrete.label()), ("Hybrid (Optimus)", "Discrete only"));
        for (i, g) in GpuOc::ALL.iter().enumerate() {
            assert_eq!(*g as usize, i);
        }
        assert!(GpuOc::ALL.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(GpuOc::from_u8(u8::MAX), None);
        assert_eq!(GpuOc::ALL.map(GpuOc::label), ["Normal", "Faster", "Turbo"]);
    }

    #[test]
    fn running_gpu_mode_needs_intel_prefix() {
        // Intel's vendor id elsewhere in the id is not an Intel adapter.
        assert_eq!(running_gpu_mode(&["PCI\\VEN_10DE&DEV_1ED0&SUBSYS_80861025"]), GpuMode::Discrete);
        assert_eq!(running_gpu_mode(&["ROOT\\VEN_8086"]), GpuMode::Discrete);
        assert_eq!(running_gpu_mode(&["PCI\\VEN_808"]), GpuMode::Discrete);
        assert_eq!(running_gpu_mode(&[""]), GpuMode::Discrete);
        assert_eq!(running_gpu_mode(&["PCI\\VEN_8086"]), GpuMode::Hybrid);
        assert_eq!(running_gpu_mode(&["Pci\\Ven_8086&Dev_3E9B"]), GpuMode::Hybrid);
        let owned = vec![String::from("ROOT\\DISPLAY\\0000"), String::from("PCI\\VEN_8086&DEV_3E9B")];
        assert_eq!(running_gpu_mode(&owned), GpuMode::Hybrid);
    }

    #[test]
    fn next_gpu_mode_is_the_running_one_unless_switched() {
        for running in [GpuMode::Hybrid, GpuMode::Discrete] {
            // Nothing chosen since Windows started (the reported bug: Hybrid running, box on
            // Discrete because the firmware read 2).
            assert_eq!(next_gpu_mode(running, None, None), running);
            // A firmware that lists its modes reports the setting, Automatic included.
            for m in [GpuMode::Hybrid, GpuMode::Discrete, GpuMode::Auto] {
                assert_eq!(next_gpu_mode(running, None, Some(m)), m);
                assert_eq!(next_gpu_mode(running, Some(GpuMode::Hybrid as u8), Some(m)), GpuMode::Hybrid);
            }
            // Chosen this session: shown until the restart, also when switched back.
            assert_eq!(next_gpu_mode(running, Some(GpuMode::Hybrid as u8), None), GpuMode::Hybrid);
            assert_eq!(next_gpu_mode(running, Some(GpuMode::Discrete as u8), None), GpuMode::Discrete);
            assert_eq!(next_gpu_mode(running, Some(GpuMode::Auto as u8), None), GpuMode::Auto);
            // A value that is not a GPU mode is ignored.
            for bad in [0, 4, u8::MAX] {
                assert_eq!(next_gpu_mode(running, Some(bad), None), running);
            }
        }
    }

    #[test]
    fn coolboost_limits() {
        assert_eq!(COOLBOOST_GET & 0xFF, 7);
        assert_eq!(coolboost_set_input(true) & 0xFFFF, 7);
        assert_eq!(decode_coolboost(0x200), Ok(false));
        assert_eq!(decode_coolboost(0xFF00), Ok(false));
        // Only byte 1 is the state.
        assert_eq!(decode_coolboost(0xFFFF_0100), Ok(true));
        assert_eq!(decode_coolboost(0x2), Err(FirmwareError::InvalidParam));
    }

    #[test]
    fn profile_word_round_trips() {
        assert_eq!(PROFILE_GET, 0);
        for on in [false, true] {
            // Get returns the bytes in the places the setter writes them; byte 0 becomes the status.
            assert_eq!(decode_win_key(win_key_set_input(on) & !0xFF), Ok(on));
            assert_eq!(decode_lcd_overdrive(lcd_overdrive_set_input(on) & !0xFF), Ok(on));
        }
        // The select bit for byte n is bit n - 2.
        assert_eq!(win_key_set_input(true) & 0xFF, 1 << (3 - 2));
        assert_eq!(lcd_overdrive_set_input(true) & 0xFF, 1 << (6 - 2));
        // Each setting reads only its own byte.
        let others = 0xFEFE_FEFE_FEFE_FE00 & !(0xFF << 24) & !(0xFF << 48);
        assert_eq!(decode_win_key(others), Ok(false));
        assert_eq!(decode_lcd_overdrive(others), Ok(false));
        assert_eq!(decode_win_key(others | 1 << 24), Ok(true));
        assert_eq!(decode_lcd_overdrive(others | 1 << 48), Ok(true));
        // Only 1 means on; 0xFF means the laptop doesn't have it.
        assert_eq!(decode_win_key(2 << 24), Ok(false));
        assert_eq!(decode_win_key(0xFF << 24), Err(FirmwareError::Unsupported));
        assert_eq!(decode_lcd_overdrive(2 << 48), Ok(false));
        assert_eq!(decode_lcd_overdrive(0xFF << 48), Err(FirmwareError::Unsupported));
    }

    #[test]
    fn kb_timeout_round_trip_and_limits() {
        // The brightness goes out as the nearest of 0, 25, 50, 75 and 100.
        let level = |b: u8| [0u8, 25, 50, 75, 100].into_iter().rev().min_by_key(|l| l.abs_diff(b)).unwrap();
        for b in 0..=u8::MAX {
            for s in 0..=u8::MAX {
                assert_eq!(
                    decode_kb_timeout(kb_timeout_set_input(KB_TIMEOUT_SELECTOR, b, s) & !0xFF),
                    Ok((level(b), s))
                );
            }
        }
        // Set differs from get only in byte 0 (read 1, write 2).
        assert_eq!(kb_timeout_set_input(KB_TIMEOUT_SELECTOR, 0, 0), kb_timeout_get_input(KB_TIMEOUT_SELECTOR) + 1);
        assert_eq!(decode_kb_timeout(!0xFF), Ok((0xFF, 0xFF)));
        assert_eq!(decode_kb_timeout(0xFFFF_0000_0000_0000), Ok((0, 0)));
        assert_eq!(decode_kb_timeout(0xFFFF_FF00), Ok((0, 0)));
        assert_eq!(decode_kb_timeout(0x1), Err(FirmwareError::Unsupported));
    }

    #[test]
    fn kb_timeout_labels() {
        assert_eq!(kb_timeout_label(1), "1 s");
        assert_eq!(kb_timeout_label(59), "59 s");
        assert_eq!(kb_timeout_label(60), "1 min");
        assert_eq!(kb_timeout_label(90), "90 s");
        assert_eq!(kb_timeout_label(240), "4 min");
        assert_eq!(kb_timeout_label(u8::MAX), "255 s");
        assert!(all_distinct(&KB_TIMEOUTS.map(kb_timeout_label)));
    }

    #[test]
    fn usb_charge_round_trip_and_limits() {
        for f in USB_CHARGE_FLOORS {
            assert_eq!(usb_charge_set_input(f) & 0xFF, USB_CHARGE_GET & 0xFF);
            assert_eq!(decode_usb_charge(usb_charge_set_input(f) & !0xFF), Ok(f), "floor {f}");
        }
        assert_eq!(usb_charge_set_input(10), 0x0A_0F04);
        assert_eq!(usb_charge_set_input(u8::MAX), 0xFF_0F04);
        // On with floors the window does not offer.
        assert_eq!(decode_usb_charge(0x00_0F00), Ok(0));
        assert_eq!(decode_usb_charge(0x64_0F00), Ok(100));
        assert_eq!(decode_usb_charge(0xFF_0F00), Ok(0xFF));
        // Bytes above the floor are ignored.
        assert_eq!(decode_usb_charge(0xFFFF_FF14_0F00), Ok(20));
        // Any state but 0x0F reads as off.
        for state in [0x00, 0x0E, 0x10, 0x1F, 0x8F, 0xFF] {
            assert_eq!(decode_usb_charge(0x14_0000 | state << 8), Ok(0), "state {state:#x}");
        }
        assert_eq!(usb_charge_label(100), "Until 100%");
    }

    #[test]
    fn rgb_hex_edge_cases() {
        for s in [
            "#",
            "##00AEC7",
            "#00 AEC7",
            " 00AEC7",
            "00AEC7 ",
            "#00AEC7\n",
            "00AEC",
            "0x00AE",
            "-0AEC7",
            "00AEC7#",
            // Six bytes, but not six ASCII digits.
            "#ÿÿÿ",
            "€€",
            "１２",
        ] {
            assert_eq!(Rgb::parse_hex(s), None, "{s:?}");
        }
        assert_eq!(Rgb::parse_hex("#FFFFFF"), Some(Rgb::new(0xFF, 0xFF, 0xFF)));
        assert_eq!(Rgb::parse_hex("000000"), Some(Rgb::default()));
        assert_eq!(Rgb::parse_hex("#aBcDeF"), Some(Rgb::new(0xAB, 0xCD, 0xEF)));
        assert_eq!(Rgb::parse_hex("#abcdef").map(Rgb::to_hex).as_deref(), Some("#ABCDEF"));
    }

    #[test]
    fn rgb_round_trips() {
        for i in 0..=u8::MAX {
            let c = Rgb::new(i, i.wrapping_mul(7), u8::MAX - i);
            let hex = c.to_hex();
            assert_eq!(hex.len(), 7);
            assert_eq!(Rgb::parse_hex(&hex), Some(c));
            assert_eq!(Rgb::parse_hex(&hex[1..]), Some(c));
            assert_eq!(Rgb::from_colorref(c.colorref()), c);
            assert_eq!(c.colorref() >> 24, 0);
        }
        assert_eq!(Rgb::ACER_CYAN.colorref(), 0x00C7_AE00);
        assert_eq!(Rgb::from_colorref(u32::MAX), Rgb::new(0xFF, 0xFF, 0xFF));
        // The high byte of a COLORREF is ignored.
        assert_eq!(Rgb::from_colorref(0xFF00_0000), Rgb::default());
    }

    #[test]
    fn rgb_zone_masks_and_read_back() {
        let c = Rgb::new(0x12, 0x34, 0x56);
        for m in 1..16u8 {
            let input = rgb_zone_input(m, c).unwrap();
            assert_eq!(input & 0xFF, u64::from(m));
            // GetGamingRgbKb returns the color in the bytes the setter takes it in.
            assert_eq!(decode_rgb(input & !0xFF), Ok(c));
        }
        for m in 16..=u8::MAX {
            assert_eq!(rgb_zone_input(m, c), None, "mask {m:#x}");
        }
        assert_eq!(rgb_zone_input(0xF, Rgb::new(0xFF, 0xFF, 0xFF)), Some(0xFFFF_FF0F));
        // Bytes above blue are ignored.
        assert_eq!(decode_rgb(0xFFFF_0302_0100), Ok(Rgb::new(1, 2, 3)));
    }

    #[test]
    fn kb_payload_for_every_effect() {
        let kb = KbBacklight {
            effect: KbEffect::Static,
            speed: 5,
            brightness: 60,
            direction: Direction::LeftToRight,
            color: Rgb::new(1, 2, 3),
        };
        let expected = [
            [0, 0, 60, 0, 0, 0, 0, 0],
            [1, 5, 60, 0, 0, 1, 2, 3],
            [2, 5, 60, 0, 0, 1, 2, 3],
            [3, 5, 60, 8, 1, 0, 0, 0],
            [4, 5, 60, 8, 0, 0, 0, 0],
            [5, 5, 60, 0, 0, 1, 2, 3],
        ];
        for (e, want) in KbEffect::ALL.into_iter().zip(expected) {
            let p = kb_backlight_payload(&KbBacklight { effect: e, ..kb }, KbLayout::Predator3);
            assert_eq!(p[..8], want, "{e:?}");
            assert_eq!(p[8..], want, "{e:?}");
        }
    }

    #[test]
    fn kb_payload_of_the_later_layouts() {
        let kb = KbBacklight {
            effect: KbEffect::Static,
            speed: 5,
            brightness: 60,
            direction: Direction::RightToLeft,
            color: Rgb::new(1, 2, 3),
        };
        let p = |effect, layout| kb_backlight_payload(&KbBacklight { effect, ..kb }, layout);
        let tail = |b: [u8; 2]| [b[0], b[1], 0, 0, 0, 0, 0, 0];
        for (e, want) in [
            (KbEffect::Static, [0, 0, 60, 0, 0, 0, 0, 0]),
            (KbEffect::Neon, [2, 5, 60, 0, 0, 0, 0, 0]),
            (KbEffect::Wave, [3, 5, 60, 0, 2, 0, 0, 0]),
            (KbEffect::Shifting, [4, 5, 60, 0, 2, 1, 2, 3]),
            (KbEffect::Zoom, [5, 5, 60, 0, 0, 1, 2, 3]),
            (KbEffect::Twinkling, [7, 5, 60, 0, 0, 1, 2, 3]),
        ] {
            assert_eq!(p(e, KbLayout::Sense5)[..8], want, "{e:?}");
            assert_eq!(p(e, KbLayout::Sense5)[8..], tail([3, 1]), "{e:?}");
        }
        // NitroSense 3: the static record is what the AN515-58 needs (0, 1 in bytes 8 and 9).
        assert_eq!(p(KbEffect::Static, KbLayout::Nitro3), [0, 0, 60, 0, 0, 0, 0, 0, 0, 1, 60, 0, 0, 0, 0, 0]);
        assert_eq!(p(KbEffect::Wave, KbLayout::Nitro3), [3, 5, 60, 8, 2, 0, 0, 0, 3, 1, 60, 8, 2, 0, 0, 0]);
        assert_eq!(p(KbEffect::Shifting, KbLayout::Nitro3)[..8], [4, 5, 60, 0, 2, 1, 2, 3]);
        assert_eq!([KbLayout::Predator3, KbLayout::Nitro3, KbLayout::Sense5].map(|l| l.effects().len()), [6, 6, 8]);
    }

    #[test]
    fn sensor_list() {
        // The AN515-58's list, 0x0227: ids 1, 2, 3, 6 and 10.
        let list = 0x0227 << 24;
        assert!(Sensor::ALL.iter().all(|s| s.missing_from(list) == (*s == Sensor::Fan3)));
        assert!(!Sensor::Fan3.missing_from(0) && !Sensor::Fan3.missing_from(list | 1));
    }

    #[test]
    fn answers_of_newer_firmware() {
        // Win key: a panel without overdrive answers status 1 with a good Win key byte.
        assert_eq!(decode_win_key(0x00FF_0000_0100_0001), Ok(true));
        assert_eq!(decode_win_key(0x00FF_0000_0000_0001), Ok(false));
        assert!(decode_win_key(0x1).is_err() && decode_win_key(0x00FF_0000_FF00_0001).is_err());
        assert!(decode_lcd_overdrive(0x00FF_0000_0100_0001).is_err());
        // Boot animation: 2 and 3 exist from 2.96 on.
        assert_eq!([0, 1, 2, 3].map(|v| decode_boot_animation(v, true)), [false, true, true, false].map(Some));
        assert_eq!([1, 2, 0xFF].map(|v| decode_boot_animation(v, false)), [Some(true), None, None]);
        // Value 2 of misc 11 is Balanced, which is still sent as 1.
        assert_eq!(OpTransport::Misc.mode(2), Some(OpMode::Balanced));
        assert_eq!(OpTransport::Misc.value(OpMode::Balanced), Some(1));
        assert_eq!(OpTransport::Apge.mode(2), Some(OpMode::Quiet));
        // Adaptive charging: code 1 with zeros is "not there", not "off".
        let zeros = vec![0, 0];
        assert_eq!(decode_adaptive_charging(&[vec![1, 0], vec![0], zeros.clone(), zeros.clone()]), None);
        assert!(decode_adaptive_charging(&[zeros.clone(), vec![0], zeros.clone(), zeros]).is_some_and(|a| !a.on));
        // Battery values: the high word is a status.
        assert_eq!(decode_battery_info(&[vec![412]]), Some(412));
        assert_eq!(decode_battery_info(&[vec![0x1_0000]]), None);
        assert_eq!(decode_battery_boost(0x0000_0100_0000_0000), Ok(true));
    }

    #[test]
    fn modes_follow_the_power_source() {
        use OpMode::{Balanced, Eco, Performance, Quiet, Turbo};
        let all = [Quiet, Balanced, Performance, Turbo, Eco];
        assert_eq!(op_modes_for_power(&all, true, true), all);
        assert_eq!(op_modes_for_power(&all, true, false), [Quiet, Balanced]);
        assert_eq!(op_modes_for_power(&all, false, false), [Quiet, Balanced, Eco]);
        assert_eq!(op_modes_for_power(&all, false, true), [Quiet, Balanced, Eco]);
    }

    #[test]
    fn hotkey_reports() {
        assert_eq!(decode_hid_key(&[4, 0x85, 0xFF]), Some(HidKey::Mode));
        assert_eq!(decode_hid_key(&[4, 0x81, 0xFF]), Some(HidKey::Sense));
        for other in [&[4, 0x85, 0][..], &[4, 0x86, 0xFF], &[4, 0x85], &[]] {
            assert_eq!(decode_hid_key(other), None);
        }
    }

    #[test]
    fn kb_records_read_back() {
        let kb = KbBacklight { effect: KbEffect::Wave, speed: 5, brightness: 75, ..KbBacklight::default() };
        let mut record = kb_backlight_payload(&kb, KbLayout::Sense5).to_vec();
        let back = decode_kb_backlight(&record).unwrap();
        assert_eq!((back.effect, back.speed, back.brightness, back.direction), (kb.effect, 5, 75, kb.direction));
        assert_eq!(decode_kb_backlight(&record[..8]), None);
        record[2] = 101;
        assert_eq!(decode_kb_backlight(&record), None);
        // The newer effects carry the newer tail in the older layout.
        let twinkling = KbBacklight { effect: KbEffect::Twinkling, ..kb };
        assert_eq!(kb_backlight_payload(&twinkling, KbLayout::Nitro3)[8..], [3, 1, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn the_infinity_mirror_has_effects_of_its_own() {
        let front = LightBar { id: 1, zones: 4 };
        let mirror = LightBar { id: 8, zones: 7 };
        assert_eq!(LightBarEffect::offered(&[front]), LightBarEffect::ALL[..6]);
        let effects = LightBarEffect::offered(&[front, mirror]);
        assert_eq!(effects.len(), 10);
        assert!(!effects.contains(&LightBarEffect::Twinkling) && effects.contains(&LightBarEffect::ZoomIn));
        assert_eq!(effects.iter().map(|e| e.wire()).max(), Some(13));
    }

    #[test]
    fn kb_zone_switch_encodings() {
        assert_eq!(kb_zone_switch_input(0b1111), 0x0F00_0000_0008);
        assert_eq!(kb_zone_switch_bytes(0b0101, 12), [8, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0]);
        assert_eq!(kb_zone_switch_bytes(0b1111, 16).len(), 16);
    }

    #[test]
    fn kb_payload_limits() {
        let kb = KbBacklight { effect: KbEffect::Breathing, ..KbBacklight::default() };
        for (speed, sent) in [(0, 0), (KB_MAX_SPEED, 9), (10, 9), (u8::MAX, 9)] {
            assert_eq!(
                kb_backlight_payload(&KbBacklight { speed, ..kb }, KbLayout::Predator3)[1],
                sent,
                "speed {speed}"
            );
        }
        for (brightness, sent) in [(0, 0), (KB_MAX_BRIGHTNESS, 100), (101, 100), (u8::MAX, 100)] {
            assert_eq!(
                kb_backlight_payload(&KbBacklight { brightness, ..kb }, KbLayout::Predator3)[2],
                sent,
                "brightness {brightness}"
            );
        }
        // Static at brightness 0 sends nothing at all, whatever else is set.
        let dark = KbBacklight {
            effect: KbEffect::Static,
            speed: u8::MAX,
            brightness: 0,
            direction: Direction::RightToLeft,
            color: Rgb::new(0xFF, 0xFF, 0xFF),
        };
        assert_eq!(kb_backlight_payload(&dark, KbLayout::Predator3), [0; 16]);
        assert_eq!(kb_backlight_payload(&KbBacklight::default(), KbLayout::Predator3)[..8], [0, 0, 100, 0, 0, 0, 0, 0]);
        assert_eq!(KB_MAX_BRIGHTNESS % KB_BRIGHTNESS_STEP, 0);
    }

    #[test]
    fn kb_effect_table() {
        for (i, e) in (0u8..).zip(KbEffect::ALL) {
            assert_eq!(e as u8, i);
            assert_eq!(KbEffect::from_u8(i), Some(e));
        }
        assert_eq!(KbEffect::from_u8(u8::MAX), None);
        let names = |l: KbLayout| l.effects().iter().map(|e| e.label(l)).collect::<Vec<_>>();
        let later = ["Static", "Breathing", "Neon", "Wave", "Shifting", "Zoom", "Meteor", "Twinkling"];
        assert_eq!((names(KbLayout::Sense5), names(KbLayout::Nitro3)), (later.to_vec(), later[..6].to_vec()));
        assert_eq!(names(KbLayout::Predator3), ["Static", "Twinkling", "Breathing", "Wave", "Zoom", "Meteor"]);
        let ps3 = KbLayout::Predator3;
        let six = |f: &dyn Fn(KbEffect) -> bool| ps3.effects().iter().map(|e| f(*e)).collect::<Vec<_>>();
        assert_eq!(six(&|e| e.uses_color(ps3)), [false, true, true, false, false, true]);
        assert_eq!(six(&|e| e.uses_direction(ps3)), [false, false, false, true, false, false]);
        assert_eq!(six(&|e| e.pattern(ps3) == 8), [false, false, false, true, true, false]);
        assert_eq!((Direction::LeftToRight as u8, Direction::RightToLeft as u8), (1, 2));
    }

    #[test]
    fn event_edge_cases() {
        assert_eq!(decode_event(&[1]), None);
        assert_eq!(decode_event(&[4]), None);
        assert_eq!(decode_event(&[6, 0, 0, 3]), Some(HwEvent::ModeChanged));
        assert_eq!(decode_event(&[0x0C, 1]), Some(HwEvent::KeyboardSlid));
        assert_eq!([1, 2].map(|key| decode_event(&[7, key, 3])), [Some(HwEvent::Handled); 2]);
        for first in [1, 2, 4, 5, 6, 0x10] {
            assert_eq!(decode_event(&[first, 7]), Some(HwEvent::Handled), "{first}");
        }
        assert_eq!(decode_event(&[8, 4]), Some(HwEvent::PowerChanged));
        assert_eq!(decode_event(&[9, 0]), Some(HwEvent::PowerChanged));
        assert_eq!(decode_event(&[0x0B, 1]), Some(HwEvent::BatteryChanged));
        assert_eq!(decode_event(&[7, 0]), Some(HwEvent::Other(7, 0)));
        assert_eq!(decode_event(&[0, 0]), Some(HwEvent::Other(0, 0)));
        assert_eq!(decode_event(&[0xFF, 0xFF]), Some(HwEvent::Other(0xFF, 0xFF)));
        // Only the first two bytes matter, however long the detail is.
        assert_eq!(decode_event(&[7, 4, 1, 0xFF, 0, 0, 0, 0, 9, 9, 9]), Some(HwEvent::TurboKey));
        assert_eq!(decode_event(&[3, 3, 7, 4]), Some(HwEvent::Other(3, 3)));
    }

    #[test]
    fn predator_key_every_combination() {
        assert_eq!((SCAN_PREDATOR_KEY, VK_PREDATOR_KEY, SCAN_LAUNCH_APP1, VK_LAUNCH_APP1), (0x75, 0xFF, 0x6B, 0xB6));
        // Scan codes come without the E0 prefix, which is the separate flag.
        let scans = [0x75, 0x6B, 0, 0x74, 0x76, 0x6A, 0x6C, 0xE075, 0xE06B, u16::MAX];
        let vkeys = [0xFF, 0xB6, 0, 0xB5, 0xB7, 0x1FF, u16::MAX];
        for scan in scans {
            for e0 in [false, true] {
                for vkey in vkeys {
                    let expected = e0 && matches!((scan, vkey), (0x75, 0xFF | 0xB6) | (0x6B, 0xB6));
                    assert_eq!(is_predator_key(scan, e0, vkey), expected, "{scan:#x} {e0} {vkey:#x}");
                }
            }
        }
    }
}
