# User guide

<p align="center"><img src="images/main-window.png" alt="Rusty Predator main window" width="462"></p>

- [The window](#the-window)
  - [Monitoring](#monitoring)
  - [Fans](#fans)
  - [Performance](#performance)
  - [Keyboard](#keyboard)
  - [System](#system)
  - [Status line](#status-line)
- [Modes in detail](#modes-in-detail)
- [Hardware buttons](#hardware-buttons)
- [Tray icon](#tray-icon)
- [How settings are kept](#how-settings-are-kept)
- [Command line](#command-line)
- [Troubleshooting](#troubleshooting)

Controls for anything your laptop's firmware doesn't support are greyed out.

## The window

### Monitoring

- **CPU, GPU and System**: temperatures in °C. **GPU: asleep** means that Windows has powered the
  NVIDIA GPU down because nothing uses it (Hybrid mode). The temperature returns when it wakes up.
- **CPU fan, GPU fan, Fan 3**: speed in RPM and, after the comma, the fan's real **duty cycle**
  (how hard it is driven, 0–100 %). On the PT515-51, "GPU fan" and "Fan 3" are the two fans on
  the GPU side.

Readings refresh every 2 seconds while the window is visible. When the window is hidden, nothing
is polled.

### Fans

- **Auto / Max / Custom**, separately for the CPU fan and the GPU fans.
  - *Auto*: the firmware's own curve.
  - *Max*: full speed.
  - *Custom*: the fixed duty set with the slider. The slider only acts while Custom is selected.
    On some models the firmware adds it to its own curve instead. The slider then shows `+40%`, and
    a note below says so: 0 % is Auto, and the fans can't be made quieter than that.
  - **Overheating guard:** on the PT515-51 and other models whose firmware wouldn't speed up a fan
    you set too slow, the app sets all fans to Max when the CPU reaches 92 °C or the GPU 85 °C. Your
    speed returns once they are down to 84 °C and 77 °C.
  - On those models, exiting the app also puts Custom fans on Auto, because nothing would guard them.
    Your speed comes back at the next start.
  - The firmware modes Quiet and Eco keep the fans on Auto, as in Acer's software.
- **CoolBoost**: Acer's stronger Auto curve. It only matters while the fans are on Auto.

Choosing a fan mode by hand ends Turbo, Balanced or Eco, since those set the fans themselves.

On the PT515-51 all percentages are real duty cycles. The firmware's own "custom %" isn't (60 % runs the CPU fan
at about 35 %), so Rusty Predator converts through a table measured on the PT515-51. The value in
Monitoring shows what the fan really does.

### Performance

- **Turbo / Balanced / Eco**: performance modes, at most one at a time. Click the lit one again to
  turn it off. See [Modes in detail](#modes-in-detail).
- **GPU OC**: NVIDIA overclock level, Normal, Faster or Turbo. The firmware supplies the clock
  offsets.
  - Choosing *Turbo* here switches Turbo mode on: the firmware treats the two as the same thing.
  - Outside Turbo mode the GPU tops out at Faster.
  - Overclocking pauses on battery (see [Battery rule](#battery-rule)).
- **LCD overdrive**: faster pixel response on the panel, less ghosting.
- **GPU mode**:
  - *Hybrid (Optimus)*: the integrated GPU drives the screen and the NVIDIA GPU works on demand.
    Longer battery life.
  - *Discrete only*: the NVIDIA GPU drives the screen directly. Best game performance.

  The firmware applies the change at the next restart. Rusty Predator asks first: switch and
  restart now, switch and restart later, or cancel and keep the current mode. The note next to the box shows the running mode, or "Restart to switch
  to …" while a change is pending.

### Keyboard

- **Effect**:
  - *Static*: one color per zone. Click a **Zone** button to pick each. The window shows the
    zones the keyboard has (up to 4; the PT515-51 has 3).
  - *Breathing*, *Neon*, *Wave*, *Shifting*, *Zoom*: firmware animations. The PT515-51 has
    *Twinkling*, *Breathing*, *Wave*, *Zoom* and *Meteor*.
- **Direction**: for Wave and Shifting.
- **Brightness**: 5 steps. **Speed**: 1–9, for the animated effects.
- **Effect color**: for the effects that take one. Neon and Wave have their own colors.
- On every model but the PT515-51 the lighting needs **Experimental features**, because its command
  differs from the tested laptop's. Models from about 2022 on also have *Meteor* and *Twinkling*.
- **Win key**: unchecked locks the Windows and Menu keys, so a stray press can't throw you out of
  a game. This is the firmware's own lock. If your Win key ever stops working, check this box
  first.
- **Backlight off when idle**: turns the keyboard backlight off after 30 s, 1 min or 2 min
  without typing, or *Never*. It comes back on at the next key press.
- **Fn lock** (a few Nitros): F1-F12 first instead of the media keys.
- Some USB per-key keyboards have their own Win key lock and a 30 s timeout, which these two controls
  then use.

### System

- **Boot animation and sound**: the Predator logo animation and sound at power-on.
- **USB charging when off**: keeps the USB ports powered while the laptop is off, for charging a
  phone. It stops when the battery falls to the chosen level (10, 20 or 30 %), so
  there is always charge left to start the laptop. *Off* disables it.
- **Battery charge limit** (newer models): stops charging at 80 %, which is easier on a battery
  that stays plugged in.
  - A battery that is already above 80 % stays there on the AN515-58 and AN517-55, and is discharged
    to 80 % on the ANV15-51 and PHN16-71.
  - The AN515-58 and AN517-55 charge to 100 % about once every two weeks on purpose.
  - Removing Acer Care Center or PredatorSense / NitroSense 5 switches the limit off. Turn it on
    again afterwards.
  - It can't be changed while a battery calibration runs. If the battery charges past the limit
    anyway, the status line says so.
- **Battery** (models with the charge limit): how many charge cycles the battery has had.
- **Adaptive charging** (newer models, shown only): whether Acer's adaptive charging is on, and
  the daily window the firmware learned. Switch it in Acer Care Center; Rusty Predator only reads
  it, because its switch is known from Acer's code alone.
- **Charge window** (2025+ models): the charge limit the embedded controller keeps. Charging stops
  at the first percentage and starts again at the second. It replaces the 80 % limit: switching one
  on switches the other off. A battery above the window isn't discharged.
- **Experimental features (untested on this model)**: shown only on laptops that have one of the
  features below. They follow Acer's own software and an independent tool, but were never tested
  on such a laptop, so they can be seen but not changed until you tick this box.

- **The last line** names your laptop and says how well it is known: tested, known from its BIOS,
  from other tools or from Acer's software, or not known. See
  [Supported laptops](supported-laptops.md).

The window shows only what your laptop has. On a laptop without a feature, its control is not
there at all, and a group with nothing in it disappears.

### Newer-model features

These appear only when the firmware or the hardware has them, and need Experimental features:

- **Firmware mode** (Performance group): the laptop's own operating modes, such as Quiet,
  Balanced, Performance, Turbo and Eco. The mode key cycles them: Balanced, Performance, Turbo
  and Quiet on AC, and Balanced and Eco on battery.
  - On battery only Quiet, Balanced and Eco are allowed, and on a weak adapter only Quiet and
    Balanced. If your mode isn't allowed, the app sets Balanced and goes back to your mode later.
  - The mode you choose is set again at start and after sleep.
  - Where the laptop has a Turbo mode, the **Turbo** button uses it, and goes back to the mode before.
  - On 2025+ models the modes go through the embedded controller's own USB interface. A line under
    the mode shows its GPU overclock and power limits, and the mode key's light shows its colour.
- **Dust Defender** (Fans group): runs the fans backwards for a while to blow dust out. The
  firmware stops it by itself; the line next to the button says when it is running.
- **Backlight off when idle** on 2025+ models goes through the embedded controller, and needs
  Experimental features there.
- **Logo** (Keyboard group): the lid logo's effect (Off, Static, Breathing, Neon) and colour.
- **GPU mode: Automatic**: offered when the firmware has it.
- **Lighting** group:
  - **Light bar**: the light bar the firmware drives (Off, Static, Breathing, Neon, Wave,
    Twinkling) and its colour. A colour choice with Neon or Wave switches to Static, since those
    two cycle their own colours. The rear bar with the Infinity Mirror has effects of its own.
  - One row per HID light Acer connects over USB (per-key keyboard, the MagForce WASD keys, logo,
    light bar, InfiniteRing, EC lighting zones), each with its own effects and a colour. The
    MagForce keys appear on the Helios 16 and 18 of 2024 and 2025 (PH16-72, PH18-72, PH16-73,
    PH18-73), the models Acer's software shows them for.
  - **Brightness**, **Speed** and the direction, shared by the HID lights. Changing one applies it
    again to every light you set in the app.
  - The app sends the lights you set again at start and after sleep.
  - A HID keyboard with up to four colour zones gets **Zone** buttons in the Keyboard group.
  - A per-key keyboard also has **Per-key...**, which opens a window with a button for each key:
    click a key to choose its colour, **Fill all...** to set them all, then **Apply**. Your
    per-key colours are kept for next time.

### Status line

The bottom line confirms each change ("Win key on", "GPU mode Discrete only after the next
restart", …) or shows an error. While Balanced or Eco runs, it shows what the fan curve is doing:
`Fans: CPU 55% (85 °C), GPU 19% (72 °C)`. These are the duty each fan group was given and the
smoothed temperature driving it.

## Modes in detail

### Turbo

- **What it does:** Turbo LED on, the firmware's turbo flag set, all fans at Max, GPU overclock at
  its Turbo level.
- **Turning it off** restores the fan modes, custom speeds and GPU level you had before.
- **The physical Turbo button** does the same, see [Hardware buttons](#hardware-buttons).
- **It needs AC power**, see the [Battery rule](#battery-rule).

### Balanced

Full performance: CPU boost and your GPU level stay. The fans follow a quiet software curve:

| Temperature | Fan duty |
|---|---|
| below 60 °C | off |
| 60 °C | 10 % |
| 70 °C | 16 % |
| 80 °C | 32 % |
| 87 °C | 62 % |
| 92 °C and above | 100 % |

### Eco

Lower power and less heat:
- **CPU:** Turbo Boost is turned off through a power plan named **Rusty Predator Eco**. It is a
  copy of your plan with only that setting changed, so your own plan is never modified. When Eco
  ends, your plan is active again. If the app crashes while Eco is on, the Eco plan stays active
  until Rusty Predator starts again, which re-applies Eco if it is still saved as on, or puts your
  plan back if not.
- **GPU:** the overclock goes to Normal, and the GPU clock is capped at 1000 MHz through
  `nvidia-smi` (configurable, see [settings file](settings-file.md)).
- **Fans:**

| Temperature | Fan duty |
|---|---|
| below 65 °C | off |
| 65 °C | 7 % |
| 75 °C | 16 % |
| 85 °C | 35 % |
| 90 °C and above | 100 % |

### How the fan curves behave

- **Each fan group follows its own chip:** the CPU fan follows the CPU temperature, the GPU fans
  follow the GPU temperature.
- **Short spikes are ignored.** Temperatures are smoothed over about 8 seconds, so starting an app
  doesn't spin the fans up. At 90 °C and above the raw temperature is used, with no delay.
- **Speeds drop gradually,** at most 10 % per 2 seconds. Small decreases are ignored.
- **Fans stop only 3 °C below their start temperature,** so they don't flap on and off.
- **If a temperature can't be read,** the fans go back to the firmware's Auto until it can.
- **Exiting the app** from Balanced or Eco returns the fans to Auto. The mode comes back at the
  next start.

The curves can be edited in the [settings file](settings-file.md#fan-curves).

### Battery rule

Like PredatorSense:
- **On battery, on a USB-C charger (where the laptop can tell) or below 30 %:** overclocking and Turbo stop. The GPU goes to Normal and Turbo
  turns off.
- **On AC with at least 40 %:** overclocking comes back.

The status line, or a tray notification if the window is hidden, says when this happens.

The battery percentage isn't watched continuously. It is checked when you turn Turbo on or choose
a GPU overclock level, when the AC adapter is plugged in or removed, after sleep and at start. So
a GPU overclock paused at low battery comes back at the first of those after the battery reaches
40 %.

## Hardware buttons

- **Turbo button**: Rusty Predator asks the firmware to report each press. On the PT515-51 the
  firmware flips its turbo flag and GPU level itself, and the app adds the Turbo LED and the fans at
  Max. Other laptops only report the press, and the app does all of it. If the firmware won't report
  presses, the app checks the flag once a second instead. You can switch this off with **Watch Turbo
  button** in the tray menu.
- **Mode key** (laptops with firmware modes): the next mode. On the ANV15-51 and PHN16-71 it is Fn+F.
- **PredatorSense button**: opens the window, or hides it if it is already in front. To make it
  start Rusty Predator when the app is closed, see [PredatorSense button](predatorsense-button.md).

## Tray icon

- **Left-click**: show the window.
- **Right-click**: menu with
  - **Show**
  - **Turbo**, **Balanced**, **Eco** (with a check mark on the active one)
  - **Watch Turbo button** (on laptops that may have one)
  - **Exit**

<p align="center"><img src="images/tray-menu.png" alt="Tray menu" width="206"></p>

Closing the window only hides it. Use **Exit** to quit.

## How settings are kept

- **Where:** your choices are saved to `%APPDATA%\RustyPredator\settings.ini` on every change.
  See the [settings file reference](settings-file.md).
- **When they're applied:** at every start and after the laptop wakes from sleep, because the
  firmware may reset fans and lighting.
- **No settings file yet:** the app only reads the hardware and changes nothing.
- **Settings the firmware keeps itself:** LCD overdrive, boot animation and USB charging. These
  can also be changed in BIOS setup or Acer Care Center, so the app reads them from the firmware
  at start and after sleep instead of overwriting them. They are only written when you change
  them in the window.

## Command line

```
rusty-predator.exe                  open the window (and the tray icon)
rusty-predator.exe --hidden         start in the tray only
rusty-predator.exe --toggle         show or hide a running instance, or start with the window open
rusty-predator.exe --status FILE    write a read-only hardware report to FILE
rusty-predator.exe --detect FILE    write the support report (see below) to FILE
```

Only one instance runs at a time. Starting it again brings the running one to the front.

`--status` is safe to run any time. It only reads: detected features, all sensors, fan modes, the
raw firmware values. Run it from a command prompt in the Rusty Predator folder and accept the
administrator prompt. The prompt returns at once; the report appears in FILE a moment later.
Attach it when reporting a problem or a new laptop model.

## Support report

The **Support report** button at the bottom of the window (also in the tray menu, and
`--detect FILE`) puts everything needed to fix a problem or support your laptop into one file:
- a few questions at the top. **Please answer them and save the file:** the app can't see a key that
  stays dark or hear a fan;
- the Rusty Predator version and the Windows version;
- the names of the laptop, board, processor and graphics chips, and running programs that also
  control fans, lights or power (such as PredatorSense);
- a fuller version of the `--status` report. It also sweeps every misc setting, gaming LED, APGe
  function, the fan table, the battery and light-bar answers, the HID devices and the embedded
  controller's answers, so it shows everything your laptop's firmware answers, decoded where
  known and raw where not;
- what the USB lights and keyboard say they can do, Acer's hardware tables and the list of methods
  the firmware has;
- your `settings.ini`;
- the newest part of the [log](#log).

The file lands in `%APPDATA%\RustyPredator\support-<model>.txt` and Explorer opens with it
selected. Send that file to whoever gave you Rusty Predator, or attach it to an issue. Making it
only reads; nothing is written to the firmware. It contains no serial numbers and no personal
data besides what you type in: your settings and the log are in it, where your user folder is written as
`%USERPROFILE%`.

On a laptop without Acer's gaming interface the app can't start. It then offers to make this report.

### Send report
**Send report** (next to Support report and in the tray menu) sends the report straight to the
developer. Nothing is ever sent by itself.
1. Write at the top what doesn't work. Everything else that would be sent is shown below; change or
   delete any line you don't want to share.
2. Click **Send** there. You get a code, such as `K7F2-9QXD`.
3. The developer can't answer you, because the report doesn't say who you are. If you want an answer,
   [open an issue](https://github.com/yavicosod/rusty-predator/issues) and write the code in it.

**Privacy**
- **What is sent:** the support report above, with only the newest 64 KB of the log. Dates and times are
  replaced by the seconds since the app's start.
- **What isn't:** your name, Windows account, serial numbers or any ID of your laptop. Your model,
  settings and typed answers are in it, so don't type anything that tells who you are.
- **Who can read it:** only the developer. The report is encrypted on your PC before it is sent.
- **Where it goes:** to a [mailbox](../mailbox/README.md) at Cloudflare, which deletes it after 90 days.
  The developer may keep a decrypted copy until the problem is solved.
- **Your IP address:** Cloudflare sees it while you send, as every website does. It isn't stored with
  the report and the developer never sees it.

## Troubleshooting

### Log

Rusty Predator always keeps a log in `%APPDATA%\RustyPredator\rusty-predator.log`. It records:
- each start: version, model, BIOS, Windows, and what the app detected;
- every message of the status line, which means every change you make and its result;
- every value written to the firmware and to the HID lights, with the firmware's answer;
- power and sleep changes, firmware button events, exit, and crashes.

At start a log over 1 MB is cut to its newest half. For the PredatorSense button, more detail
is available: create an empty file named `debug` (no extension) in the same folder and restart
Rusty Predator. It then also logs the button's key events. Delete `debug` to stop.

### Common problems

- **The Windows key does nothing.** The firmware's Win key lock is on. Check **Win key** in the
  Keyboard section. On the PT515-51 the firmware turns the lock on after a full shutdown (a
  restart keeps it off). Rusty Predator turns it off again when it starts and after sleep, so
  [start it at logon](installation.md#start-at-logon) to always have the key.
- **"Access denied" or nothing works.** The app must run as administrator. Accept the UAC prompt,
  or use the [start at logon](installation.md#start-at-logon) task.
- **Fans change back by themselves.** Another fan tool (PredatorSense, NitroSense, FanControl, …)
  is running too. Close it; see
  [Coming from PredatorSense](installation.md#coming-from-predatorsense).
- **Eco says "GPU clock cap not applied".** `nvidia-smi` is missing or the driver refused. The
  CPU and fan parts of Eco still work.
- **GPU mode doesn't change.** It only switches at the next restart. The note next to the box
  says when a change is pending.
- **A control is greyed out.** Your laptop's firmware doesn't offer that feature (it was probed
  at start). `--status` shows what was detected.
- **The tray icon is missing.** Windows may have hidden it in the overflow area (the `^` arrow
  next to the clock). If Explorer restarted, the icon is added again automatically.
