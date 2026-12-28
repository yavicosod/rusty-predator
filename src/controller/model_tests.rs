//! Tests of the model table's quirks (`models`) on simulated laptops.

use super::mock::Mock;
use super::*;
use crate::models::{self, GENERIC};
use Method::*;

/// SMBIOS with gaming interface `version`, keyboard `area` (0 per-key, 1/3/4 zones) and `color`
/// (1 single, 2 RGB).
fn smbios(version: (u8, u8), area: u8, color: u8) -> Vec<u8> {
    vec![0xAC, 12, 0, 0, version.0, version.1, 0x08, area, 0, 0x0A, color, 0, 0, 0]
}

/// `hw` detected as `product`, with its record of calls cleared.
fn on_model(hw: Mock, product: &str, experimental: bool) -> Controller<Mock> {
    let caps = Capabilities::detect(&hw, models::find(product, false));
    let mut c = Controller::new(hw, caps, Settings { experimental, ..Settings::default() });
    c.refresh_firmware_state();
    c.hw.take();
    c.hw.byte_calls.borrow_mut().clear();
    c
}

/// A laptop like the AN515-58 (interface 2.86, 4 RGB zones, no duty sensors, misc 11 on Balanced,
/// misc 10 listing every mode), known as `product`.
fn laptop(product: &str, experimental: bool) -> Controller<Mock> {
    let hw = Mock::pt515();
    hw.replies.borrow_mut().extend([
        ((GetGamingMiscSetting, 0xB), 0x100),
        ((GetGamingMiscSetting, 0xA), 0x7300),
        ((GetGamingRgbKb, 0x8), 0xC7AE_0000),
        ((GetGamingSysInfo, 0xC01), 0x1),
        ((GetGamingSysInfo, 0x1001), 0x1),
        ((GetGamingSysInfo, 0x1101), 0x1),
    ]);
    *hw.smbios.borrow_mut() = Some(smbios((2, 86), 4, 2));
    on_model(hw, product, experimental)
}

/// Every zone (200, 0, 0), effect Static at `brightness`.
fn red_keyboard(c: &mut Controller<Mock>, brightness: u8) {
    c.settings.zones = [Rgb::new(200, 0, 0); KB_ZONES];
    c.set_kb(KbBacklight { brightness, ..KbBacklight::default() }).unwrap();
}

#[test]
fn every_known_model_detects_read_only_and_restores() {
    for m in models::MODELS {
        let hw = Mock::pt515();
        *hw.smbios.borrow_mut() = Some(smbios((2, 94), 4, 2));
        hw.replies.borrow_mut().insert((GetGamingMiscSetting, 0xB), 0x100);
        let caps = Capabilities::detect(&hw, m);
        assert_eq!(hw.sets(), [], "{:?}", m.codes);
        for code in m.codes {
            assert_eq!(models::find(&format!("Nitro {code}"), m.ec_hid == Some(true)), m, "{code}");
        }
        assert_eq!(Controller::new(hw, caps, Settings::default()).restore(), Ok(()), "{:?}", m.codes);
    }
}

#[test]
fn an515_55_static_colours_go_out_before_the_record() {
    let mut c = laptop("Nitro AN515-55", true);
    assert_eq!(c.caps.kb_layout, KbLayout::Nitro3);
    red_keyboard(&mut c, 50);
    // Zones on (12-byte array), the four colours dimmed to 50 %, then the record.
    let zone = |bit: u64| (SetGamingRgbKb, bit | 100 << 8);
    let expected = [(SetGamingLed, 12), zone(1), zone(2), zone(4), zone(8), (SetGamingKbBacklight, 16)];
    assert_eq!(c.hw.sets(), expected);
    let bytes = c.hw.byte_calls.borrow();
    assert_eq!(bytes[0], [8, 0, 0, 0, 0, 0x0F, 0, 0, 0, 0, 0, 0]);
    assert_eq!(bytes[1], [0, 0, 50, 0, 0, 0, 0, 0, 0, 1, 50, 0, 0, 0, 0, 0]);
}

#[test]
fn an515_58_dims_its_colours_itself() {
    let mut c = laptop("Nitro AN515-58", true);
    red_keyboard(&mut c, 50);
    let expected = [(SetGamingLed, 12), (SetGamingKbBacklight, 16), (SetGamingRgbKb, 1 | 200 << 8)];
    assert_eq!(c.hw.sets()[..3], expected);
    // It has the two newer effects, with their own tail; other Nitros of its time don't.
    c.set_kb(KbBacklight { effect: KbEffect::Twinkling, ..KbBacklight::default() }).unwrap();
    assert_eq!(c.hw.byte_calls.borrow().last().unwrap()[8..10], [3, 1]);
    assert_eq!(laptop("Nitro AN517-54", true).caps.effects().len(), 6);
}

#[test]
fn an515_55_switches_its_zones_with_an_integer() {
    let hw = Mock::pt515();
    *hw.smbios.borrow_mut() = Some(smbios((2, 76), 4, 2));
    let mut c = on_model(hw, "Nitro AN515-55", true);
    red_keyboard(&mut c, 75);
    assert_eq!(c.hw.sets()[0], (SetGamingLed, 0x0700_0000_0008));
}

