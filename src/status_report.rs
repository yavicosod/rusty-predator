//! `--status`: read-only hardware report (capabilities, sensors, decoded state and the raw
//! words behind it), for bug reports and checking a new model. Only Get* methods are called.

use crate::controller::{Backend, Capabilities, Controller};
use crate::hid;
use crate::protocol::{
    decode_fan_mode, fan_speed_id, format_sensor, kb_timeout_label, running_gpu_mode, usb_charge_label, Arg, GpuMode,
    Method, MiscSetting, COOLBOOST_GET, FAN_SLOTS, KB_TIMEOUT_GET, KB_ZONES, PROFILE_GET, USB_CHARGE_GET,
};
use crate::settings::Settings;
use crate::system::{display_adapter_ids, pending_gpu_mode};
use std::fmt::Write;

/// Raw output of a call as hex, or the error.
fn raw_hex<B: Backend>(hw: &B, m: Method, input: u64) -> crate::controller::Result<String> {
    hw.call(m, input).map(|v| format!("{v:#x}"))
}

/// The detected capabilities, one feature group per line.
fn capability_lines(caps: &Capabilities) -> String {
    let mut out = String::new();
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
        "firmware modes: {:?} via {:?}  GPU auto: {}  battery limit: {}  logo: {}  light bar: {}  dust defender: {}",
        caps.op_modes,
        caps.op_transport,
        caps.gpu_auto,
        caps.battery_limit,
        caps.logo,
        caps.light_bar,
        caps.dust_defender
    );
    out
}

/// Build the report. Takes the backend by value and hands it back, so tests can inspect the
/// calls that were made.
pub fn report<B: Backend>(hw: B) -> (String, B) {
    let t0 = std::time::Instant::now();
    let caps = Capabilities::detect(&hw);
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
        raw_hex(hw, Method::ApgeGetFunction, KB_TIMEOUT_GET)
    );
    for idx in [MiscSetting::Turbo, MiscSetting::GpuMode, MiscSetting::GpuOc, MiscSetting::BootAnimation] {
        let raw = raw_hex(hw, Method::GetGamingMiscSetting, idx as u64);
        let _ = writeln!(out, "  misc {:?} ({}): {:?}", idx, idx as u8, raw);
    }
    for z in 0..KB_ZONES {
        if caps.has_zone(z) {
            let _ = writeln!(out, "zone {}: {}", z + 1, state.zones[z].to_hex());
        }
    }
    for input in [0u64, 1] {
        let r = hw.get_bytes(Method::GetGamingKbBacklight, input);
        let hex = r.map(|bytes| bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" "));
        let _ = writeln!(out, "kb backlight({input}): {hex:?}");
    }
    (out, ctl.hw)
}

