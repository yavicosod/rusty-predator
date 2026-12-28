# Firmware interface

Everything Rusty Predator does goes through WMI methods that the laptop's BIOS exposes to Windows
in the `ROOT\WMI` namespace. This page documents the calls as decoded and verified on a
**Predator Triton 500 (PT515-51), BIOS V1.13**. It is written for developers of Rusty Predator and
of other tools. The encodings live in [`src/protocol.rs`](../src/protocol.rs).

How it was decoded:
- static analysis of Acer PredatorSense 3.0.3136 (`PSSvc.exe`, `PSAdminAgent.exe` and the UWP
  front end): strings, disassembly, .NET IL;
- a read-only probe of every `Get*` method on the laptop;
- supervised write tests with read-back, the state restored afterwards.

No Acer code is included in this project.

## Classes and calling convention

| Class | Methods | Used for |
|---|---|---|
| `AcerGamingFunction` | `Get/SetGamingSysInfo`, `…FanBehavior`, `…FanSpeed`, `…LED`, `…RgbKb`, `…KBBacklight`, `…MiscSetting`, `…Profile` | Sensors, fans, Turbo, keyboard, GPU, panel |
| `APGeAction` | `GetFunction(uiInput)`, `SetFunction(uiInput)` | CoolBoost, keyboard backlight timeout, USB charging when off |
| `APGeEvent` | event class (`EventDetail`) | Hotkey events: the Turbo button in Launch Manager mode (see [Buttons](#buttons)) |
| `BatteryControl` | `GetBatteryHealthControlStatus`, `SetBatteryHealthControl`, `GetBattInfoInterface` | Battery health mode; health mode is **unsupported** on the PT515-51, single battery values work |

- **Arguments:** each method takes one packed integer and returns one: `gmInput` / `gmOutput` on
  `AcerGamingFunction`, `uiInput` / `uiOutput` on `APGeAction`.
- **Types:** getters take `uint32` and return `uint64`. Most setters take `uint64` and return
  `uint32`. `SetGamingKBBacklight` takes a `uint8[16]`. WMI passes 64-bit integers as strings,
  which `src/wmi.rs` handles.
- **Status:** byte 0 of every output is a status code. `AcerGamingFunction` uses 0 = OK,
  1 = unsupported, 2 = invalid parameter. `APGeAction` uses `0xE1` / `0xE2` for the same. The
  payload is `output >> 8`.
- **Bit layout:** below, `x << n` means "x shifted left n bits", `|` is bitwise OR, and byte n of
  a value is bits `8n .. 8n+7`.

## Sensors: `GetGamingSysInfo`

Input `(id << 8) | 1`. The value is in bits 8..23 of the output.

| id | Reading |
|---|---|
| 1 | CPU temperature °C |
| 2 | CPU fan RPM |
| 3 | System temperature °C |
| 6 | GPU fan RPM |
| 9 | Fan 3 (second GPU-side fan) RPM |
| 10 | GPU temperature °C |
| 12 | CPU fan duty % |
| 16 | GPU fan duty % |
| 17 | Fan 3 duty % |

The duty ids 12, 16 and 17 are the ones PredatorSense reads next to each RPM. Input `0` returns a
supported-sensor bitmap in bits 24+, where bit n means id n+1. Input `2` returns, in byte 5, the
"battery boost" flag: 1 while the adapter and battery allow the higher operating modes. Some models
always answer 0.

## Fans

**Mode, `SetGamingFanBehavior`.** The input has a slot bitmap in bits 0..15 and a 2-bit mode per
slot at bit `16 + 2·slot`: 1 = Auto, 2 = Max, 3 = Custom.
- The PT515-51 has slots 0 (CPU), 3 and 4 (GPU side).
- Example: all three fans on Auto is `0x19 | 1<<16 | 1<<22 | 1<<24`.
- `GetGamingFanBehavior(1 << slot)` reads one slot back.

**Speed, `SetGamingFanSpeed`.** Input `fan id | percent << 8`, with fan id = slot + 1 (1 = CPU;
4 and 5 = GPU side; both GPU ids must be set). The percentage only applies in Custom mode.

**The firmware's percentage is not a duty cycle.** Measured with the duty sensors, settled values:

| Firmware % | 0 | 20 | 30 | 40 | 50 | 60 | 70 | 80 | 90 | 100 |
|---|---|---|---|---|---|---|---|---|---|---|
| CPU fan duty % | 0 (stopped) | 7 | 13 | 19 | 28 | 35 | 46 | 62 | 78 | 100 |
| GPU fans duty % | 0 | ~6 (estimated) | 11 | 16 | 22 | 31 | 41 | 55 | 74 | 100 |

The response is roughly quadratic, and 0 % stops the fan: it is not a boost over Auto. Rusty
Predator converts the duty you ask for through this table (`protocol::firmware_fan_pct`). The fans
take about 6 seconds to settle after a change.

**CoolBoost** (`APGeAction`): get `0x207`, where byte 1 is the state; set `7 | on << 16`.
`GetFunction(0x0007)` describes function 7; byte 2 = 1 means CoolBoost.

## Turbo and GPU

| Setting | Call |
|---|---|
| Turbo LED | `SetGamingLED(0x10001)` on, `SetGamingLED(0x1)` off; `GetGamingLED(1)` bits 0–1 = state |
| Misc settings | `SetGamingMiscSetting(index \| value << 8)`, `GetGamingMiscSetting(index)` |

| Misc index | Meaning |
|---|---|
| 1 | Firmware turbo flag (0 / 1) |
| 2 | GPU mode (MUX): 1 = Hybrid, 2 = Discrete. Applies at the next restart. On the PT515-51 it reads 2 after every start, whichever mode is running, so Rusty Predator takes the running mode from the display adapters (Intel GPU present = Hybrid) and always writes this setting. |
| 5 | GPU overclock level 0 / 1 / 2 (Normal / Faster / Turbo); reads back as `0x2L` |
| 6 | Boot animation and sound (0 / 1) |
| 7–16 | Invalid on the PT515-51. Other models use 7 = CPU overclock, 9/10 = GPU mode support, 0x0A/0x0B = platform profile, 0x0F = Fn lock. |

Two quirks:
- **The Turbo button is handled by the firmware.** It flips misc 1 and misc 5 together
  (flag 1 ⟺ GPU level `0x22`), except from GPU level Faster: that press only sets misc 5 to 0.
  Its controller keeps the old Auto fan level until CoolBoost is written again. It sends Windows an event only in Launch Manager mode (see
  [Buttons](#buttons)), never a keyboard or HID event.
- **GPU level Turbo is Turbo mode.** Writing a misc value the firmware already holds can act like
  a Turbo button press, so Rusty Predator only writes values that differ.

On the PT315-51, ANV16-41, ANV16-42, ANV16-61, ANV17-41 and ANV17-61 `SetGamingMiscSetting` answers with its
own input, so the index stands in the status byte although the value was stored. Rusty Predator then reads
it back. On the PT917-71 and AN515-43 index 1 must not be written: it lands in another register.

**Never send `GetFunction(0x0A)` to the PT515-51:** its firmware writes one byte to physical address 0.
Elsewhere it reports the adapter (byte 1: 0 none, 1 barrel, 4 USB-C). It is safe where SMBIOS `0xAC`
entry `0x0E` has bit 2 or 3 set.

**Never send `GetGamingLEDColor(3)`** to the AN515-43, AN515-54, AN517-51, AN715-51, PT315-51 or PT917-71: their
firmware writes to physical address 0.

**Eco on the AN14-41, ANV16-41, ANV16-42, ANV16-61, ANV17-41 and ANV17-61:** misc 11 sets the CPU and GPU power
limits for the values 0, 1, 4 and 5. Value 6 (Eco) is only stored, so the limits stay those of the mode
before. Rusty Predator writes 0 first.

## Profile word: `GetGamingProfile` / `SetGamingProfile`

`GetGamingProfile(0)` returns one setting per output byte. In `SetGamingProfile`, byte 0 is a
mask of which bytes to write: bit n selects byte n + 2. The rest of the word is left alone.

| Setting | Byte | Set input |
|---|---|---|
| Win key (1 = Windows and Menu keys work) | 3 | `0x02 \| on << 24` |
| LCD overdrive | 6 | `0x10 \| on << 48` |

The status byte is that of byte 6: a panel without overdrive answers status 1 with `0xFF` there, and
byte 3 is still good.

LCD overdrive lives here, *not* in misc 6. Misc 6 is the boot animation. Several tools mix them up.

## Keyboard

| Setting | Call |
|---|---|
| Zone color | `SetGamingRgbKb(zone bit \| R << 8 \| G << 16 \| B << 24)`; `GetGamingRgbKb(zone bit)` reads it back. Zone bits 1, 2, 4, 8; the PT515-51 has zones 1–3. |
| Effect | `SetGamingKBBacklight(uint8[16])`: `[mode, speed, brightness, pattern, direction, R, G, B]`, repeated in bytes 8–15 |
| Backlight off when idle | `APGeAction`: get `0x88401` returns brightness in byte 4 and idle seconds in byte 5 (0 = never); set `0x88402 \| brightness << 32 \| seconds << 40` |

Effect details:
- **Modes:** 0 Static, 1 Twinkling, 2 Breathing, 3 Wave, 4 Zoom, 5 Meteor. Other laptops have other
  effects under these numbers, see below.
- **Fields:** speed 1–9, brightness 0–100, direction 1 (left to right) or 2 (right to left).
- **Pattern** is `0x08` for 3 and 4.
- **Color** is used by 1, 2 and 5; **direction** by 3.
- `GetGamingKBBacklight` is rejected, so the effect can't be read back.

For the backlight timeout, `0x84` in byte 1 is a keyboard selector. PredatorSense reads it from a
registry value set on Acer's factory image (`BK_Hotkey_Number`). It is the only value the
PT515-51 accepts. Any number of seconds is accepted; 0, 30, 60 and 120 were verified.

## System

| Setting | Call |
|---|---|
| USB charging when off | `APGeAction`: get `0x204` (`0x4` and `0x104` answer the same) returns state in byte 1 (`0x0F` on, `0x1F` off) and the battery floor % in byte 2; set `0x04 \| state << 8 \| floor << 16`, floors 10 / 20 / 30, off sent with floor 10 |
| Battery values | `BatteryControl.GetBattInfoInterface(uBatteryInfoIndex, uBatteryNo = 1)`: value in the low word, status in the high word. The index is the Smart Battery command: 8 temperature (tenths of a kelvin), `0x17` charge cycles, `0x18` design capacity. Some firmware answers unknown indexes with nonsense and status 0. |
| Battery health (80 % limit) | `BatteryControl.GetBatteryHealthControlStatus(1, 1, [0, 0])` returns `uFunctionList = 0` and `uReturn = 1` on the PT515-51: **not supported** |

## Buttons

| Button | What arrives |
|---|---|
| PredatorSense | Keyboard scan code `E0 75`, virtual key `0xFF` |
| Turbo | The firmware toggles misc 1 and misc 5 itself. In Launch Manager mode it then sends `APGeEvent [7, 4, state]`, state 1 = Turbo on; otherwise nothing arrives. |

**Launch Manager mode** (EC bit `LMIB`, the same call as Linux `acer_wmi_enable_lm`): on with
`APGeAction.SetFunction(0x000101FFFFFFFF01)`, off with `SetFunction(0x000100FFFFFFFF01)`. Both return 0.
It can't be read back (`GetFunction(1)` answers `0xE2`). Rusty Predator switches it on at start and
after sleep, and off at exit. It polls misc 1 once a second only when the firmware refuses the mode.
With the mode on, ACPI also notifies the NVIDIA driver and Intel DPTF of the new level, as a misc 5
write does. On the test laptop, the first press after switching it on reported state 0 and didn't
turn Turbo on; the second press did. If Windows shuts down with the app running, the mode may stay
on; the button keeps working either way.

## Not supported on the PT515-51

All of these were probed read-only:
- battery health / calibration (`BatteryControl`);
- `GetGamingFanTable` (status 1);
- `GetGamingLEDBehavior` / `GetGamingLEDColor` (status 1; no extra LEDs);
- misc indexes 7–16;
- Dust Defender (`APGeAction 0x0307` returns `0xE1`);
- sensor ids 4, 7, 8 and 11.

## Differences between models (not tested on hardware)
What each model needs is in [`src/models.rs`](../src/models.rs) and
[Supported laptops](supported-laptops.md). The encodings:

**Keyboard lighting record** (`SetGamingKBBacklight`): bytes 0-7 are the fields above.

| Layout | Used by | Byte 3 | Bytes 8-15 | Color | Direction |
| --- | --- | --- | --- | --- | --- |
| PT515-51 | PT515-51 only | `0x08` for 3, 4 | bytes 0-7 again | 1, 2, 5 | 3 |
| NitroSense 3 | Nitros of 2018-2022, other Predators before interface 2.86 | `0x08` for Wave | bytes 0-7 again, byte 9 = 1 | Breathing, Shifting, Zoom | Wave, Shifting |
| Sense 5 | interface 2.86 on | 0 | `03 01`, then 0 | Breathing, Shifting, Zoom, Meteor, Twinkling | Wave, Shifting |

Modes there: 0 Static, 1 Breathing, 2 Neon, 3 Wave, 4 Shifting, 5 Zoom. From interface 2.86 byte 9
selects the device: 1 keyboard, 2 light bar. Sense 5 adds the effects 6 (Meteor) and 7 (Twinkling).
The AN515-57, AN515-58 and AN517-55 have them too, with bytes 8-15 as in Sense 5. Acer waits 30 ms
after each lighting call. `GetGamingKBBacklight(1)` reads the record back (without an input on the
PH315-53 and PT515-52).

**Zone switch** (NitroSense 3 and Sense 5 layouts): `SetGamingLED(0x08 | zones << 40)`, bit n = zone
n + 1, sent before a static color. From 2.86 it is a byte array of 12, from 2.91 of 16. `GetGamingLED(8)`
reads it back in byte 4 of the array.

**Keyboard type:** SMBIOS `0xAC` entry `0x08` is the area (0 per-key; 1, 3 or 4 zones), `0x0A` the
color (1 single, 2 RGB). Some Quanta firmware (ANV15-51) refuses `GetGamingRgbKb`; the zone count
then comes from here. Other firmware answers for zone 4 although the keyboard has fewer. On the
PHN16-73, PHN16-I71, PHN18-I71, PHN16S-I71, PH18-I71, AN16-61, AN16S-61 and AN18-61 it answers, but only the
brightness has an effect: an ENE KB5130 (USB `0CF2:5130`) lights the keyboard.

**Backlight timeout selector:** the SMBIOS `0xAA` entry with an id in `0x81`-`0x9F` and value 8;
`0x84` when the table has none.

**Sensor list:** `GetGamingSysInfo(0)`, bits 24 on, bit n = sensor id n + 1. Some firmware answers 0
instead of an error for a missing sensor. The PT515-51 leaves its fan 3 out of the list. On the AN515-43,
AN515-52 and AN515-53 the status byte in front of the list is that of an earlier call, and there and on the
AN515-42 the list names a fan 3 that is not there.

**Custom fan speed:** the percentage goes out as is on every model but the PT515-51. Depending on the
controller it is the fan's duty (PHN16-71), a boost over Auto in 10 % steps (AN515-58:
`auto + p/10 × (100 − auto)/10`) or in 1 % steps (PHN16-73), or a minimum (PT315-51).
[Supported laptops](supported-laptops.md) says which model has which.
Fan mode 0 is a fan never set, which runs on Auto. On the AN515-58 the controller ignores Max, Custom,
operating modes and keyboard lighting after a cold start until any `GetGamingSysInfo` call.

**GPU modes:** misc 9 lists them (1 Hybrid, 2 Discrete, 4 Automatic). There is a switch when bits 0
and 1 are both set and misc 2 doesn't answer `0xFF`. A refused misc 9 means no switch, except on the
PT515-51 and PT515-52: on the PH315-53 misc 2 is a value nothing reads.

**CoolBoost** exists where `GetFunction(7)` offers it (byte 1 = 1, from 2.62 bit 0 of byte 2).
`GetFunction(0x207)` also answers where function 7 is the operating mode or a stub.

**Fn lock:** misc 15, 1 = F1-F12 first, 2 = media keys first (AN515-58, AN517-55, ANV16-71, ANV16S-71).
Lost at every start.

**Boot animation:** from interface 2.96 misc 6 also has 2 (on, muted) and 3 (off, sound on).

**Operating modes (misc 11):** AN515-57 firmware steps Intel's power profile relative to the current
mode, and only Balanced sets it outright. Balanced is therefore set first when another mode is on.
Value 2 also means Balanced on some Quanta firmware. The firmware accepts every mode on battery; the
limits there are Acer's app's.

**Absent settings** can answer status 0 with the value `0xFF`: misc settings, the misc 10 mask, and
bytes 3 and 6 of the profile word (a panel without overdrive).

**Events:** `[7, 4]` Turbo or mode key, `[7, 5]` mode key, `[8, x]` adapter (0 out, 1 barrel, 4 USB-C),
`[9, x]` battery boost changed, `[0x0B, x]` calibration ended, `[1, x]` keys the firmware handled.
Newer controllers send the mode key as HID input report `04 85 FF` and the Sense key as `04 81 FF`
(usage page `0x88`, usage 1). Fn+F on the ANV15-51 and PHN16-71 is scan code `E0 67`.

## Newer models (not tested on hardware)

Encodings from PredatorSense 5.2.109, each checked against OpenSense unless marked Acer-only.
Their writes need Experimental features.

**EC light bar** (SMBIOS `0xAC` entry `0x17` = 1):
- Layout: `GetGamingLED(0x10)` answers a `uint8[]`. Bars front / left / right / rear sit in bytes
  5-8 (one byte each), or 5-12 from interface 2.91 (two each). Every 2-bit field that is not `11`
  is a zone.
- On/off: `SetGamingLED(0xFFF5000000000010)` below 2.86. From 2.86 a 12- or 16-byte array: byte 0
  `0x10`, the bar's fields from byte 6 (`01` on, `00` off, `11` for zones it doesn't have; Compal
  firmware refuses the array otherwise), the other bars `0xFF`.
- Zone colour: `SetGamingRgbKb(R<<8 | G<<16 | B<<24 | bar<<32 | 1<<(39+zone))`, bar 1/2/4/8, zone
  from 1.
- Effects: `SetGamingKBBacklight` record `{effect, speed 1-5, brightness, 0, direction, R, G, B,
  3, 2}`. Byte 9 = 2 selects the light bar. Effect ids: Static 0, Breathing 1, Neon 2, Wave 3,
  Twinkling 7.
- Order for a static colour: on/off, the record with only the brightness, then each zone, 30 ms
  apart.

**Dust Defender:**
- Support: `GetFunction(0x107)` byte 3.
- Start: `SetFunction(0x107)`. Status `0xE5` means the firmware can't start it now.
- Running: `GetFunction(0x307)` byte 3 = 1. There is no stop.

**Adaptive charging** (Acer-only, read): `BatteryControl.GetBatteryFunctionData(uFunctionMask 1,
uReservedIn[3])` → `uReturnCode` (0; 1 = the laptop doesn't have it), `uBACStatus` (1 on),
`uBACStartTime` / `uBACStopTime` `[hour, minute]`.

**Logo:** `SetGamingLEDColor(1 | R<<8 | G<<16 | B<<24 | brightness<<32 | speed<<40)`, then
`SetGamingLEDBehavior`; the colour call resets the effect to Static.

**EC HID interface** (2025+, VID `0x1025` PID `0x174B`, usage page `0xFF05`):
- Feature report `0xA0`, 65 bytes: `A0 00 A0 <command u16> <function> <args>`. Set, then 20 ms,
  then get, under the mutex `Global\ECHIDFeatureVID_1025&PID_174B`. The answer carries status
  `0xE000` in bytes 1-2 and echoes the command in bytes 3-4.
- Status (command 0, function = type): value u16 at bytes 5-6, or from interface 0.6 the type
  echoed in byte 5 and the value at 7-8. Types: 0 version, 3 AC (bit 0), 4 OC profiles, 5 mode
  capability, 6 mode limit, 7 USB-C adapter sufficient.
- Modes (command 1): capability 3 → Quiet, Balanced, Performance; 4 adds Turbo; 5 is Eco, Quiet,
  Balanced, Performance, Turbo. Wire byte = count − 1 − position (Turbo 0). Get `…01 00 02` →
  byte 5; set `…01 00 01 <wire>`. Without AC (or a sufficient USB-C adapter) Eco, Quiet and
  Balanced; with the limit set, only Quiet and Balanced.
- OC profile (command 2, get, profile = mode wire byte): Whisper flag byte 17, core / memory
  offsets (MHz) at 20-21 / 22-23, CPU PL1 at 7-8, PL2 at 11-12, GPU maximum at 13-14 (W). Read only:
  the set side changes nothing.
- Charge window (command `0x0B03`, interface 0.4+): get `…02 03` → bytes 7 on, 8 upper %, 9 lower %;
  set `…01 03 <on> <upper> <lower>`, upper 55-100, lower 50-94 (outside that the controller silently
  uses 80 / 50). Stored but unused on the ANV15-51.
- Keyboard backlight (command `0x0A`, device 2, interface 0.6+): get → brightness at 9-10, timeout
  at 11-12; set `…0A 00 01 02 01 00 <brightness u16> <timeout u16>`.

**HID lighting extras:**
- MagForce WASD keys (Sunrex keyboards on the PH16/18-72 and -73): `MAG_*` effects 0x40-0x51
  through the Sunrex effect sequence, colour in slot 1. `MAG_Slash` (0x49) goes out as 0x4C.
- Sunrex keyboards also have Wave (3).
- Darfon logo: Static 1, Breathing 2, Snake 5, Wave 3, Neon 8, Swiping 7, Light show 0xEE. Light
  bar and InfiniteRing: Static, Breathing, Dazzling 0x0A, 0x57-0x63 effects, Light show 0xEE.
  Speed 1-5 sent as `11 - 2 × speed`.
- KYD100 keyboard: modes Static 2 to Disco 15. Speed 1-9 is sent as is (1-5 on other lights).
  Direction: left 2, right 1. What a light can do: set `A2 <id>`, wait 20 ms, get `A3`: byte 4 zones,
  bytes 5-8 the modes (bit n = mode n + 1).
- USB per-key keyboards (Chicony, Sunrex, Darfon): Win lock `03 03` / `03 00`, read `83`; 30 s timeout
  `30 01 <on> <k>`, read `B0`, whose byte 4 is `k`.

## Verification status

**Read-only, on hardware:**
- capability detection, all sensors, fan modes, Turbo LED state, misc settings, zone colors;
- the WMI marshalling (`uint32`, `uint64` as string, `uint8[]`).

**With writes, on hardware** (`examples/hardware_write_test.rs` and ad-hoc scripts, state
restored after each):
- Turbo on and off: LED, turbo flag, fans at Max and back, GPU level Turbo and back.
- Fans Max and Auto: RPM rose from 3366 / 5342 to 4818 / 6301 and fell back.
- Zone color change and restore.
- Win key: only byte 3 of the profile word changed.
- Keyboard backlight timeout: 30, 0, 60 and 120 s, brightness kept.
- USB charging when off: 20 %, off, 10 % and 30 %.
- Custom fan % against the duty sensors, in 10 % steps.

**Buttons:** the PredatorSense button arrives as `E0 75`. The Turbo button flips the firmware flag
and GPU level. It sends no event by default, and `APGeEvent [7, 4, state]` in Launch Manager mode
(`examples/turbo_event_test.rs`).

**Boot animation:** switched on from the app and confirmed at power-on; it reads back from misc 6.

**From the original's code only:**
- the LCD overdrive write. The read (byte 6 = 1 with overdrive on) was checked, the write was not.
- the keyboard effect payload, though each effect was checked by eye on the keyboard. Neon and
  Shifting needed the original's 4-zone builder: another layout left the keyboard dark.