#[test]
fn later_keyboards_get_their_own_record_and_need_experimental() {
    let mut c = laptop("Predator PH16-71", false);
    let meteor = KbBacklight { effect: KbEffect::Meteor, ..KbBacklight::default() };
    assert_eq!(c.caps.kb_layout, KbLayout::Sense5);
    assert_eq!(c.set_kb(KbBacklight::default()), Err(Error::Experimental("Keyboard lighting")));
    assert_eq!(c.set_zone_color(0, Rgb::new(1, 2, 3)), Err(Error::Experimental("Keyboard lighting")));
    c.restore().unwrap();
    assert!(!c.hw.sets().iter().any(|(m, _)| *m == SetGamingKbBacklight));

    c.settings.experimental = true;
    c.set_kb(meteor).unwrap();
    assert_eq!(c.hw.byte_calls.borrow()[0][8..10], [3, 1]);
    c.hw.take();
    // The record comes before the colours, which aren't dimmed.
    red_keyboard(&mut c, 50);
    let expected = [(SetGamingLed, 12), (SetGamingKbBacklight, 16), (SetGamingRgbKb, 1 | 200 << 8)];
    assert_eq!(c.hw.sets()[..3], expected);
    // A black zone is switched off.
    c.set_zone_color(1, Rgb::default()).unwrap();
    let switch = c.hw.byte_calls.borrow().iter().rfind(|b| b[0] == 8).cloned().unwrap();
    assert_eq!(switch[5], 0b1101);

    // The PT515-51 has neither the effect nor the switch.
    let mut pt515 = on_model(Mock::pt515(), "Predator PT515-51", false);
    assert_eq!(pt515.set_kb(meteor), Err(Error::NotPresent("This lighting effect")));
    red_keyboard(&mut pt515, 50);
    assert_eq!(pt515.hw.sets()[..2], [(SetGamingKbBacklight, 16), (SetGamingRgbKb, 1 | 200 << 8)]);
}

#[test]
fn smbios_decides_whether_a_keyboard_has_zones() {
    // `readable`: the zone colours read back; `record`: the lighting record does.
    let zones = |version, area, color, readable: bool, record: bool, product| {
        let hw = Mock::pt515();
        *hw.smbios.borrow_mut() = Some(smbios(version, area, color));
        if !readable {
            hw.replies.borrow_mut().extend((0..KB_ZONES).map(|z| ((GetGamingRgbKb, 1 << z), 0x1)));
        }
        if record {
            hw.byte_replies.borrow_mut().insert((GetGamingKbBacklight, 1), vec![0; 15]);
        }
        let caps = Capabilities::detect(&hw, models::find(product, false));
        assert_eq!(caps.kb_effects, caps.zones != 0);
        caps.zones
    };
    let any = "Predator PH16-71";
    // Quanta firmware sets zones it can't read: SMBIOS counts them.
    assert_eq!(zones((2, 94), 4, 2, false, true, any), 0b1111);
    assert_eq!(zones((2, 94), 3, 2, false, true, any), 0b0111);
    // Not without a lighting record, not before 2.86, not on a per-key or one-colour keyboard.
    assert_eq!(zones((2, 94), 4, 2, false, false, any), 0);
    assert_eq!(zones((2, 76), 4, 2, false, true, any), 0);
    assert_eq!(zones((2, 94), 0, 2, true, true, any), 0);
    assert_eq!(zones((2, 94), 4, 1, true, true, any), 0);
    // A model whose lighting ignores WMI, and one whose SMBIOS is wrong.
    assert_eq!(zones((2, 94), 4, 2, true, true, "Predator PHN16-73"), 0);
    assert_eq!(zones((2, 94), 4, 1, true, true, "Nitro ANV16-41"), 0b0111);
}

#[test]
fn anv16_41_gets_dark_as_brightness_zero() {
    let mut c = laptop("Nitro ANV16-41", true);
    assert!(!c.caps.coolboost, "function 7 is a stub");
    c.settings.zones = [Rgb::default(); KB_ZONES];
    c.set_kb(KbBacklight { brightness: 75, ..KbBacklight::default() }).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingKbBacklight, 16)]);
    assert_eq!(c.hw.byte_calls.borrow()[0][2], 0);
    // Colours go out without the zone switch it doesn't have.
    red_keyboard(&mut c, 100);
    assert!(!c.hw.sets().iter().any(|(m, _)| *m == SetGamingLed));
}

#[test]
fn ph517_colours_are_corrected_both_ways() {
    let mut c = on_model(Mock::pt515(), "Predator PH517-51", true);
    assert_eq!(c.caps.effects(), [KbEffect::Static]);
    assert!(!c.caps.gpu_oc && !c.caps.gpu_mode && !c.caps.lcd_overdrive && !c.caps.boot_animation);
    c.set_zone_color(0, Rgb::new(255, 10, 20)).unwrap();
    let sets = c.hw.sets();
    assert!(sets.contains(&(SetGamingRgbKb, 1 | 204 << 8 | 10 << 16 | 20 << 24)));
    assert!(sets.iter().all(|(m, _)| *m != SetGamingKbBacklight), "Acer never sends it a record");
    for red in 0..=255u8 {
        let sent = percent_of(red, 80);
        c.hw.replies.borrow_mut().insert((GetGamingRgbKb, 1), u64::from(sent) << 8);
        let back = c.read_state().zones[0].r;
        assert!(red.abs_diff(back) <= 1, "{red} came back as {back}");
        assert_eq!(percent_of(back, 80), sent, "the same value goes out again");
    }
}

#[test]
fn only_working_modes_are_offered_and_others_go_through_balanced() {
    use OpMode::{Balanced, Eco, Performance, Quiet, Turbo};
    let mut c = laptop("Nitro AN515-46", true);
    assert_eq!(c.caps.op_modes, [Quiet, Balanced, Performance]);
    assert_eq!(c.set_op_mode(Turbo), Err(Error::NotPresent("This operating mode")));
    // From Balanced straight, from anything else through Balanced.
    c.set_op_mode(Performance).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingMiscSetting, 0x40B)]);
    c.set_op_mode(Quiet).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingMiscSetting, 0x10B), (SetGamingMiscSetting, 0x00B)]);

    let mut c = laptop("Nitro ANV15-51", true);
    assert_eq!(c.caps.op_modes, [Quiet, Balanced, Performance, Eco]);
    c.set_op_mode(Performance).unwrap();
    c.set_op_mode(Quiet).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingMiscSetting, 0x40B), (SetGamingMiscSetting, 0x00B)]);

    // Nothing behind misc 11, and function 7 a stub: no modes, though both answer.
    let c = laptop("Nitro ANV16-72", true);
    assert_eq!((c.caps.op_modes.len(), c.caps.op_transport), (0, None));

    // An absent mask (0xFF) isn't "every mode".
    let hw = Mock::pt515();
    hw.replies.borrow_mut().extend([((GetGamingMiscSetting, 0xB), 0x100), ((GetGamingMiscSetting, 0xA), 0xFF00)]);
    assert_eq!(Capabilities::detect(&hw, &GENERIC).op_modes, [Quiet, Balanced, Performance]);
}