/// The `--status` report plus an exhaustive read-only sweep of every method input the newer Acer
/// apps use, so an unknown model's real capabilities can be decoded from one file. `product` and
/// `bios` name the machine (empty when unknown). Only Get* methods are called; nothing is written
/// to the firmware. `hid` is the machine's HID collection list (`hid::bus::list`).
pub fn detect<B: Backend>(hw: B, product: &str, bios: &str, hid: &[hid::Info]) -> (String, B) {
    let (base, hw) = report(hw);
    let mut out =
        format!("detect report\nproduct: {product}\nBIOS: {bios}\n\n{base}\n--- feature sweep (read-only) ---\n");

    // GetGamingMiscSetting 0..=23: known 1 Turbo, 2 GpuMode, 5 GpuOc, 6 BootAnimation; the newer
    // apps also read 9 (GPU-switch support), 10 (operating-mode capability), 11 (current mode).
    let _ = writeln!(out, "misc settings:");
    for idx in 0..=23u64 {
        let _ = writeln!(out, "  misc {idx:2}: {:?}", raw_hex(&hw, Method::GetGamingMiscSetting, idx));
    }

    // GetGamingLED 0..=8: known id 1 Turbo LED, id 4 light bar (SetGamingLED(0x4 | state<<32)).
    let _ = writeln!(out, "gaming LEDs:");
    for id in 0..=8u64 {
        let _ = writeln!(out, "  LED {id}: {:?}", raw_hex(&hw, Method::GetGamingLed, id));
    }

    // APGeAction GetFunction inputs the apps use (0x_07 = operating mode / CoolBoost family,
    // 0x_04 USB charge, 0x05 platform, 0x_107/0x307 DustDefender, 0xD02 Wi-Fi, 0x1002 CPU mode).
    let _ = writeln!(out, "APGe GetFunction:");
    for input in [0x01u64, 0x02, 0x03, 0x04, 0x05, 0x07, 0x0A, 0x107, 0x207, 0x307, 0xD02, 0x1002] {
        let _ = writeln!(out, "  Get({input:#06x}): {:?}", raw_hex(&hw, Method::ApgeGetFunction, input));
    }

    // GetGamingFanTable (scalar output, layout not decoded): shows whether the firmware answers.
    for input in [0u64, 1] {
        let _ = writeln!(out, "fan table({input}): {:?}", raw_hex(&hw, Method::GetGamingFanTable, input));
    }

    // BatteryControl (charge limit, calibration): battery 1, query 1, two reserved bytes. The
    // outputs are uFunctionList (bit 0 health mode, bit 1 calibration), uReturn[2], uFunctionStatus[5].
    let battery =
        hw.call_args(Method::GetBatteryHealthControlStatus, &[Arg::Int(1), Arg::Int(1), Arg::Bytes(vec![0, 0])]);
    let _ = writeln!(out, "battery health control: {battery:?}");

    // HID: Acer's lighting collections, then every vendor-defined collection (usage page
    // 0xFF00 and up) for bringing up devices this app doesn't know yet.
    let _ = writeln!(
        out,
        "
--- HID (read-only) ---"
    );
    for (info, kind) in hid::lighting_devices(hid) {
        let _ = writeln!(out, "lighting: {kind:?}  {:04X}:{:04X} page {:04X}", info.vid, info.pid, info.usage_page);
    }
    for i in hid.iter().filter(|i| i.usage_page >= 0xFF00) {
        let _ = writeln!(
            out,
            "vendor collection {:04X}:{:04X} page {:04X} usage {:04X} feature {} output {}",
            i.vid, i.pid, i.usage_page, i.usage, i.feature_len, i.output_len
        );
    }

    (out, hw)
}

#[cfg(test)]
mod tests {
    use crate::controller::mock::Mock;

    #[test]
    fn status_is_read_only() {
        let (text, hw) = super::report(Mock::pt515());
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
        let (text, hw) = super::report(hw);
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
        assert!(text.contains("  CPU fan: 0 RPM, 0%"), "{text}");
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
        let (text, hw) = super::detect(Mock::pt515(), "Predator PT515-51", "V1.13", &[]);
        for section in [
            "detect report",
            "product: Predator PT515-51",
            "BIOS: V1.13",
            "--- feature sweep (read-only) ---",
            "misc settings:",
            "  misc  9: ",
            "  misc 11: ",
            "gaming LEDs:",
            "  LED 4: ",
            "APGe GetFunction:",
            "  Get(0x0007): ",
            "  Get(0x0d02): ",
            "fan table(0): ",
            "battery health control: ",
            "gaming interface (SMBIOS 0xAC): 2.68  keyboard area: Some(3)",
        ] {
            assert!(text.contains(section), "missing {section:?} in\n{text}");
        }
        // The base report is still there.
        assert!(text.contains("CPU: 77 °C"));
        let calls = hw.take();
        assert!(calls.iter().all(|(m, _)| m.name().starts_with("Get")), "{calls:?}");
        let args_calls = hw.args_calls.borrow();
        assert!(args_calls.iter().all(|(m, _)| m.name().starts_with("Get")), "{args_calls:?}");
        // Capability detection and the sweep each read the battery status once.
        assert_eq!(args_calls.len(), 2);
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
