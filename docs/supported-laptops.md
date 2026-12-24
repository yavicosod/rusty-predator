# Supported laptops
Rusty Predator asks the firmware what a laptop has and shows only that, so it also runs on models
that aren't listed here. The list matters for what asking can't tell: some firmware answers for
functions it doesn't have, and some models need a different call. Those differences are in
[`src/models.rs`](../src/models.rs), one entry per group below.

**Only the PT515-51 was tested.** Everything else comes from Acer's own per-model files, BIOS
images, and the user reports of other tools (the Linux `acer-wmi` driver, Linuwu-Sense, OpenSense,
PreySense). The last line of the window's System group says how well your laptop is known.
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
| PT515-52 | BIOS | Custom fan speeds are added to Auto (see below). The keyboard isn't lit through the BIOS, and the backlight timeout does nothing; both are hidden. |
| PH315-53 | BIOS | Custom fan speeds are added to Auto, in steps of 10 %. |
| PH315-52, PH315-54 | Other tools | |
| PH317-53, PT315-51 | Acer's software | |
| PH315-55, PH315-55s | Other tools | The Turbo key means Turbo, not "next mode". No GPU overclock levels. |
| PH517-51, PH517-61 | Acer's software | Static colours only, with red at 80 %, Acer's colour correction for these keyboards. LCD overdrive, boot animation, backlight timeout, GPU switch and GPU overclock are hidden: Acer offers none of them. |
| PH717-71 | BIOS | A Custom fan speed is the fan's real speed, so the app never sends less than 30 %. LCD overdrive, Win key lock, backlight timeout and keyboard lighting answer but do nothing, so they are hidden; the USB keyboard has its own. The GPU stays at Faster or below while the keyboard is slid shut. |
| PT917-71 | Acer's software | As the PH717-71, without the fan rule. |
| PH314-51s, PH314-52s, PH317-54, PH317-56, PH517-52, PH717-72, PT314-51, PT314-52s, PT315-52, PT315-53, PT316-51, PT316-51s, PT516-51s, PT516-52s | Other tools | |
| PT314-51s | Other tools | The keyboard isn't lit through the BIOS. |

## Nitro, 2018 to 2022
These use NitroSense 3's version of the keyboard lighting command, which needs Experimental features.

| Models | Known from | What is different |
| --- | --- | --- |
| AN515-43, AN515-51s, AN515-56, AN517-51, AN517-52, AN517-53, AN715-41, AN715-51, AN715-52, N9500-A, T9300 | Acer's software | |
| AN515-42, AN515-52, AN515-53 | Acer's software | NitroSense offers them fans, CoolBoost and the Win key only; the rest is hidden. |
| AN515-57 | Other tools | Custom fan speeds are added to Auto, in steps of 10 %. Has Meteor and Twinkling. A one-colour keyboard has a brightness control. |
| AN517-41, AN517-54 | Other tools | |
| AN515-44, AN515-55 | Other tools | Zone colours must be sent before the lighting command, or the keyboard goes dark. |
| AN515-45 | BIOS | No GPU switch, although the firmware answers for one. |
| AN515-46 | Other tools | Only Quiet, Balanced and Performance do something. CoolBoost, LCD overdrive and boot animation are hidden. |
| AN515-47 | Other tools | As above, with the boot animation. |
| AN517-42, AN517-43, ANX | Other tools; AN517-43 and ANX Acer's software | Only Quiet, Balanced and Performance do something. CoolBoost is hidden. |
| AN515-54 | Other tools | The backlight timeout turns the keyboard dark until a restart, and is hidden. |
| AN515-58, AN517-55 | BIOS | Only Quiet, Balanced and Performance do something; Turbo is hidden from the firmware modes, and so are CoolBoost and a light bar that isn't there. Custom fan speeds are added to Auto, in steps of 10 %. Has Fn lock, Meteor and Twinkling. A one-colour keyboard has a brightness control. |