#[test]
fn a_mode_refused_after_the_balanced_step_shows_balanced() {
    let mut c = laptop("Nitro AN515-46", true);
    c.set_op_mode(OpMode::Performance).unwrap();
    c.hw.replies.borrow_mut().insert((SetGamingMiscSetting, 0x00B), 0x1);
    assert!(c.set_op_mode(OpMode::Quiet).is_err());
    assert_eq!(c.op_mode, Some(OpMode::Balanced));
}

#[test]
fn fans_that_run_at_the_speed_sent_never_get_less_than_the_floor() {
    // The PH717-71 mock has duty sensors: still the plain percentage, not the PT515-51's table.
    for mut c in [laptop("Nitro ANV15-51", false), on_model(Mock::pt515(), "Predator PH717-71", false)] {
        c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
        c.hw.take();
        for (asked, sent) in [(5, 30), (60, 60)] {
            c.set_fan_pct(FanGroup::Cpu, asked).unwrap();
            assert!(c.hw.sets().contains(&(SetGamingFanSpeed, 1 | sent << 8)), "{asked} %");
        }
        // The Balanced curve's "off" too.
        let cool = [((GetGamingSysInfo, 0x101), 40 << 8), ((GetGamingSysInfo, 0xA01), 40 << 8)];
        c.hw.replies.borrow_mut().extend(cool);
        c.set_balanced(true).unwrap();
        assert!(c.hw.sets().contains(&(SetGamingFanSpeed, 1 | 30 << 8)));
        assert!(c.curve_status().contains("CPU 30%"), "{}", c.curve_status());
    }
}

#[test]
fn answers_with_nothing_behind_them_are_hidden() {
    let caps = |product| on_model(Mock::pt515(), product, false).caps;
    let c = caps("Predator PH717-71");
    assert!(!c.lcd_overdrive && !c.win_key && !c.kb_timeout && !c.kb_effects);
    assert!(c.coolboost && c.usb_charge);
    let c = caps("Nitro AN515-46");
    assert!(!c.lcd_overdrive && !c.boot_animation && c.win_key);
    assert!(!caps("Nitro AN515-45").gpu_mode && !caps("Nitro AN515-54").kb_timeout);
}

#[test]
fn absent_settings_that_answer_0xff_are_not_features() {
    let hw = Mock::pt515();
    hw.replies.borrow_mut().extend([1, 5, 6].map(|i| ((GetGamingMiscSetting, i), 0xFF00)));
    // Byte 6 of the profile word: a panel without overdrive.
    hw.replies.borrow_mut().insert((GetGamingProfile, 0), 0x00FF_0000_0100_0100);
    let caps = Capabilities::detect(&hw, &GENERIC);
    assert!(!caps.turbo_flag && !caps.gpu_oc && !caps.boot_animation && !caps.lcd_overdrive);
    assert!(caps.win_key);
}

#[test]
fn gpu_switch_follows_the_list_of_gpu_modes() {
    // Misc 9 and misc 2 -> (switch, Automatic).
    let of = |product: &str, list: u64, mode: u64| {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([((GetGamingMiscSetting, 9), list), ((GetGamingMiscSetting, 2), mode)]);
        let c = Capabilities::detect(&hw, models::find(product, false));
        (c.gpu_mode, c.gpu_auto)
    };
    let caps = |list, mode| of("", list, mode);
    assert_eq!(caps(0x300, 0x100), (true, false));
    assert_eq!(caps(0x700, 0x100), (true, true));
    // Without a list only the PT515-51 and PT515-52 have the switch, never with Automatic.
    assert_eq!(caps(0x2, 0x200), (false, false));
    assert_eq!(of("Predator PT515-51", 0x2, 0x200), (true, false));
    assert_eq!(of("Predator PT515-52", 0x2, 0x300), (true, false));
    // A list without a switch, an absent list, a dead misc 2 (ANV15-51).
    assert_eq!(caps(0x100, 0x100), (false, false));
    assert_eq!(caps(0xFF00, 0x100), (false, false));
    assert_eq!(caps(0x700, 0xFF00), (false, false));
}

#[test]
fn sensors_the_firmware_lists_as_missing_are_dropped() {
    let hw = Mock::pt515();
    // Ids 1, 2, 3, 6 and 10 listed; fan 3 answers 0.
    hw.replies.borrow_mut().extend([
        ((GetGamingSysInfo, 0), 0x0227 << 24),
        ((GetGamingSysInfo, 0x901), 0),
        ((GetGamingSysInfo, SENSOR_ABSENT_GET), 0x1),
    ]);
    let sensors = |hw: &Mock| Capabilities::detect(hw, &GENERIC).sensors;
    // The PT515-51 answers this way with fan 3 stopped: its fan slot shows that it exists.
    assert_eq!(sensors(&hw), Sensor::ALL);
    hw.replies.borrow_mut().insert((GetGamingFanBehavior, 0x10), 0x0);
    assert_eq!(sensors(&hw), Sensor::ALL[..5]);
    // One that reads a value stays, whatever the list says.
    hw.replies.borrow_mut().insert((GetGamingSysInfo, 0x901), 0xF_DE00);
    assert_eq!(sensors(&hw), Sensor::ALL);
}

#[test]
fn fan_slots_follow_the_sensor_list() {
    // Slots 0, 3 and 4 with these modes; `honest`: sensors that don't exist are refused.
    let slots = |modes: [u64; 3], honest: bool| {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([
            ((GetGamingSysInfo, 0), 0x0227 << 24),
            ((GetGamingSysInfo, SENSOR_ABSENT_GET), u64::from(honest)),
            ((GetGamingFanBehavior, 0x1), modes[0] << 8),
            ((GetGamingFanBehavior, 0x8), modes[1] << (8 + 6)),
            ((GetGamingFanBehavior, 0x10), modes[2] << (8 + 8)),
        ]);
        Capabilities::detect(&hw, &GENERIC).fan_slots
    };
    // The AN515-58 after a cold start reads 0: its two fans are still there, and no third.
    assert_eq!(slots([0, 0, 0], false), 0b1001);
    // The PH315-53 keeps a stored mode for a fan it doesn't have; the PT515-51 has it.
    assert_eq!(slots([1, 1, 1], false), 0b1001);
    assert_eq!(slots([1, 1, 1], true), 0b1_1001);
}

