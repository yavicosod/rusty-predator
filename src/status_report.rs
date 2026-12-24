//! `--status`: read-only hardware report (capabilities, sensors, decoded state and the raw
//! words behind it), for bug reports and checking a new model. Only Get* methods are called.

use crate::controller::{Backend, Capabilities, Controller};
use crate::hid;
use crate::models::{self, Model};
use crate::protocol::{
    battery_info_args, byte, decode_fan_mode, fan_speed_id, format_sensor, kb_timeout_get_input, kb_timeout_label,
    running_gpu_mode, usb_charge_label, Arg, GpuMode, Method, MiscSetting, Sensor, COOLBOOST_GET, FAN_SLOTS,
    PROFILE_GET, SENSOR_LIST_GET, USB_CHARGE_GET,
};
use crate::protocol::{ADAPTER_GET, BATTERY_CYCLES, BATTERY_DESIGN, BATTERY_TEMPERATURE, LOGO_ID, POWER_STATE_GET};
use crate::settings::Settings;
use crate::smbios::{structures, AcerSmbios, TYPE_FEATURES, TYPE_GAMING, TYPE_HOTKEYS};
use crate::system::{display_adapter_ids, pending_gpu_mode};
use std::fmt::Write;

/// Raw output of a call as hex, or the error.
fn raw_hex<B: Backend>(hw: &B, m: Method, input: u64) -> crate::controller::Result<String> {
    hw.call(m, input).map(|v| format!("{v:#x}"))
}

/// Byte-array output of a call as hex, or the error.
fn bytes_hex<B: Backend>(hw: &B, m: Method, input: u64) -> crate::controller::Result<String> {
    hw.get_bytes(m, input).map(|bytes| bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "))
}

/// The detected capabilities, one feature group per line.
#[must_use]
pub fn capability_lines(caps: &Capabilities) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "model table: {:?} ({:?})  quirks: {:?}",
        caps.model.codes, caps.model.evidence, caps.model.quirks
    );
    let _ = writeln!(
        out,
        "fan slots: {:#07b}  zones: {:#06b}  turbo LED: {}  turbo flag: {}  GPU OC: {}  LCD overdrive: {}",
        caps.fan_slots, caps.zones, caps.turbo_led, caps.turbo_flag, caps.gpu_oc, caps.lcd_overdrive
    );
    let _ = writeln!(
        out,
        "gaming interface (SMBIOS 0xAC): {}  keyboard area: {:?}  entries: {:02X?}",
        caps.smbios.version_text(),
        caps.smbios.keyboard_area(),
        caps.smbios.entries
    );
    let _ = writeln!(
        out,
        "firmware modes: {:?} via {:?}  GPU auto: {}  battery limit: {}  adaptive charging: {}  logo: {}  light bars: {:?}  dust defender: {}",
        caps.op_modes,
        caps.op_transport,
        caps.gpu_auto,
        caps.battery_limit,
        caps.adaptive_charging,
        caps.logo,
        caps.light_bars,
        caps.dust_defender
    );
    let _ = writeln!(
        out,
        "keyboard: effects {}  layout {:?}  timeout selector {:#04x}  zones off: {}  plain brightness: {}  Fn lock: {}",
        caps.kb_effects,
        caps.kb_layout,
        caps.kb_timeout_selector,
        caps.kb_zones_off,
        caps.kb_plain_brightness,
        caps.fn_lock
    );
    out
}

