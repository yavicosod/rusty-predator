# Supported laptops
Rusty Predator asks the firmware what a laptop has and shows only that, so it also runs on models
that aren't listed here. The list matters for what asking can't tell: some firmware answers for
functions it doesn't have, and some models need a different call. Those differences are in
[`src/models.rs`](../src/models.rs), one entry per group below.

**Only the PT515-51 was tested.** Everything else comes from Acer's own per-model files, BIOS
images, and the user reports of other tools (the Linux `acer-wmi` driver, Linuwu-Sense, OpenSense,
PreySense). The BIOS of 110 models also ran in an emulator with this app sending it commands. That shows
what the firmware accepts, not what fans and lights then do. The last line of the window's System group says how well your laptop is known.
To look up one model, see the [test status of every model](test-status.md).

| How well known | Meaning |
| --- | --- |
| Tested | Rusty Predator was used on it. |
| BIOS | Its BIOS was read, by this project or by OpenSense. |
| Other tools | Users of another tool reported that the same firmware interface works. |
| Acer's software | Only named in PredatorSense's or NitroSense's own files. |

If your laptop is here and something is wrong, or it isn't here at all, click **Report a problem**.

## Predator, 2018 to 2021
| Models | Known from | What is different |
| --- | --- | --- |
| PT515-51 | **Tested** | Fan speeds go through a table measured on it. Its lighting effects have codes of their own. It has the GPU switch although it doesn't list GPU modes. |
| PT515-52 | BIOS | Fans: added to Auto. The keyboard isn't lit through the BIOS, and the backlight timeout does nothing; both are hidden. |
| PH315-53 | BIOS | Fans: added to Auto, 10 % steps. |
| PH315-52, PH317-53, PH317-54 | BIOS | The backlight timeout is 30 seconds or never; other times are not offered. The firmware says the Win key is locked until it was set once, so the app ignores that. |
| PH315-54, PT315-53 | BIOS | Fans: added to Auto, 10 % steps. Two kinds of board share these names; CoolBoost is hidden on the one with a Turbo light, where it does nothing. |
| PT315-51 | BIOS | No logo light (the firmware's command for one changes keyboard colours). |
| PH315-55, PH315-55s | BIOS | Fans: added to Auto, 10 % steps. The Turbo key means Turbo, not "next mode". No GPU overclock levels. |
| PH317-56, PT516-51s, PT516-52s | BIOS | Fans: added to Auto, 10 % steps. |
| PH517-51, PH517-61 | BIOS | Fans: real speed. Static colours only, with red at 80 %, Acer's colour correction for these keyboards. LCD overdrive, boot animation, backlight timeout, GPU switch and GPU overclock are hidden: Acer offers none of them. |
| PH517-52 | BIOS | Fans: real speed. The Turbo light is switched by the Turbo flag only. |
| PH717-71 | BIOS | Fans: real speed. LCD overdrive, Win key lock, backlight timeout and keyboard lighting answer but do nothing, so they are hidden; the USB keyboard has its own. The GPU stays at Faster or below while the keyboard is slid shut. The app's Turbo doesn't switch the Turbo light. |
| PT917-71 | BIOS | The same settings are hidden as on the PH717-71. The Turbo flag is never written: it would land in another register. |
| PT314-52s, PT316-51s | BIOS | Fans: real speed. |
| PT314-51s | BIOS | Fans: added to Auto, 10 % steps. The keyboard isn't lit through the BIOS. |
| PT315-52 | BIOS | |
| PH314-51s, PH314-52s, PH717-72, PT314-51, PT316-51 | Other tools | |

## Nitro, 2018 to 2022
These use NitroSense 3's version of the keyboard lighting command, which needs Experimental features.

| Models | Known from | What is different |
| --- | --- | --- |
| AN515-51s, AN715-41 | Acer's software | |
| AN715-52, N9500-A | BIOS | |
| AN515-43 | BIOS | No logo light. The Turbo flag is never written: it would land in another register. |
| AN517-51, AN715-51 | BIOS | No logo light (the firmware's command for one changes keyboard colours). |
| AN515-56, AN517-41, AN517-52, AN517-53, AN517-54, T9300 | BIOS | Fans: added to Auto, 10 % steps. |
| AN515-42, AN515-52, AN515-53 | BIOS | NitroSense offers them fans, CoolBoost and the Win key only; the rest is hidden. |
| AN515-57 | BIOS | Fans: added to Auto, 10 % steps. Has Meteor and Twinkling. A one-colour keyboard has a brightness control. |
| AN515-44 | BIOS | Zone colours must be sent before the lighting command, or the keyboard goes dark. |
| AN515-55 | BIOS | As the AN515-44. Fans: added to Auto, 10 % steps. |
| AN515-45 | BIOS | Fans: added to Auto, 10 % steps. No GPU switch, although the firmware answers for one. |
| AN515-46 | BIOS | Fans: added to Auto, 10 % steps. Only Quiet, Balanced and Performance do something. CoolBoost, LCD overdrive and boot animation are hidden. An all-black keyboard is sent as brightness 0, because the firmware would turn it red. |
| AN515-47 | BIOS | As above, with the boot animation. |
| AN517-42, AN517-43 | BIOS | As above, with LCD overdrive too. |
| AN515-54 | BIOS | The backlight timeout turns the keyboard dark until a restart, and is hidden. No logo light (the firmware's command for one changes keyboard colours). |
| AN515-58, AN517-55 | BIOS | Fans: added to Auto, 10 % steps. Only Quiet, Balanced and Performance do something; Turbo is hidden from the firmware modes, and so are CoolBoost and a light bar that isn't there. Has Fn lock, Meteor and Twinkling. A one-colour keyboard has a brightness control. |
| ANX | Acer's software | Another name of the AN515-58. |

## Predator, 2023 and later
| Models | Known from | What is different |
| --- | --- | --- |
| PH16-71, PH18-71, PT14-51, PT16-51, PTX17-71 | BIOS | Fans: real speed. |
| PHN16-71 | BIOS | Fans: real speed. CoolBoost is hidden. |
| PH16-72, PH16-73, PH18-72, PH18-73, PHN16S-I51, PTN16-51, T7001 | BIOS | Fans: added to Auto. |
| PHN14-51, PHN14-71, PHN16-72, PHN18-71 | BIOS | Fans: added to Auto, 10 % steps. The BIOS answers for a light bar that isn't there; it is hidden. |
| PH3D15-71 | BIOS | Fans: added to Auto, 10 % steps. |
| PHN16-73, PHN16S-71, PHN18-72 | BIOS | One BIOS for the three. Fans: added to Auto. The keyboard isn't lit through the BIOS. It appears in the Lighting group when its USB device is found. |
| PHN16-I71, PHN16S-I71, PHN18-I71, PH18-I71 | BIOS | As above. The USB chip of the PH18-I71 lights the mode key only. |
| PT14-52T | BIOS | Fans: added to Auto. The Win key lock is refused, and is hidden. The operating modes only work through the controller's USB interface. |
| PH18-I72, PHN16-I31, PTN16-71 | Acer's software | |

## Nitro, 2023 and later
| Models | Known from | What is different |
| --- | --- | --- |
| AN16-41 | BIOS | Fans: real speed. The backlight timeout "Never" turns the keyboard dark after a few seconds, so it isn't offered. |
| AN16-51, AN17-41, AN17-51, AN17-71 | BIOS | Fans: real speed. |
| AN16-42, AN16-43, AN16-73, AN17-42, AN17-72, ANV14-61, ANV15-A31 | BIOS | Fans: added to Auto. |
| AN16-61, AN16S-61, AN18-61 | BIOS | Fans: added to Auto. The keyboard isn't lit through the BIOS. It appears in the Lighting group when its USB device is found. |
| AN14-41 | BIOS | Fans: added to Auto, 10 % steps. An all-black keyboard is sent as brightness 0, because the firmware would turn it red. |
| ANV15-41, ANV15-42 | BIOS | Fans: added to Auto. No keyboard lighting. |
| ANV15-51, ANV15-52 | BIOS | Two different boards share these names, and the app tells them apart by the controller's USB interface. Without it, fan speeds are real speeds and the modes are Quiet, Balanced, Performance and Eco. With it, the modes go through that interface, and Custom fan speeds are added to Auto. CoolBoost does nothing on either and is hidden. |
| ANV16-41 | BIOS | Fans: added to Auto, 10 % steps. Has colour zones although it reports a single colour. An all-black keyboard is sent as brightness 0, because the firmware would turn it red. CoolBoost is hidden. |
| ANV16-42, ANV16-61, ANV16-71, ANV16S-71 | BIOS | Fans: added to Auto, 10 % steps. CoolBoost and the keyboard's lighting commands do nothing and are hidden, and so is the logo light of the ANV16-71. The ANV16-71 and ANV16S-71 have Fn lock. |
| ANV16-A31, ANV16-A71, ANV16S-41, ANV16S-61 | BIOS | As above, without the 10 % steps and Fn lock. |
| ANV16-72, ANV16-I31 | BIOS | As above, and the operating modes only work through the controller's USB interface. |
| ANV17-41, ANV17-61 | BIOS | Fans: added to Auto, 10 % steps. |
| ANV17-I31 | BIOS | Fans: real speed. The keyboard's lighting commands and the Win key lock are refused, and are hidden. |
| NL16-71G (Nitro Lite) | BIOS | Its operating modes are where other models have CoolBoost. |
| ANV14-62 | BIOS | |
| AN16-71, AN16-72, AN16-74, AN16-A71, AN16-A91, AN18-71, ANE16-I51, ANE16-N51, ANV14-71, ANV15-A32, ANV15-I31, ANV16-A33, ANV16-I32, ANV16-I51, ANV16S-I51, ANV17-71, ANV17-A31 | Acer's software | |

## On every model
- **Custom fan speed** means one of two things, where the tables say so:
  - **Real speed:** the fan runs at the percentage. The firmware doesn't speed it up when it gets hot,
    so the app never sends less than 30 % and goes to Max when it is too hot.
  - **Added to Auto:** the firmware adds it to its own curve, on some laptops in 10 % steps. 0 % is Auto
    and 100 % is full speed, so neither Custom nor the Balanced and Eco curves can make those fans quieter
    than Auto. The window then shows `+40%`.
- **Operating modes** set through the BIOS go by way of Balanced, except on the Nitro V models known
  to store them directly. Some firmware steps the power profile up or down from the current mode,
  and only Balanced sets it outright.
- **Missing features** are recognized by the firmware's own list of sensors, its list of GPU modes,
  and the value `0xFF`, which some firmware answers for a setting it doesn't have.
- **The keyboard's zones** come from the laptop's SMBIOS data where the firmware can set but not
  read them, and there are never more than it says. Keyboards with one colour or per-key lighting get no zone controls.