#[test]
fn coolboost_only_where_function_7_offers_it() {
    let coolboost = |offer: u64| {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([((ApgeGetFunction, 7), offer), ((ApgeGetFunction, 0x207), 0)]);
        Capabilities::detect(&hw, &GENERIC).coolboost
    };
    // CoolBoost before and from 2.62, a stub, operating modes, a firmware that won't say.
    assert_eq!([0x100, 0x1_0000, 0, 0x6_0000, 0xE2].map(coolboost), [true, true, false, false, true]);
}

#[test]
fn a_boost_fan_gets_its_own_steps_and_words() {
    let mut c = laptop("Nitro AN515-58", false);
    c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
    c.hw.take();
    c.set_fan_pct(FanGroup::Cpu, 47).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingFanSpeed, 1 | 50 << 8)]);
    c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0x101), 40 << 8);
    c.hw.replies.borrow_mut().insert((GetGamingSysInfo, 0xA01), 40 << 8);
    c.set_balanced(true).unwrap();
    assert!(c.curve_status().contains("CPU Auto ("), "{}", c.curve_status());
    assert!(!c.caps.fixed_fans() && !c.caps.fan_duty.contains(&Sensor::CpuFan));
}

/// CPU and GPU temperature of the mock.
fn heat(c: &Controller<Mock>, cpu: u64, gpu: u64) {
    c.hw.replies.borrow_mut().extend([((GetGamingSysInfo, 0x101), cpu << 8), ((GetGamingSysInfo, 0xA01), gpu << 8)]);
}

#[test]
fn a_sleeping_gpu_keeps_the_curve() {
    let mut c = on_model(Mock::pt515(), "Predator PT515-51", false);
    heat(&c, 95, 0);
    c.set_balanced(true).unwrap();
    assert!(!c.curve_fell_back_to_auto);
    assert_eq!(c.tracks.map(|t| t.pct()), [100, 100], "the GPU fans follow the CPU");
    // A CPU at 0 is no reading.
    heat(&c, 0, 0);
    c.curve_tick().unwrap();
    assert!(c.curve_fell_back_to_auto);
}

#[test]
fn a_custom_speed_is_guarded_where_the_firmware_does_not() {
    let mut c = on_model(Mock::pt515(), "Predator PT515-51", false);
    assert!(!c.needs_fan_tick());
    c.set_fan_pct(FanGroup::Cpu, 10).unwrap();
    c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
    assert!(c.needs_fan_tick());
    let modes = |c: &Controller<Mock>| FanGroup::ALL.map(|g| c.effective_fan_mode(g));
    let mut tick = |cpu, gpu| {
        heat(&c, cpu, gpu);
        let said = c.curve_tick().unwrap().is_some();
        (said, modes(&c))
    };
    let (custom, max) = ([FanMode::Custom, FanMode::Auto], [FanMode::Max; 2]);
    assert_eq!(tick(91, 84), (false, custom));
    assert_eq!(tick(92, 50), (true, max));
    assert_eq!(tick(85, 50), (false, max), "not until it has cooled down");
    assert_eq!(tick(84, 77), (true, custom));
    assert_eq!(tick(60, 85), (true, max));
    assert_eq!(tick(60, 0), (true, custom), "0 is a sleeping GPU");
    // Unreadable three times in a row: Auto.
    assert_eq!([tick(0, 0), tick(0, 0)], [(false, custom); 2]);
    assert_eq!(tick(0, 0), (true, [FanMode::Auto; 2]));
    assert_eq!(tick(60, 60), (true, custom));
    // The settings never changed, and closing the app leaves Auto.
    assert_eq!(c.settings.fan_mode[0], FanMode::Custom);
    c.hw.take();
    c.release_modes_on_exit();
    assert_eq!(c.hw.sets(), [(SetGamingFanBehavior, 0x19 | (0b01_01_00_00_01 << 16))]);
    assert_eq!(c.settings.fan_mode[0], FanMode::Custom);
    // Firmware that only adds to its own curve needs no guard.
    let mut boost = laptop("Nitro AN515-58", false);
    boost.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
    assert!(!boost.needs_fan_tick());
}

#[test]
fn a_duty_fan_gets_its_speed_before_the_mode() {
    let mut c = laptop("Predator PHN16-71", false);
    assert!(!c.caps.coolboost);
    c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
    let sets = c.hw.sets();
    let at = |m| sets.iter().position(|s| s.0 == m).unwrap();
    assert!(at(SetGamingFanSpeed) < at(SetGamingFanBehavior), "{sets:?}");
}

#[test]
fn quiet_modes_keep_the_fans_on_auto() {
    let mut c = laptop("Nitro AN515-58", true);
    c.set_fan_mode(FanGroup::Cpu, FanMode::Max).unwrap();
    c.hw.take();
    let auto = (SetGamingFanBehavior, 0x19 | (0b01_01_00_00_01 << 16));
    let max = (SetGamingFanBehavior, 0x19 | (0b01_01_00_00_10 << 16));
    c.set_op_mode(OpMode::Quiet).unwrap();
    assert_eq!(c.hw.sets(), [auto, (SetGamingMiscSetting, 0x00B)]);
    assert!(c.fans_locked() && c.effective_fan_mode(FanGroup::Cpu) == FanMode::Auto);
    c.set_op_mode(OpMode::Performance).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingMiscSetting, 0x40B), max]);
    // A refused mode leaves the fans as they were.
    c.hw.replies.borrow_mut().insert((SetGamingMiscSetting, 0x00B), 0x1);
    assert!(c.set_op_mode(OpMode::Quiet).is_err());
    assert_eq!(c.hw.sets(), [auto, (SetGamingMiscSetting, 0x00B), max]);
}