## Predator, 2023 and later
| Models | Known from | What is different |
| --- | --- | --- |
| PH16-71, PH16-72, PH18-71, PH18-73, PHN14-51, PHN16-72, PT14-51, PTX17-71 | Other tools | |
| PHN16-71 | BIOS | A Custom fan speed is the fan's real speed (30 % minimum), and nothing in the firmware raises it when it gets hot, so the app does. CoolBoost is hidden. |
| PHN18-71 | Other tools | Custom fan speeds are added to Auto, in steps of 10 %. |
| PHN16-73, PHN16S-71, PHN18-72 | BIOS | One BIOS for the three. Custom fan speeds are added to Auto. The keyboard isn't lit through the BIOS. It appears in the Lighting group when its USB device is found. |
| PH3D15-71, PT16-51, PH18-72, PTN16-51, T7001, PH16-73, PT14-52T, PHN14-71, PTN16-71, PH18-I71, PH18-I72, PHN16-I31, PHN16-I71, PHN16S-I51, PHN16S-I71, PHN18-I71 | Acer's software | |

## Nitro, 2023 and later
| Models | Known from | What is different |
| --- | --- | --- |
| AN16-41 | Other tools | The backlight timeout "Never" turns the keyboard dark after a few seconds, so it isn't offered. |
| AN16-42, AN16-43, AN17-41, AN17-42, AN17-51 | Other tools | |
| ANV15-41, ANV15-42, ANV15-52 | Other tools; ANV15-42 Acer's software | No keyboard lighting. On the ANV15-52 the charge window does nothing. |
| ANV15-51 | BIOS | Two different boards share this name, and the app tells them apart by the controller's USB interface. Without it, fan speeds are real speeds (30 % minimum) and the modes are Quiet, Balanced, Performance and Eco. With it, the modes go through that interface, and Custom fan speeds are added to Auto. CoolBoost does nothing on either and is hidden. |
| ANV16-41 | BIOS | Has colour zones although it reports a single colour. An all-black keyboard is sent as brightness 0, because the firmware would turn it red. CoolBoost is hidden. |
| ANV16-42, ANV16-61, ANV16-71, ANV16-A31, ANV16-A71, ANV16S-41, ANV16S-61, ANV16S-71 | BIOS | CoolBoost and the keyboard's lighting commands do nothing and are hidden. The ANV16-71 and ANV16S-71 have Fn lock. |
| ANV16-72, ANV16-I31 | BIOS | As above, and the operating modes only work through the controller's USB interface. |
| NL16-71G (Nitro Lite) | BIOS | Its operating modes are where other models have CoolBoost. |
| AN14-41, AN16-51, AN16-61, AN16-71, AN16-72, AN16-73, AN16-74, AN16-A71, AN16-A91, AN16S-61, AN17-71, AN17-72, AN18-61, AN18-71, ANE16-I51, ANE16-N51, ANV14-61, ANV14-62, ANV14-71, ANV15-A31, ANV15-A32, ANV15-I31, ANV16-A33, ANV16-I32, ANV16-I51, ANV16S-I51, ANV17-41, ANV17-61, ANV17-71, ANV17-A31, ANV17-I31 | Acer's software | |

## On every model
- **Custom fan speed** means one of two things. On some laptops it is the fan's speed. On others the
  firmware adds it to its own curve: 0 % is Auto and 100 % is full speed, so neither Custom nor the
  Balanced and Eco curves can make those fans quieter than Auto. The window then shows `+40%`.
- **Operating modes** set through the BIOS go by way of Balanced, except on the Nitro V models known
  to store them directly. Some firmware steps the power profile up or down from the current mode,
  and only Balanced sets it outright.
- **Missing features** are recognized by the firmware's own list of sensors, its list of GPU modes,
  and the value `0xFF`, which some firmware answers for a setting it doesn't have.
- **The keyboard's zones** come from the laptop's SMBIOS data where the firmware can set but not
  read them. Keyboards with one colour or per-key lighting get no zone controls.
