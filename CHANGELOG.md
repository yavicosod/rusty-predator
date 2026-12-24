# Changelog
## 0.3.3 (2026-12-24)
- **Changed:** one button, **Report a problem**, replaces **Support report** and **Send report**. Its
  window offers both ways, each explained next to its button: **Send** (encrypted, straight to the
  developer) and **Save as file** (nothing is sent). A saved file now holds exactly what the window
  shows, without dates and times.

## 0.3.2 (2026-12-24)
- **Added:** a **Send report** button. It shows the whole report, you can change it, and only when you
  click Send there is it encrypted and sent to the developer. No account is needed, and the report
  doesn't say who you are. See [what is sent](docs/user-guide.md#report-a-problem).
- **Fixed:** the bottom of the window could be below the edge of the screen. It now opens inside the
  screen, and has two columns when one doesn't fit (many features, or a high Windows scaling).


## 0.3.1 (2026-12-24)
- **Added:** the window's title shows the version.
- **Changed:** when Windows has powered the NVIDIA GPU down, its temperature reads "asleep" instead
  of `--`.
- **Changed:** the support report holds what was missing to fix other laptops: questions for you to
  answer, the processor, board and graphics names, other programs that control fans or lights, the raw
  answers behind features that were not detected, what each USB light says it can do, Acer's hardware
  tables and the firmware's list of methods. Still read-only, and without serial numbers.
- **Added:** on a laptop without the gaming interface the app offers that report instead of only
  showing an error.
- **Changed:** the issue forms ask for the support report.
- **Changed:** the project moved to <https://github.com/yavicosod/rusty-predator>; all links point there.

## 0.3.0 (2026-12-24)
- **Fixed, on the PT515-51** (all found by reading its firmware again, code by code):
  - the Turbo button did nothing visible when the GPU level was Faster;
  - after the button switched Turbo off, the Auto fans could stay at the Turbo speed;
  - the support report no longer makes a call that writes to memory address 0;
  - the lighting effects have their real names (Twinkling, Breathing, Wave, Zoom, Meteor), and only
    Wave offers a direction;
  - the Win key lock is no longer hidden on a panel without overdrive.
- **Added:** an overheating guard for Custom fan speeds on models whose firmware has none (PT515-51,
  PH717-71, PHN16-71, one ANV15-51 board): all fans go to Max at 92 °C CPU or 85 °C GPU until it has
  cooled down. On these models exiting the app now puts Custom fans on Auto.
- **Fixed, on other models:**
  - fan speeds go out as the plain percentage everywhere but on the PT515-51, whose table was also
    used on others (50 % went out as about 73 %);
  - where Custom only adds to Auto, the window says so and uses the firmware's steps;
  - the Turbo button works on laptops that only report it (PH315-53 and others);
  - the zones of Predators before 2022 are switched on, and Shifting no longer goes out black;
  - AN515-58 and AN517-55 colours were dimmed twice;
  - a sleeping GPU (0 °C) no longer switches the fan curves to Auto;
  - fans are found after a cold start, and no fan is shown that isn't there;
  - CoolBoost, the GPU switch, adaptive charging, a light bar and the backlight timeout are no longer
    shown where they only seem to exist;
  - the GPU mode box shows the setting, not always Automatic, and AMD laptops in Hybrid as Hybrid;
  - left and right were swapped in the lighting direction;
  - the mode key no longer switches once at start.
- **Changed:** the firmware mode you choose, the logo, the light bar and the HID lights come back at
  start and after sleep. Higher modes are off on battery and return with the adapter. Turbo uses the
  laptop's own Turbo mode where it has one. Quiet and Eco keep the fans on Auto. A USB-C charger no
  longer counts as the AC adapter where the laptop can tell.
- **Added, with Experimental features:** Fn lock, the charge window of 2025+ models, brightness of
  one-colour Nitro keyboards, Meteor and Twinkling on three Nitros, the Infinity Mirror's effects,
  more effects on EC lights (each light is asked what it can do), zone colours on HID keyboards,
  Darfon per-key keyboards (PH717-71, PT917-71), and the Win key lock and timeout of USB keyboards.
- **Added, shown only:** battery charge cycles, a running calibration, the power limits of each mode on
  2025+ models, and a warning when the battery charges past the limit.