#[test]
fn a_chosen_mode_comes_back_and_follows_the_power_source() {
    use OpMode::{Balanced, Performance};
    let mut c = laptop("Nitro AN515-58", true);
    // Nobody chose a mode: none is written, whatever happens.
    c.read_power_source(false, Some(80));
    assert_eq!(c.follow_power_source(), Ok(None));
    c.restore().unwrap();
    assert!(!c.hw.sets().iter().any(|(m, i)| *m == SetGamingMiscSetting && i & 0xFF == 0xB));
    assert_eq!(c.set_op_mode(Performance), Err(Error::NotPresent("This operating mode on battery or this adapter")));
    c.read_power_source(true, Some(80));
    c.set_op_mode(Performance).unwrap();
    assert_eq!(c.settings.op_mode, Some(Performance));
    // Unplugged: Balanced, and back again with the adapter.
    c.read_power_source(false, Some(80));
    assert_eq!(c.follow_power_source(), Ok(Some(Balanced)));
    assert_eq!(c.follow_power_source(), Ok(None));
    c.read_power_source(true, Some(80));
    assert_eq!(c.follow_power_source(), Ok(Some(Performance)));
    // After sleep it is sent although the firmware claims to have it; not without Experimental.
    c.hw.take();
    c.restore().unwrap();
    assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x40B)));
    c.settings.experimental = false;
    c.restore().unwrap();
    assert!(!c.hw.sets().contains(&(SetGamingMiscSetting, 0x40B)));
}

#[test]
fn the_firmware_says_when_the_adapter_is_too_weak() {
    let mut c = laptop("Predator PHN16-71", true);
    let flag = |c: &Controller<Mock>, on: u64| {
        c.hw.replies.borrow_mut().insert((GetGamingSysInfo, POWER_STATE_GET), on << 40);
    };
    // A no counts only after a yes: some firmware never says yes.
    flag(&c, 0);
    c.read_power_source(true, Some(80));
    assert!(c.allowed_op_modes().contains(&OpMode::Turbo));
    flag(&c, 1);
    c.read_power_source(true, Some(80));
    flag(&c, 0);
    c.read_power_source(true, Some(80));
    assert_eq!(c.allowed_op_modes(), [OpMode::Quiet, OpMode::Balanced]);
}

#[test]
fn turbo_uses_the_turbo_mode_where_there_is_one() {
    let mut c = laptop("Predator PHN16-71", true);
    c.set_op_mode(OpMode::Performance).unwrap();
    c.hw.take();
    c.set_turbo(true).unwrap();
    assert_eq!(c.op_mode, Some(OpMode::Turbo));
    assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x50B)));
    c.set_turbo(false).unwrap();
    assert_eq!(c.op_mode, Some(OpMode::Performance));
    // On battery Turbo ends in a mode that is allowed there.
    c.set_turbo(true).unwrap();
    c.on_power(false, Some(80)).unwrap();
    assert_eq!((c.settings.turbo, c.op_mode), (false, Some(OpMode::Balanced)));
    // A refused mode leaves everything as it was.
    c.on_power(true, Some(80)).unwrap();
    c.hw.replies.borrow_mut().insert((SetGamingMiscSetting, 0x50B), 0x1);
    assert!(c.set_turbo(true).is_err());
    assert_eq!((c.settings.turbo, c.op_mode), (false, Some(OpMode::Balanced)));
    // Without Experimental, and where Turbo mode is no mode of Acer's, the mode stays.
    for mut c in [laptop("Predator PHN16-71", false), laptop("Nitro AN515-58", true)] {
        c.set_turbo(true).unwrap();
        assert_eq!(c.op_mode, Some(OpMode::Balanced));
    }
}

#[test]
fn turbo_mode_never_stays_on_by_accident() {
    use OpMode::{Balanced, Performance, Quiet, Turbo};
    let turbo_on = || {
        let mut c = laptop("Predator PHN16-71", true);
        c.set_op_mode(Performance).unwrap();
        c.set_turbo(true).unwrap();
        c
    };
    // Experimental switched off meanwhile: Turbo still ends in the firmware, on battery too.
    let mut c = turbo_on();
    c.set_experimental(false).unwrap();
    c.on_power(false, Some(80)).unwrap();
    assert_eq!((c.settings.turbo, c.op_mode), (false, Some(Balanced)));
    // A Turbo mode picked by hand is forgotten once Turbo was switched off.
    let mut c = laptop("Predator PHN16-71", true);
    c.set_op_mode(Turbo).unwrap();
    c.set_turbo(true).unwrap();
    c.set_turbo(false).unwrap();
    assert_eq!((c.op_mode, c.settings.op_mode), (Some(Balanced), Some(Balanced)));
    assert_eq!(c.follow_power_source(), Ok(None));
    // A failed "off", and waking twice, keep the mode to return to.
    let mut c = turbo_on();
    c.hw.replies.borrow_mut().insert((SetGamingMiscSetting, 0x40B), 0x1);
    assert!(c.set_turbo(false).is_err() && c.settings.turbo);
    c.hw.replies.borrow_mut().remove(&(SetGamingMiscSetting, 0x40B));
    c.settings.op_mode = None;
    c.restore().unwrap();
    c.restore().unwrap();
    c.set_turbo(false).unwrap();
    assert_eq!(c.op_mode, Some(Performance));
    // A refused mode picked during Turbo leaves the one before Turbo.
    let mut c = turbo_on();
    c.hw.replies.borrow_mut().insert((SetGamingMiscSetting, 0x00B), 0x1);
    assert!(c.set_op_mode(Quiet).is_err());
    assert_eq!((c.settings.turbo, c.op_mode), (false, Some(Performance)));
}