/// Build the report. Takes the backend by value and hands it back, so tests can inspect the
/// calls that were made. `model` is the laptop's entry in the model table (`models::find`).
pub fn report<B: Backend>(hw: B, model: &'static Model) -> (String, B) {
    let t0 = std::time::Instant::now();
    let caps = Capabilities::detect(&hw, model);
    let detect_ms = t0.elapsed().as_millis();
    let ctl = Controller::new(hw, caps, Settings::default());
    let caps = &ctl.caps;
    let hw = &ctl.hw;
    let mut out = String::new();
    let _ = writeln!(out, "rusty-predator {} status (read-only)", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(out, "capability detection: {detect_ms} ms");
    out.push_str(&capability_lines(caps));

    let t1 = std::time::Instant::now();
    let readings = ctl.read_sensors();
    let _ = writeln!(out, "sensors ({} ms for {}):", t1.elapsed().as_millis(), readings.len());
    for (sensor, value) in &readings {
        let _ = writeln!(out, "  {}", format_sensor(*sensor, *value, ctl.read_fan_duty(*sensor)));
    }

    let state = ctl.read_state();
    let _ = writeln!(out, "fan mode: CPU {}  GPU {}", state.fan_mode[0].as_str(), state.fan_mode[1].as_str());
    let slots: Vec<u32> = (0..FAN_SLOTS).filter(|&slot| caps.has_slot(slot)).collect();
    for &slot in &slots {
        let r = hw.call(Method::GetGamingFanBehavior, 1 << slot);
        let _ = writeln!(out, "  slot {slot}: {:?}", r.map(|v| decode_fan_mode(slot, v)));
    }
    for &slot in &slots {
        let id = fan_speed_id(slot);
        let _ = writeln!(out, "  fan speed id {id}: {:?}", raw_hex(hw, Method::GetGamingFanSpeed, id));
    }
    let _ = writeln!(out, "turbo: {}  LCD overdrive: {}", state.turbo, state.lcd_overdrive);
    let _ = writeln!(
        out,
        "GPU mode: running {:?}, chosen since Windows started {:?}, firmware value {:?}",
        running_gpu_mode(&display_adapter_ids()),
        pending_gpu_mode().and_then(GpuMode::from_u8),
        ctl.gpu_mode_setting()
    );
    let _ = writeln!(
        out,
        "CoolBoost: supported {}, on {}  (raw {:?})",
        caps.coolboost,
        state.coolboost,
        raw_hex(hw, Method::ApgeGetFunction, COOLBOOST_GET)
    );
    let _ = writeln!(
        out,
        "Win key: supported {}, on {}  (profile {:?})",
        caps.win_key,
        state.win_key,
        raw_hex(hw, Method::GetGamingProfile, PROFILE_GET)
    );
    let _ = writeln!(out, "boot animation: supported {}, on {}", caps.boot_animation, state.boot_animation);
    let _ = writeln!(
        out,
        "power-off USB charging: supported {}, {}  (raw {:?})",
        caps.usb_charge,
        usb_charge_label(state.usb_charge),
        raw_hex(hw, Method::ApgeGetFunction, USB_CHARGE_GET)
    );
    let _ = writeln!(
        out,
        "keyboard backlight timeout: supported {}, {}  (raw {:?})",
        caps.kb_timeout,
        kb_timeout_label(state.kb_timeout),
        raw_hex(hw, Method::ApgeGetFunction, kb_timeout_get_input(caps.kb_timeout_selector))
    );
    for idx in [MiscSetting::Turbo, MiscSetting::GpuMode, MiscSetting::GpuOc, MiscSetting::BootAnimation] {
        let raw = raw_hex(hw, Method::GetGamingMiscSetting, idx as u64);
        let _ = writeln!(out, "  misc {:?} ({}): {:?}", idx, idx as u8, raw);
    }
    for (z, color) in state.zones.iter().enumerate().filter(|(z, _)| caps.has_zone(*z)) {
        let _ = writeln!(out, "zone {}: {}", z + 1, color.to_hex());
    }
    // 1 is the keyboard, 2 the light bar.
    for input in [0u64, 1, 2] {
        let _ = writeln!(out, "kb backlight({input}): {:?}", bytes_hex(hw, Method::GetGamingKbBacklight, input));
    }
    (out, ctl.hw)
}

/// The `--status` report plus an exhaustive read-only sweep of every method input the newer Acer
/// apps use, so an unknown model's real capabilities can be decoded from one file. `product` names
/// the machine (empty when unknown), `ec_hid`: it has the EC HID interface. Only Get* methods are
/// called; nothing is written to the firmware.
pub fn detect<B: Backend>(hw: B, product: &str, ec_hid: bool) -> (String, B) {
    let (base, hw) = report(hw, models::find(product, ec_hid));
    let mut out = format!("{base}\n--- feature sweep (read-only) ---\n");

    // What `Capabilities::detect` asked, raw, for everything it left out too.
    for slot in 0..FAN_SLOTS {
        let _ = writeln!(out, "fan slot {slot}: {:?}", raw_hex(&hw, Method::GetGamingFanBehavior, 1 << slot));
    }
    for s in Sensor::ALL {
        let _ = writeln!(out, "sensor {}: {:?}", s.label(), raw_hex(&hw, Method::GetGamingSysInfo, s.input()));
    }
    for zone in 0..4u64 {
        let _ = writeln!(out, "zone {} colour: {:?}", zone + 1, raw_hex(&hw, Method::GetGamingRgbKb, 1 << zone));
    }

    // GetGamingMiscSetting 0..=23: known 1 Turbo, 2 GpuMode, 5 GpuOc, 6 BootAnimation; the newer
    // apps also read 9 (GPU-switch support), 10 (operating-mode capability), 11 (current mode).
    let _ = writeln!(out, "misc settings:");
    for idx in 0..=23u64 {
        let _ = writeln!(out, "  misc {idx:2}: {:?}", raw_hex(&hw, Method::GetGamingMiscSetting, idx));
    }

    let _ = writeln!(out, "sensor list: {:?}", raw_hex(&hw, Method::GetGamingSysInfo, SENSOR_LIST_GET));

    // GetGamingLED 0..=8: known id 1 Turbo LED, id 4 light bar (SetGamingLED(0x4 | state<<32)), id 8
    // keyboard zones. The answer without its status, which is an array from interface 2.86 on.
    let _ = writeln!(out, "gaming LEDs:");
    for id in 0..=8u64 {
        let _ = writeln!(out, "  LED {id}: {:?}", bytes_hex(&hw, Method::GetGamingLed, id));
    }
    let _ = writeln!(out, "logo colour: {:?}", raw_hex(&hw, Method::GetGamingLedColor, LOGO_ID));
    let _ = writeln!(out, "logo effect: {:?}", raw_hex(&hw, Method::GetGamingLedBehavior, LOGO_ID));

    // APGeAction GetFunction inputs the apps use (0x_07 = operating mode / CoolBoost family,
    // 0x_04 USB charge, 0x05 platform, 0x_107/0x307 DustDefender, 0xD02 Wi-Fi, 0x1002 CPU mode). The
    // adapter (0x0A) only where the laptop has it: the PT515-51's firmware writes to memory address 0.
    let _ = writeln!(out, "APGe GetFunction:");
    let adapter = AcerSmbios::parse(&hw.smbios().unwrap_or_default()).reports_adapter();
    let inputs = [0x01u64, 0x02, 0x03, 0x04, 0x05, 0x07, 0x107, 0x207, 0x307, 0xD02, 0x1002];
    for input in inputs.into_iter().chain(adapter.then_some(ADAPTER_GET)) {
        let _ = writeln!(out, "  Get({input:#06x}): {:?}", raw_hex(&hw, Method::ApgeGetFunction, input));
    }

    // Byte 1: the fan table last chosen (0 never set, 1 standard, 2 faster, 3 fastest).
    let table = hw.call(Method::GetGamingFanTable, 0).map(|v| (format!("{v:#x}"), byte(v, 1)));
    let _ = writeln!(out, "fan table (raw, table): {table:?}");
    let _ = writeln!(out, "power state: {:?}", raw_hex(&hw, Method::GetGamingSysInfo, POWER_STATE_GET));

    // BatteryControl (charge limit, calibration): battery 1, query 1, two reserved bytes. The
    // outputs are uFunctionList (bit 0 health mode, bit 1 calibration), uReturn[2], uFunctionStatus[5].
    let battery =
        hw.call_args(Method::GetBatteryHealthControlStatus, &[Arg::Int(1), Arg::Int(1), Arg::Bytes(vec![0, 0])]);
    let _ = writeln!(out, "battery health control: {battery:?}");
    // Smart Battery values: charge cycles, design capacity, temperature (0.1 K).
    for (name, index) in
        [("cycles", BATTERY_CYCLES), ("design capacity", BATTERY_DESIGN), ("temperature", BATTERY_TEMPERATURE)]
    {
        let value = hw.call_args(Method::GetBattInfoInterface, &battery_info_args(index));
        let _ = writeln!(out, "battery {name}: {value:?}");
    }
    // Adaptive charging: mask 1, three reserved values -> uReturnCode (1 = absent), uBACStatus,
    // uBACStartTime, uBACStopTime.
    let adaptive = hw.call_args(Method::GetBatteryFunctionData, &[Arg::Int(1), Arg::Bytes(vec![0; 3])]);
    let _ = writeln!(out, "battery function data: {adaptive:?}");
    // EC light-bar layout (uint8[] answer, bars in bytes 5-12).
    let _ = writeln!(out, "light bar layout: {:02X?}", hw.get_bytes(Method::GetGamingLed, 0x10));
    (out, hw)
}

/// The USB (HID) devices: Acer's lighting collections, then every vendor-defined (usage page
/// 0xFF00 and up), lamp (0x59) and Acer hotkey (0x88) collection, for devices this app doesn't know
/// yet. Device paths are left out: they can hold a serial number.
fn hid_section(infos: &[hid::Info]) -> String {
    let mut out = String::from("--- HID (read-only) ---\n");
    for (info, kind) in hid::lighting_devices(infos) {
        let _ = writeln!(out, "lighting: {kind:?}  {:04X}:{:04X} page {:04X}", info.vid, info.pid, info.usage_page);
    }
    for i in infos.iter().filter(|i| i.usage_page >= 0xFF00 || matches!(i.usage_page, 0x59 | 0x88)) {
        let _ = writeln!(
            out,
            "collection {:04X}:{:04X} page {:04X} usage {:04X} feature {} output {}",
            i.vid, i.pid, i.usage_page, i.usage, i.feature_len, i.output_len
        );
    }
    out
}

/// What the HID lights and the USB keyboard say about themselves. The app asks the same at start.
fn hid_answers(product: &str) -> String {
    let mut out = String::new();
    for light in hid::detect(product) {
        let _ = writeln!(out, "light {}: {:?}", light.name(), light.target);
    }
    if let Some(k) = hid::key_options::detect() {
        let _ = writeln!(out, "keyboard: Win key locked {:?}, 30 s timeout {:?}", k.win_lock, k.timeout_30s);
    }
    out
}

/// Acer's own SMBIOS structures as raw bytes. Only these three: others can hold serial numbers.
fn smbios_section(table: &[u8]) -> String {
    let mut out = String::from("--- Acer SMBIOS structures ---\n");
    for s in structures(table) {
        if matches!(s.kind, TYPE_GAMING | TYPE_HOTKEYS | TYPE_FEATURES) {
            let _ = writeln!(out, "{:02X}: {:02X?}", s.kind, s.data);
        }
    }
    out
}

/// For the person who sends the report: what they saw is the one thing it can't find out.
pub(crate) const QUESTIONS: &str = "PLEASE FILL IN (type here, then save this file)
What doesn't work, and what happens instead?
>
Which key, light or fan does it concern, and what did you click?
>
Does it work in PredatorSense or NitroSense? Which version?
>
";

/// Newest part of the log put into a support report.
const LOG_TAIL: usize = 256 * 1024;

/// Everything needed to improve support for a tester's laptop, in one text: questions for the
/// tester, the hardware, the detect sweep (`detect`), HID devices, the firmware's class definitions,
/// the settings file and the newest part of the log. Read-only: it connects to WMI on its own and
/// writes nothing to the firmware. A laptop without the gaming interface gets all the other parts.
#[must_use]
pub fn support_report(ec: Option<&hid::ec_hid::EcHid>) -> String {
    let (product, bios) = crate::system::firmware_ids();
    let machine = format!(
        "product: {product}\nBIOS: {bios}\n{}other fan, light or power programs running: {:?}\n",
        crate::system::hardware_names(),
        crate::system::rival_programs()
    );
    let firmware = match crate::wmi::Wmi::connect() {
        Ok(w) => detect(w, &product, ec.is_some()).0,
        Err(e) => format!("gaming interface not available: {e}\n"),
    };
    let mut devices = hid_section(&hid::bus::list());
    devices.push_str(&hid_answers(&product));
    if let Some(ec) = ec {
        ec_hid_section(&mut devices, ec);
    }
    let smbios = crate::wmi::smbios_tables().map_or_else(|e| format!("SMBIOS: {e}\n"), |t| smbios_section(&t));
    let classes = crate::wmi::acer_classes().map_or_else(|e| format!("{e}\n"), |c| c.join("\n"));
    let settings = crate::settings::path().and_then(|p| std::fs::read_to_string(p).ok());
    let log = crate::log::tail(LOG_TAIL);
    support_text(
        &crate::system::windows_version(),
        &[&machine, &firmware, &devices, &smbios, &format!("--- Acer WMI classes ---\n{classes}\n")],
        settings.as_deref(),
        log.as_deref(),
    )
}

fn support_text(windows: &str, parts: &[&str], settings: Option<&str>, log: Option<&str>) -> String {
    format!(
        "Rusty Predator {} support report\n\n{QUESTIONS}\nWindows: {windows}\n{}\n--- settings.ini ---\n{}\n--- log (newest part) ---\n{}",
        env!("CARGO_PKG_VERSION"),
        parts.join("\n"),
        settings.unwrap_or("(none)\n"),
        log.unwrap_or("(none)\n"),
    )
}

/// The EC HID interface's answers (2025+ models). Its requests only ask; nothing is set.
fn ec_hid_section(out: &mut String, ec: &hid::ec_hid::EcHid) {
    use hid::ec_hid;
    let _ = writeln!(
        out,
        "
--- EC HID 1025:174B (read-only) ---"
    );
    let _ = writeln!(
        out,
        "version: {}.{}  modes: {:?}  OC profiles: {}",
        ec.version.major, ec.version.minor, ec.modes, ec.oc_profiles
    );
    for t in [ec_hid::STATUS_BATTERY_BOOST, ec_hid::STATUS_AC, ec_hid::STATUS_MODE_LIMIT, ec_hid::STATUS_PD_ADAPTER] {
        let _ = writeln!(out, "status {t}: {:?}", ec.status(t));
    }
    let _ = writeln!(out, "mode: {:?}  allowed now: {:?}", ec.mode(), ec.allowed_modes());
    for m in &ec.modes {
        let _ = writeln!(out, "OC profile of {m:?}: {:?}", ec.oc_profile(*m));
    }
    let _ = writeln!(out, "charge window: {:?}", ec.charge_window());
    let _ = writeln!(out, "keyboard backlight (brightness, timeout): {:?}", ec.backlight());
}

#[cfg(test)]
mod tests {
    use crate::controller::mock::Mock;
    use crate::models::GENERIC;

    #[test]
    fn support_text_has_every_part() {
        let t = super::support_text("Windows 11", &["product: X\n", "--- HID ---\n"], Some("turbo=0\n"), None);
        let parts = [
            "support report\n\nPLEASE FILL IN",
            "Windows: Windows 11\nproduct: X\n\n--- HID ---",
            "--- settings.ini ---\nturbo=0",
            "--- log (newest part) ---\n(none)",
        ];
        for part in parts {
            assert!(t.contains(part), "{part:?} in\n{t}");
        }
    }

    #[test]
    fn only_acers_smbios_structures_are_shown() {
        // Type 1 holds the serial number and UUID.
        let table = [1, 6, 0, 0, 0x5E, 0x5E, 0, 0, 0xAC, 6, 0, 0, 2, 68, 0, 0];
        let t = super::smbios_section(&table);
        assert!(t.contains("AC: [AC, 06, 00, 00, 02, 44]") && !t.contains("5E"), "{t}");
    }

    #[test]
    fn unknown_devices_are_listed_without_their_path() {
        let info = |usage_page| crate::hid::Info {
            path: "SERIAL".into(),
            vid: 0x1234,
            pid: 0x5678,
            usage_page,
            usage: 1,
            feature_len: 9,
            output_len: 65,
        };
        let t = super::hid_section(&[info(0xFF02), info(0x59), info(1)]);
        assert_eq!(t.matches("collection 1234:5678").count(), 2, "{t}");
        assert!(!t.contains("SERIAL"));
    }

    /// The parts that need no Acer firmware, on whatever machine runs the test.
    #[test]
    fn the_report_works_without_the_gaming_interface() {
        let t = super::support_report(None);
        for part in ["PLEASE FILL IN", "product: ", "processor: ", "--- HID", "--- Acer WMI classes", "--- log"] {
            assert!(t.contains(part), "{part:?} missing");
        }
    }

    #[test]
    fn status_is_read_only() {
        let (text, hw) = super::report(Mock::pt515(), crate::models::find("Predator PT515-51", false));
        assert!(text.contains("CPU: 77 °C"));
        assert!(text.contains("CPU fan: 2960 RPM, 38%"));
        assert!(text.contains("power-off USB charging: supported true, Until 30%"));
        assert!(text.contains("zone 1: #00AEC7"));
        assert!(!text.contains("zone 4"));
        assert!(text.contains("fan mode: CPU auto  GPU auto"));
        let calls = hw.take();
        assert_ne!(calls, []);
        assert!(calls.iter().all(|(m, _)| m.name().starts_with("Get")), "{calls:?}");
        assert!(hw.byte_calls.borrow().is_empty());
    }

    use crate::protocol::Method;

    /// Report of `hw`, checked to have every section and to have made Get* calls only.
    fn checked_report(hw: Mock) -> (String, Mock) {
        let (text, hw) = super::report(hw, &GENERIC);
        for section in [
            "rusty-predator ",
            "capability detection: ",
            "fan slots: ",
            "sensors (",
            "fan mode: CPU ",
            "turbo: ",
            "GPU mode: running ",
            "CoolBoost: supported ",
            "Win key: supported ",
            "boot animation: supported ",
            "power-off USB charging: supported ",
            "keyboard backlight timeout: supported ",
            "misc Turbo (1): ",
            "misc GpuMode (2): ",
            "misc GpuOc (5): ",
            "misc BootAnimation (6): ",
            "kb backlight(0): ",
            "kb backlight(1): ",
        ] {
            assert!(text.contains(section), "missing {section:?} in\n{text}");
        }
        let calls = hw.take();
        assert!(calls.iter().all(|(m, _)| m.name().starts_with("Get")), "{calls:?}");
        assert!(hw.byte_calls.borrow().is_empty());
        (text, hw)
    }

    #[test]
    fn status_with_wmi_down_renders_every_section() {
        let hw = Mock::default();
        *hw.wmi_down.borrow_mut() = true;
        let (text, _) = checked_report(hw);
        assert!(text.contains("fan slots: 0b00000  zones: 0b0000"), "{text}");
        assert!(text.contains(" ms for 0):"), "{text}");
        assert!(text.contains(", firmware value None"), "{text}");
        assert!(text.contains("CoolBoost: supported false, on false  (raw Err(Wmi(\"0x80041003\")))"), "{text}");
        assert!(text.contains("misc Turbo (1): Err("));
        assert!(text.contains("kb backlight(0): Err("));
        assert!(!text.contains("zone 1"));
        assert!(!text.contains("  slot "));
    }

    #[test]
    fn status_with_blank_firmware_shows_no_fans_and_dashes() {
        let (text, _) = checked_report(Mock::default());
        assert!(text.contains("fan slots: 0b00000"), "{text}");
        assert!(text.contains("  CPU: --"), "{text}");
        assert!(text.contains("  CPU fan: 0 RPM"), "{text}");
        assert!(text.contains(", firmware value None"), "{text}");
        assert!(text.contains("zone 4: #000000"));
        assert!(!text.contains("  slot "));
        assert!(!text.contains("fan speed id"));
    }

    #[test]
    fn status_without_sensors_still_reports_the_rest() {
        let hw = Mock::pt515();
        *hw.fail.borrow_mut() = Some((Method::GetGamingSysInfo, 1));
        let (text, _) = checked_report(hw);
        assert!(text.contains(" ms for 0):"), "{text}");
        assert!(!text.contains("CPU: "));
        assert!(!text.contains("RPM"));
        assert!(text.contains("zone 1: #00AEC7"));
        assert!(text.contains("  slot 0: Ok(Ok(Some(Auto)))"), "{text}");
        assert!(text.contains("fan speed id 1: "));
    }

    #[test]
    fn status_with_failing_apge_reports_those_features_absent() {
        let hw = Mock::pt515();
        *hw.fail.borrow_mut() = Some((Method::ApgeGetFunction, 0xE2));
        let (text, _) = checked_report(hw);
        assert!(text.contains("CoolBoost: supported false, on false  (raw Ok(\"0xe2\"))"), "{text}");
        assert!(text.contains("power-off USB charging: supported false"));
        assert!(text.contains("keyboard backlight timeout: supported false"));
        assert!(text.contains("Win key: supported true"));
        assert!(text.contains("CPU: 77 °C"));
    }

    #[test]
    fn detect_adds_the_sweep_and_stays_read_only() {
        let (text, hw) = super::detect(Mock::pt515(), "Predator PT515-51", false);
        for section in [
            "fan slot 1: ",
            "sensor GPU: ",
            "zone 4 colour: ",
            "--- feature sweep (read-only) ---",
            "misc settings:",
            "  misc  9: ",
            "  misc 11: ",
            "gaming LEDs:",
            "  LED 4: ",
            "APGe GetFunction:",
            "  Get(0x0007): ",
            "  Get(0x0d02): ",
            "fan table (raw, table): ",
            "battery cycles: ",
            "battery health control: ",
            "gaming interface (SMBIOS 0xAC): 2.68  keyboard area: Some(3)",
        ] {
            assert!(text.contains(section), "missing {section:?} in\n{text}");
        }
        // The base report is still there.
        assert!(text.contains("CPU: 77 °C"));
        let calls = hw.take();
        assert!(calls.iter().all(|(m, _)| m.name().starts_with("Get")), "{calls:?}");
        // This one makes the PT515-51's firmware write to memory address 0.
        assert!(!calls.contains(&(Method::ApgeGetFunction, super::ADAPTER_GET)));
        let args_calls = hw.args_calls.borrow();
        assert!(args_calls.iter().all(|(m, _)| m.name().starts_with("Get")), "{args_calls:?}");
        // Capability detection and the sweep each read the battery status and function data once;
        // the sweep also asks for three battery values.
        assert_eq!(args_calls.len(), 7);
    }

    #[test]
    fn status_skips_missing_zones_and_dashes_bad_readings() {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([
            ((Method::GetGamingRgbKb, 0x2), 0x1),
            ((Method::GetGamingSysInfo, 0x101), 0xFF00),
            ((Method::GetGamingSysInfo, 0x601), 0xFF_FF00),
        ]);
        let (text, _) = checked_report(hw);
        assert!(text.contains("zones: 0b0101"), "{text}");
        assert!(text.contains("zone 1: #00AEC7") && text.contains("zone 3: #00AEC7"));
        assert!(!text.contains("zone 2:"));
        assert!(text.contains("  CPU: --"), "{text}");
        assert!(text.contains("  GPU fan: --"), "{text}");
        assert!(text.contains("  GPU: 59 °C"));
    }
}