- **Added:** mode and Sense keys that arrive as HID reports, and Fn+F as the mode key.
- **Added:** a table of about 140 known Predator and Nitro models and what each does differently,
  from Acer's own model files, BIOS images and the user reports of other tools. The window's last
  line says how well your laptop is known, and the support report lists what was adjusted. See
  [Supported laptops](docs/supported-laptops.md). Only the PT515-51 was tested. In short:
  - functions that answer but do nothing, or cause trouble, are hidden on the models known for it
    (CoolBoost, operating modes, LCD overdrive, boot animation, Win key lock, backlight timeout,
    GPU switch, keyboard lighting);
  - only the operating modes that work are offered, and they are set by way of Balanced, because
    some firmware only steps up or down from the current one;
  - on the PH717-71 and one of the ANV15-51's two boards, a Custom speed is the fan's real speed
    with nothing to raise it, so a fan never gets less than 30 %.
- **Fixed:** the keyboard lighting command on Nitros and on models from interface 2.86 (about 2022)
  on. They expect other contents than the PT515-51, and their zones have to be switched on first.
  On those models the lighting now needs **Experimental features**.
- **Added:** the Meteor and Twinkling keyboard effects on models from interface 2.86 on, and zone
  colours on models whose firmware can set but not read them.
- **Fixed:** settings and sensors a laptop doesn't have, but whose firmware answers with `0xFF` or 0,
  are no longer shown. The backlight timeout uses the selector the laptop's SMBIOS names. The GPU
  switch follows the firmware's list of GPU modes, so Automatic is offered before it is ever set.

- **Added:** a log, always on, in `%APPDATA%\RustyPredator\rusty-predator.log`. It records each
  start (version, model, BIOS, Windows, detected features), every status-line message, every
  value written to the firmware and the HID lights with the answer, power and sleep changes,
  firmware button events and crashes. It is cut to its newest half past 1 MB, and the user folder
  is written as `%USERPROFILE%`. The `debug` file now only adds the PredatorSense button's key
  events; `debug.log` is no longer written.
- **Added:** a **Support report** button (also in the tray menu, and `--detect [FILE]` on the
  command line) that writes one file to send to the developer, to
  `%APPDATA%\RustyPredator\support-<model>.txt`, and opens Explorer on it. It holds the Rusty
  Predator and Windows versions, `settings.ini`, the newest part of the log, and an exhaustive
  read-only report of everything this laptop's firmware answers: every misc setting, gaming LED,
  APGe function, the fan table, Acer's SMBIOS data (gaming-interface version, keyboard type), the
  battery and light-bar answers, the HID devices and the full `--status` output. Making it writes
  nothing to the firmware.
- **Changed:** the window shows only the features this laptop has. Controls for missing features
  are hidden instead of greyed out, empty groups disappear, and the window sizes itself to fit.
  The tray menu follows the same rules.
- **Changed:** every firmware call now sends its value in the type the BIOS declares for it,
  read from the WMI class at run time. Newer Acer firmware changed some of these types, which made
  those calls fail.
- **Added, for newer Predator and Nitro laptops:** firmware operating modes (Quiet, Balanced,
  Performance, Turbo, Eco) with the mode key, the battery charge limit (stop at 80 %), the lid
  logo's colour and effect, and the Automatic GPU mode. They appear only on laptops whose
  firmware has them. Their encodings come from Acer's own software and an independent tool but
  were never tested on such a laptop, so changing them needs **Experimental features** (in
  System), which is off by default.
- **Added, for 2023+ laptops with HID lighting:** a **Lighting** section for the lighting devices
  Acer connects over USB HID instead of the BIOS: per-key keyboards (Chicony and Sunrex), Darfon
  logo / light bar / InfiniteRing lights, and the embedded controller's zoned lighting (KYD100).
  Each light gets an effect and a colour. Per-key keyboards also get a **Per-key** window with a
  button per key, laid out from Acer's own key tables, plus Fill all and Apply. Like the firmware
  features above, changing them needs **Experimental features**. The support report also lists
  the HID collections it finds.
- **Added, for newer Predator and Nitro laptops** (encodings from PredatorSense 5's services,
  checked against OpenSense; changing them needs Experimental features):
  - the light bar the firmware drives: Off, Static, Breathing, Neon, Wave and Twinkling, with a
    colour;
  - **Dust Defender**, which runs the fans backwards for a while to blow dust out, and shows when
    it is running;
  - on 2025+ models with the embedded controller's USB interface: the operating modes go
    through it (with its rule for battery and weak USB-C adapters), the
    keyboard backlight timeout too, and the window shows the GPU overclock and Whisper Mode of the
    current mode;
  - for the HID lights: shared brightness, speed and direction, Acer's full effect lists for the
    Darfon logo, light bar and InfiniteRing and for the EC lighting keyboard, Wave on Sunrex
    keyboards, and the **MagForce WASD keys** on the Helios 16/18 of 2024 and 2025.
- **Added, shown only:** Acer's adaptive charging (on or off, and the learned charging window). Its
  switch is known from Acer's code alone, so Rusty Predator doesn't change it. The support report
  lists it, the light-bar layout and the embedded controller's answers.