#[test]
fn fans_follow_a_mode_changed_by_another_program() {
    let quiet = |c: &Controller<Mock>, on: bool| {
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 0xB), if on { 0 } else { 0x100 });
    };
    let auto = (SetGamingFanBehavior, 0x19 | (0b01_01_00_00_01 << 16));
    let mut c = laptop("Predator PHN16-71", true);
    c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
    c.hw.take();
    quiet(&c, true);
    c.follow_firmware_state().unwrap();
    assert!(c.fans_locked());
    assert_eq!(c.hw.sets(), [auto], "never a fixed speed that nothing watches");
    // Without Experimental the app can't change the mode, so it doesn't lock the fans either.
    c.set_experimental(false).unwrap();
    assert!(!c.fans_locked() && c.needs_fan_tick());
    assert!(c.hw.sets().iter().any(|(m, _)| *m == SetGamingFanSpeed));
    // Leaving Quiet by way of Balanced, and refused after that step: the user's fans again.
    let mut c = laptop("Predator PH16-71", true);
    c.set_fan_mode(FanGroup::Cpu, FanMode::Max).unwrap();
    c.set_op_mode(OpMode::Quiet).unwrap();
    c.hw.replies.borrow_mut().insert((SetGamingMiscSetting, 0x40B), 0x1);
    c.hw.take();
    assert!(c.set_op_mode(OpMode::Performance).is_err());
    assert_eq!(c.hw.sets().last(), Some(&(SetGamingFanBehavior, 0x19 | (0b01_01_00_00_10 << 16))));
}

#[test]
fn the_turbo_key_works_where_the_firmware_only_reports_it() {
    // PH315-53: the flag exists, but the key doesn't change it.
    let mut c = on_model(Mock::pt515(), "Predator PH315-53", false);
    assert_eq!(c.poll_turbo_button(), Ok(TurboButton::Unchanged));
    assert_eq!(c.turbo_key(), Ok(TurboButton::On));
    assert_eq!(c.turbo_key(), Ok(TurboButton::Off));
    // PT515-51: a flag the firmware flipped is completed, not flipped back.
    let mut c = on_model(Mock::pt515(), "Predator PT515-51", false);
    c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
    assert_eq!(c.turbo_key(), Ok(TurboButton::On));
    // Its events without a change don't switch anything: quick presses, or no press at all.
    let mut c = on_model(Mock::pt515(), "Predator PT515-51", false);
    c.hw.take();
    assert_eq!(c.turbo_key(), Ok(TurboButton::Unchanged));
    assert_eq!((c.settings.turbo, c.hw.sets()), (false, vec![]));
    // From Faster the press only sets the level back to Normal: the app switches Turbo on.
    c.set_gpu_oc(GpuOc::Faster).unwrap();
    assert_eq!(c.turbo_key(), Ok(TurboButton::Unchanged), "the level is still Faster");
    c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 5), 0x2000);
    assert_eq!(c.turbo_key(), Ok(TurboButton::On));
    // On battery it is refused.
    let mut c = on_model(Mock::pt515(), "Predator PT515-51", false);
    c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
    assert_eq!(c.turbo_key(), Ok(TurboButton::On));
    c.read_power = Some(|| (false, Some(90)));
    c.set_turbo(false).unwrap();
    c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 1), 0x100);
    assert_eq!(c.turbo_key(), Ok(TurboButton::RefusedOnBattery));
    // The key of the PH315-55 is Turbo, that of other laptops with modes is the mode key.
    assert!(!laptop("Predator PH315-55", true).caps.has_mode_key());
    assert!(!laptop("Predator PH315-55", true).caps.gpu_oc);
    assert!(laptop("Predator PHN16-71", true).caps.has_mode_key());
}

#[test]
fn small_firmware_settings() {
    // Fn lock: 1 on, 2 off, anything else is no Fn lock; only on models known to have it.
    let with = |product: &str, value: u64| {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((GetGamingMiscSetting, 15), value);
        on_model(hw, product, true)
    };
    let mut c = with("Nitro AN515-58", 0x200);
    assert_eq!((c.caps.fn_lock, c.fn_lock), (true, Some(false)));
    c.set_fn_lock(true).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingMiscSetting, 0x10F)]);
    c.restore().unwrap();
    assert!(c.hw.sets().contains(&(SetGamingMiscSetting, 0x10F)), "the firmware forgets it");
    assert!(!with("Nitro AN515-58", 0).caps.fn_lock && !with("Predator PT515-51", 0x100).caps.fn_lock);

    // A keyboard without zones takes its brightness with the timeout.
    let hw = Mock::pt515();
    *hw.smbios.borrow_mut() = Some(smbios((2, 86), 1, 1));
    let mut c = on_model(hw, "Nitro AN515-57", true);
    assert!(c.caps.kb_plain_brightness && !c.caps.kb_effects);
    c.set_kb_plain_brightness(50).unwrap();
    assert_eq!(c.hw.sets(), [(ApgeSetFunction, 0x7832_0008_8402)], "120 s kept");
    assert_eq!(c.kb_plain_brightness, Some(50));

    // "Never" isn't offered where it turns the light off, nor restored from the settings.
    let mut c = on_model(Mock::pt515(), "Nitro AN16-41", false);
    assert_eq!(c.caps.kb_timeouts(), [30, 60, 120]);
    assert_eq!(c.set_kb_timeout(0), Err(Error::Range("backlight timeout")));
    c.settings.kb_timeout = 0;
    c.apply(part::KB_TIMEOUT).unwrap();
    assert_eq!(c.hw.sets(), []);

    // Boot animation: from 2.96 the value 2 is "on, muted" and stays as it is.
    let hw = Mock::pt515();
    *hw.smbios.borrow_mut() = Some(smbios((2, 96), 4, 2));
    hw.replies.borrow_mut().insert((GetGamingMiscSetting, 6), 0x200);
    let mut c = on_model(hw, "", false);
    c.sync_firmware_owned();
    assert!(c.caps.boot_animation && c.settings.boot_animation);
    c.apply(part::BOOT_ANIMATION).unwrap();
    assert_eq!(c.hw.sets(), []);
    c.set_boot_animation(false).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingMiscSetting, 0x006)]);
}