- **Fixed:** the light bar was never detected, because the firmware answers its layout as a byte
  array.
- **Fixed:** a laptop whose GPU switch is set to Automatic no longer loses the GPU
  mode setting. On firmware from interface 2.86 the Turbo LED is left to the firmware, whose
  newer LED call the app can't drive yet.

## 0.2.3 (2026-11-07)

- **Security:** the start-at-logon and PredatorSense button setups now copy the program to
  `C:\Program Files\Rusty Predator` and run that copy. Before, their tasks ran the program as
  administrator from wherever it was unzipped, where other programs could replace it. Run the
  install scripts again to move existing setups over.
- **Security:** the settings file, `debug.log` and Eco's saved power plan in
  `%APPDATA%\RustyPredator` are now written with the user's own rights, without administrator
  rights. Any program running as the user can redirect that folder, and the button task starts the
  app as administrator without a prompt, so such a program could have had it overwrite system
  files.
- **Security:** `shutdown.exe` and `nvidia-smi.exe` are now found from the Windows folder that
  Windows reports, not from the `%SystemRoot%` variable. Any program of the user can set that
  variable for the button task, which starts the app as administrator without a prompt, so such a
  program could have had the app run its own program as administrator.
- **Fixed:** signing out or shutting down now puts the fans back on Auto and removes Eco's limits,
  as Exit does. Before, Balanced or Eco could leave the fans off with no app to start them.
- **Fixed:** a Turbo button press made while the app was starting, or while its event connection
  was being re-established, was missed until the next press.
- **Removed:** the `turbo_button_events` and `turbo_rearm_probe` research tools, whose results
  are in the firmware notes.

## 0.2.2 (2026-11-06)

- **Changed:** the Turbo button is now reported by the firmware instead of checked once a second.
  The app switches on the firmware's Launch Manager mode at start and after sleep, and off at exit.
  It falls back to checking once a second if the firmware refuses the mode.

## 0.2.1 (2026-11-04)

- **Fixed:** after charging from below 40 % on AC, Turbo and GPU overclock levels stayed refused
  with "Overclocking needs the AC adapter and at least 40% battery" until the next AC change, sleep
  or restart of the app. Choosing one now checks the battery at that moment.

## 0.2.0 (2026-11-03)

- **Renamed to Rusty Predator** (it was Predator Lite). The program is now `rusty-predator.exe`
  and the project is at <https://github.com/yavicosod/rusty-predator>. Settings move to
  `%APPDATA%\RustyPredator` at the first start. To update, see
  [the installation guide](docs/installation.md#from-predator-lite-011-or-older).

## 0.1.1 (2026-10-30)

- **Fixed:** the GPU mode box showed *Discrete only* at start while the laptop ran in Hybrid. The
  firmware reports Discrete after every start on the PT515-51, so the box now shows the mode
  Windows is running in, or the one chosen since Windows started. A switch is always written to
  the firmware, even when it already reports that mode.
- `--status` reports the running GPU mode next to the firmware value.
- **Docs:** on the PT515-51 a full shutdown turns the firmware's Win key lock back on (a
  restart doesn't). Predator Lite turns it off again when it starts and after sleep; the user
  guide now says so and points to starting it at logon.

## 0.1.0 (2026-10-29, first public release)

- **Monitoring:**
  - CPU, GPU and system temperatures.
  - RPM and real duty cycle of all three fans.
- **Fans:**
  - Auto, Max or Custom per group, with Custom calibrated to real duty.
  - CoolBoost.
- **Modes:**
  - Turbo (also from the physical Turbo button).
  - Balanced and Eco, with software fan curves.
  - Eco also turns Turbo Boost off through its own power plan and caps the GPU clock via
    `nvidia-smi`.
- **GPU and display:**
  - GPU overclock levels.
  - GPU mode (Hybrid / Discrete only) with a restart prompt.
  - LCD overdrive.
  - Battery rule for overclocking.
- **Keyboard:**
  - Zone RGB (up to 4 zones), static and the firmware effects.
  - Win key lock.
  - Backlight off when idle.
- **System:**
  - Boot animation and sound.
  - USB charging when off.
- **Buttons and tray:**
  - PredatorSense button: toggles the window, and can start the app with the setup script.
  - Tray icon and menu.
- **Settings:**
  - Saved in `settings.ini` and restored at start and after sleep.
  - Firmware-owned settings are read, never overwritten.
  - The keyboard lighting is left as it is until you change it in the app (the firmware can't
    report its effect).
- **Tools:**
  - Setup scripts for start at logon and the PredatorSense button.
  - Read-only `--status` report.