#[test]
fn a_usb_c_charger_is_not_the_adapter() {
    let hw = Mock::pt515();
    // 0xAC entry 0x0E = 5: barrel and USB-C.
    *hw.smbios.borrow_mut() = Some(vec![0xAC, 12, 0, 0, 2, 94, 0x0E, 5, 0, 0x08, 4, 0, 0, 0]);
    hw.replies.borrow_mut().insert((ApgeGetFunction, 0x0A), 0x400);
    let mut c = on_model(hw, "", false);
    c.on_power(true, Some(90)).unwrap();
    assert!(!c.power.allowed());
    c.hw.replies.borrow_mut().insert((ApgeGetFunction, 0x0A), 0x100);
    c.on_power(true, Some(90)).unwrap();
    assert!(c.power.allowed());
    // It stops overclocking, not the operating modes: those follow the firmware's own flag.
    let hw = Mock::pt515();
    *hw.smbios.borrow_mut() = Some(vec![0xAC, 12, 0, 0, 2, 94, 0x0E, 5, 0, 0x08, 4, 0, 0, 0]);
    hw.replies.borrow_mut().extend([
        ((ApgeGetFunction, 0x0A), 0x400),
        ((GetGamingMiscSetting, 0xB), 0x100),
        ((GetGamingMiscSetting, 0xA), 0x7300),
        ((GetGamingSysInfo, POWER_STATE_GET), 1 << 40),
    ]);
    let mut c = on_model(hw, "Predator PHN16-71", true);
    c.on_power(true, Some(90)).unwrap();
    assert!(!c.power.allowed() && c.allowed_op_modes().contains(&OpMode::Performance));
    // Never asked where the laptop doesn't say it can tell (the PT515-51).
    let mut c = on_model(Mock::pt515(), "Predator PT515-51", false);
    c.on_power(true, Some(90)).unwrap();
    assert!(!c.hw.take().contains(&(ApgeGetFunction, 0x0A)));
}

#[test]
fn backlight_timeout_uses_the_selector_from_smbios() {
    let hw = Mock::pt515();
    // Hotkey table (0xAA) whose backlight entry is 0x88.
    let mut table = vec![0xAA, 18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x88, 0, 8, 0, 0, 0];
    table.extend(smbios((2, 76), 4, 2));
    *hw.smbios.borrow_mut() = Some(table);
    hw.replies.borrow_mut().insert((ApgeGetFunction, 0x8_8801), 0x7864_0008_0000);
    let mut c = on_model(hw, "", false);
    assert_eq!((c.caps.kb_timeout, c.caps.kb_timeout_selector), (true, 0x88));
    c.set_kb_timeout(30).unwrap();
    assert_eq!(c.hw.sets(), [(ApgeSetFunction, 0x1E64_0008_8802)]);
}

#[test]
fn a_misc_setting_answered_with_its_own_index_was_taken() {
    // The ANV16-41 answers a write with the input itself.
    let mut c = laptop("Nitro ANV16-41", false);
    c.hw.replies
        .borrow_mut()
        .extend([(1, 0x101), (0, 0x001)].map(|(v, out)| ((SetGamingMiscSetting, v << 8 | 1), out)));
    c.set_turbo(true).unwrap();
    assert!(c.settings.turbo);
    c.set_turbo(false).unwrap();
    // A refusal, and an echo of a value that wasn't stored, still fail.
    c.hw.replies.borrow_mut().insert((SetGamingMiscSetting, 0x101), 0x1);
    assert_eq!(c.set_turbo(true), Err(Error::Hw(SetGamingMiscSetting, FirmwareError::Unsupported)));
    assert!(!c.settings.turbo);
    c.hw.replies.borrow_mut().extend([((SetGamingMiscSetting, 0x101), 0x101), ((GetGamingMiscSetting, 1), 0)]);
    assert_eq!(
        c.write_misc(MiscSetting::Turbo, 1, 0xFE),
        Err(Error::Hw(SetGamingMiscSetting, FirmwareError::Unsupported))
    );
}

#[test]
fn turbo_works_without_the_light_or_flag_the_firmware_refuses() {
    for (product, flag) in [("Predator PH717-71", false), ("Predator PT917-71", false), ("Predator PH517-52", true)] {
        let mut c = on_model(Mock::pt515(), product, false);
        assert_eq!(c.caps.turbo_flag, flag, "{product}");
        c.set_turbo(true).unwrap();
        assert_eq!(c.effective_fan_mode(FanGroup::Cpu), FanMode::Max);
        let sent = c.hw.sets().iter().any(|(m, i)| *m == SetGamingMiscSetting && i & 0xFF == 1);
        assert_eq!(sent, flag, "{product}: misc 1 lands in another register or is refused");
    }
    let caps = |product| on_model(Mock::pt515(), product, false).caps;
    assert!(!caps("Predator PH517-52").turbo_led && !caps("Predator PH717-71").turbo_led);
    assert!(!caps("Nitro AN515-43").turbo_flag && caps("Nitro AN515-44").turbo_flag);
}

#[test]
fn a_stale_status_in_front_of_the_sensor_list_is_ignored() {
    let slots = |list: u64| {
        let hw = Mock::pt515();
        // Nobody has set a fan mode yet.
        hw.replies.borrow_mut().extend([0x1, 0x8, 0x10].map(|slot| ((GetGamingFanBehavior, slot), 0)));
        hw.replies.borrow_mut().insert((GetGamingSysInfo, 0), list);
        Capabilities::detect(&hw, &GENERIC).fan_slots
    };
    assert_eq!((slots(0x0227 << 24), slots(0x0227 << 24 | 1)), (0b1001, 0b1001));
    assert_eq!(slots(1), 0, "a refusal is no list");
}

#[test]
fn a_third_fan_that_is_only_listed_is_not_shown() {
    let caps = |product| {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().extend([
            ((GetGamingSysInfo, 0), 0x7_AF00_0002),
            ((GetGamingSysInfo, 0x901), 0),
            ((GetGamingFanBehavior, 0x10), 0),
        ]);
        Capabilities::detect(&hw, models::find(product, false))
    };
    for product in ["Nitro AN515-42", "Nitro AN515-43", "Nitro AN515-52", "Nitro AN515-53"] {
        assert_eq!(caps(product).fan_slots, 0b1001, "{product}");
        assert!(!caps(product).sensors.contains(&Sensor::Fan3), "{product}");
    }
    assert_eq!(caps("Predator PTX17-71").fan_slots, 0b1_1001, "a real one that nobody has set yet");
}

#[test]
fn lights_that_are_not_there_are_hidden() {
    let with = |product: &str, area: u8| {
        let hw = Mock::pt515();
        // Every zone answers, whatever the keyboard has.
        hw.replies.borrow_mut().extend([((GetGamingRgbKb, 8), 0), ((GetGamingLedBehavior, 1), 0)]);
        *hw.smbios.borrow_mut() = Some(smbios((2, 90), area, 2));
        on_model(hw, product, true).caps
    };
    // Never more zones than SMBIOS says.
    assert_eq!([1, 3, 4].map(|area| with("Predator PH16-73", area).zones), [0b1, 0b111, 0b1111]);
    assert_eq!(with("Predator PHN16-I71", 4).zones, 0, "lit by its USB chip");
    assert!(with("Predator PH16-71", 4).logo);
    for product in ["Predator PT315-51", "Nitro AN515-54", "Nitro ANV16-71"] {
        assert!(!with(product, 4).logo, "{product}");
    }
    // One of the two PH315-54 boards has a Turbo light and no CoolBoost.
    let coolboost = |led: u64| {
        let hw = Mock::pt515();
        hw.replies.borrow_mut().insert((GetGamingLed, TURBO_LED_ID), led);
        on_model(hw, "Predator PH315-54", false).caps.coolboost
    };
    assert_eq!([0, 1].map(coolboost), [false, true]);
}

#[test]
fn helios_300_of_2019_timeout_and_win_key() {
    let mut c = on_model(Mock::pt515(), "Predator PH315-52", false);
    assert_eq!(c.caps.kb_timeouts(), [0, 30]);
    // A time from older settings would switch it on and off by turns.
    c.settings.kb_timeout = 120;
    c.hw.replies.borrow_mut().insert((ApgeGetFunction, 0x8_8401), 0x1E00_0008_0000);
    c.apply(part::KB_TIMEOUT).unwrap();
    assert_eq!(c.hw.sets(), []);
    // "Never" goes out with the brightness 0 the firmware gave, which is its off switch.
    c.set_kb_timeout(0).unwrap();
    assert_eq!(c.hw.sets(), [(ApgeSetFunction, 0x0008_8402)]);
    // The first read says "locked" although the keys work: locking is sent anyway.
    c.hw.replies.borrow_mut().insert((GetGamingProfile, 0), 0x0001_0000_0000_0000);
    assert!(c.read_state().win_key);
    c.set_win_key(false).unwrap();
    assert_eq!(c.hw.sets(), [(SetGamingProfile, win_key_set_input(false))]);
}

#[test]
fn every_fan_has_its_rule() {
    let caps = |product| on_model(Mock::pt515(), product, false).caps;
    for product in ["Predator PH16-71", "Predator PT314-52S", "Nitro AN16-41", "Nitro ANV17-I31", "Predator PH517-61"] {
        assert_eq!((caps(product).fan_floor(), caps(product).fan_boost()), (30, None), "{product}");
    }
    for (product, step) in
        [("Predator PH16-72", 1), ("Nitro ANV15-41", 1), ("Predator PHN16-72", 10), ("Nitro T9300", 10)]
    {
        assert_eq!((caps(product).fan_floor(), caps(product).fan_boost()), (0, Some(step)), "{product}");
    }
    // The firmware scales the stored speed when the mode is set, so the speed has to be last.
    let mut c = on_model(Mock::pt515(), "Predator PH16-72", false);
    c.set_fan_mode(FanGroup::Cpu, FanMode::Custom).unwrap();
    assert_eq!(c.hw.sets().last().unwrap().0, SetGamingFanSpeed);
    for m in models::MODELS {
        let kinds = |q: &Quirk| matches!(q, Quirk::FanBoost(_) | Quirk::FanDuty(_) | Quirk::MeasuredFanSpeed);
        assert!(m.quirks.iter().filter(|q| kinds(q)).count() <= 1, "{:?}", m.codes);
    }
}

#[test]
fn eco_goes_through_quiet_where_it_has_no_power_limits() {
    let mode = |value: u64| (SetGamingMiscSetting, value << 8 | 0xB);
    let (quiet, balanced, eco) = (mode(0), mode(1), mode(6));
    let from_turbo = |product: &str| {
        let mut c = laptop(product, true);
        c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 0xB), 0x500);
        c.set_op_mode(OpMode::Eco).unwrap();
        assert_eq!(c.op_mode, Some(OpMode::Eco));
        c.hw.sets()
    };
    for code in ["AN14-41", "ANV16-41", "ANV16-42", "ANV16-61", "ANV17-41", "ANV17-61"] {
        assert_eq!(from_turbo(&format!("Nitro {code}")), [quiet, eco], "{code}");
    }
    assert_eq!(from_turbo("Predator PHN16-71"), [eco]);
    assert_eq!(from_turbo("Predator PHN16-72"), [balanced, eco]);
    // Already in Quiet: once is enough. Other modes go the usual way.
    let mut c = laptop("Nitro ANV16-41", true);
    c.hw.replies.borrow_mut().insert((GetGamingMiscSetting, 0xB), 0);
    c.set_op_mode(OpMode::Eco).unwrap();
    assert_eq!(c.hw.sets(), [eco]);
    c.set_op_mode(OpMode::Balanced).unwrap();
    assert_eq!(c.hw.sets()[0], balanced);
}

#[test]
fn sliding_the_keyboard_shut_lowers_gpu_level_turbo() {
    let gpu = |level: u64| (SetGamingMiscSetting, level << 8 | 5);
    let slide = |c: &Controller<Mock>, open: u64, level: u64| {
        c.hw.replies
            .borrow_mut()
            .extend([((GetGamingMiscSetting, 3), open << 8), ((GetGamingMiscSetting, 5), level << 8)]);
        c.keyboard_slid().unwrap();
        c.hw.sets()
    };
    let mut c = on_model(Mock::pt515(), "Predator PH717-71", false);
    assert_eq!(slide(&c, 0, 0), [], "no Turbo, nothing to lower");
    c.settings.turbo = true;
    assert_eq!(slide(&c, 0, 2), [gpu(1)]);
    assert_eq!(slide(&c, 1, 1), [gpu(2)]);
    let mut other = on_model(Mock::pt515(), "Predator PT515-51", false);
    other.settings.turbo = true;
    assert_eq!(slide(&other, 0, 0), []);
}
