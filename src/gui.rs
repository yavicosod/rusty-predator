//! Native Win32 window + tray icon. No framework; standard controls only.
//!
//! `run` connects, restores the settings, builds the window and runs the message loop. All
//! state lives in one `App` reached from the window's `GWLP_USERDATA`; every user action goes
//! through the `Controller` and ends in `App::done` (status line, save, refresh controls).
//!
//! Inputs besides the controls: the tray icon, a WMI event thread (`APGeEvent` hotkeys, including
//! the Turbo button in Launch Manager mode), a timer polling the Turbo button when the firmware
//! refuses that mode, raw keyboard input for the PredatorSense button, `--toggle` /
//! second-instance messages, and power broadcasts (battery, resume from sleep).
//!
//! Resource use: sensors are polled every 2 s only while the window is visible; when hidden in
//! the tray the process just blocks in `GetMessage` and the hotkey thread blocks inside WMI.

use crate::controller::{Capabilities, Controller, Error, FanGuard, TurboButton};
use crate::eco_limits::WindowsEcoLimiter;
use crate::hid;
use crate::hid::ec_hid::{ChargeWindow, OcProfile};
use crate::models;
use crate::protocol::{
    decode_event, decode_hid_key, format_sensor, is_predator_key, kb_timeout_label, next_gpu_mode, running_gpu_mode,
    usb_charge_label, Direction, FanGroup, FanMode, GpuMode, GpuOc, HidKey, HwEvent, KbBacklight, KbEffect, LogoEffect,
    OpMode, OpTransport, Rgb, Sensor, HOTKEY_USAGE_PAGE, KB_BRIGHTNESS_STEP, KB_MAX_BRIGHTNESS, KB_MAX_SPEED, KB_ZONES,
    SCAN_LAUNCH_APP1, SCAN_MODE_KEY, SCAN_PREDATOR_KEY, USB_CHARGE_FLOORS, VK_LAUNCH_APP1, VK_PREDATOR_KEY,
};
use crate::protocol::{AdaptiveCharging, FirmwareError, LightBarEffect, DUST_DEFENDER_BUSY};
use crate::settings::{self, LightChoice};
use crate::status_report;
use crate::system::{
    battery_charging, display_adapter_ids, firmware_ids, hidden_command, pending_gpu_mode, power_status,
    remember_pending_gpu_mode, reveal_in_explorer, size_u32,
};
use crate::wmi::{EventStream, Wmi};
use std::fmt::Write;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontIndirectW, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawEdge, DrawFocusRect, DrawTextW, FillRect, GetDC, GetMonitorInfoW, GetSysColor,
    GetSysColorBrush, InflateRect, InvalidateRect, MonitorFromWindow, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    UpdateWindow, ANTIALIASED_QUALITY, BF_ADJUST, BF_RECT, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, COLOR_GRAYTEXT,
    DEFAULT_CHARSET, DT_CENTER, DT_SINGLELINE, DT_VCENTER, EDGE_RAISED, EDGE_SUNKEN, FW_HEAVY, HDC, HFONT, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW};
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, DRAWITEMSTRUCT, ICC_BAR_CLASSES, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, ODS_DISABLED,
    ODS_FOCUS, ODS_SELECTED,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK,
    RID_INPUT, RIM_TYPEHID, RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_NONE, NIIF_NOSOUND, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, AllowSetForegroundWindow, AppendMenuW, BringWindowToTop, CreateIconIndirect, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW,
    GetCursorPos, GetDlgCtrlID, GetDlgItem, GetForegroundWindow, GetMessageW, GetWindow, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsDialogMessageW, IsIconic, IsWindow, IsWindowVisible,
    KillTimer, LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    SwitchToThisWindow, SystemParametersInfoW, TrackPopupMenu, TranslateMessage, ASFW_ANY, CW_USEDEFAULT,
    GWLP_USERDATA, GW_CHILD, GW_OWNER, HICON, HMENU, ICONINFO, IDC_ARROW, IDNO, IDYES, MB_DEFBUTTON2, MB_ICONERROR,
    MB_ICONQUESTION, MB_OK, MB_YESNO, MB_YESNOCANCEL, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
    NONCLIENTMETRICSW, RI_KEY_BREAK, RI_KEY_E0, SIZE_MINIMIZED, SIZE_RESTORED, SPI_GETNONCLIENTMETRICS, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOZORDER, SW_HIDE, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, TPM_RIGHTBUTTON,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_APPCOMMAND, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_CTLCOLORSTATIC,
    WM_DESTROY, WM_DRAWITEM, WM_ENDSESSION, WM_HSCROLL, WM_INPUT, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_POWERBROADCAST,
    WM_RBUTTONUP, WM_SETFONT, WM_SIZE, WM_TIMER, WM_USER, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_GROUP, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

/// Window class; a second instance finds the running one by it.
const CLASS: PCWSTR = w!("RustyPredator.Main");
const TITLE: &str = "Rusty Predator";

// Control ids. Each fan group's row uses the same ids offset by `group index * FAN_ID_STRIDE`.
const FAN_ID_STRIDE: i32 = 10;
const ID_FAN_RADIO: i32 = 100; // + group*stride + mode index (0..3)
const ID_FAN_TRACK: i32 = 103; // + group*stride
const ID_FAN_PCT: i32 = 104; // + group*stride
const ID_FAN_TRACK_GPU: i32 = ID_FAN_TRACK + fan_row(FanGroup::Gpu);
const ID_TURBO: i32 = 120;
const ID_GPU_OC: i32 = 121;
const ID_LCD: i32 = 122;
const ID_ECO: i32 = 123;
const ID_GPU_MODE: i32 = 124;
const ID_GPU_MODE_NOTE: i32 = 125;
const ID_COOLBOOST: i32 = 126;
const ID_BALANCED: i32 = 127;
const ID_WIN_KEY: i32 = 128;
const ID_BOOT: i32 = 129;
const ID_KB_EFFECT: i32 = 130;
const ID_KB_DIR: i32 = 131;
const ID_KB_BRIGHT: i32 = 132;
const ID_KB_SPEED: i32 = 133;
const ID_KB_TIMEOUT: i32 = 134;
const ID_USB_CHARGE: i32 = 135;
const ID_ZONE: i32 = 140; // + zone
const ID_KB_COLOR: i32 = 144;
const ID_SENSOR: i32 = 150; // + index in Sensor::ALL
const ID_STATUS: i32 = 160;
const ID_DETECT: i32 = 161;
const ID_SEND_REPORT: i32 = 162;
const ID_OP_MODE: i32 = 170;
const ID_BATTERY_LIMIT: i32 = 171;
const ID_LOGO_EFFECT: i32 = 172;
const ID_LOGO_COLOR: i32 = 173;
const ID_EXPERIMENTAL: i32 = 174;
const ID_LIGHT_BAR_EFFECT: i32 = 175;
const ID_LIGHT_BAR_COLOR: i32 = 176;
const ID_DUST_DEFENDER: i32 = 177;
const ID_DUST_STATUS: i32 = 178;
const ID_ADAPTIVE: i32 = 179;
const ID_EC_INFO: i32 = 180;
const ID_EC_CHARGE: i32 = 181;
const ID_LIGHT_BRIGHT: i32 = 182;
const ID_LIGHT_SPEED: i32 = 183;
const ID_LIGHT_DIR: i32 = 184;
const ID_MODEL: i32 = 185;
const ID_FN_LOCK: i32 = 186;
const ID_FAN_NOTE: i32 = 187;
const ID_BATTERY_INFO: i32 = 188;
const ID_CHARGE_WINDOW: i32 = 189;
// Tray menu items.
const IDM_SHOW: usize = 200;
const IDM_TURBO: usize = 201;
const IDM_EXIT: usize = 202;
const IDM_TURBO_BUTTON: usize = 203;
const IDM_ECO: usize = 204;
const IDM_BALANCED: usize = 205;
const IDM_DETECT: usize = 206;
const IDM_SEND_REPORT: usize = 207;

/// Tray icon callback (mouse message in the low word of lParam).
const WM_APP_TRAY: u32 = WM_APP + 1;
/// From the event thread: `APGeEvent` detail bytes 0 and 1 in wParam / lParam.
const WM_APP_HWEVENT: u32 = WM_APP + 2;
/// Sent by a second instance started without `--toggle`: show the window.
const WM_APP_SHOW: u32 = WM_APP + 3;
/// Sent by `--toggle` (PredatorSense button launcher) to a running instance.
const WM_APP_TOGGLE: u32 = WM_APP + 4;
const TIMER_SENSORS: usize = 1;
const SENSOR_PERIOD_MS: u32 = 2000;
/// When the firmware refuses Launch Manager mode, the Turbo button gives no event, so its flag is
/// read this often (~9 ms/read).
const TIMER_TURBO_BUTTON: usize = 2;
const TURBO_BUTTON_PERIOD_MS: u32 = 1000;
/// Balanced/Eco fan curve tick (only while one of them is on, also when hidden in the tray).
const TIMER_CURVE: usize = 3;
const CURVE_PERIOD_MS: u32 = 2000;
/// After a change of the power source: Windows and the firmware send several events per plug.
const TIMER_POWER: usize = 4;
const POWER_SETTLE_MS: u32 = 2500;
/// After sleep the settings are sent a second time: the firmware may still be restoring its own.
const TIMER_RESUME: usize = 5;
const RESUME_AGAIN_MS: u32 = 6000;
/// Two reports of one key press (firmware event, HID report, scan code) come this close together.
const KEY_ECHO_MS: u64 = 300;
/// The charge windows offered, in percent: charging stops at the first and starts again at the second.
const CHARGE_WINDOWS: [(u8, u8); 5] = [(60, 50), (70, 60), (80, 50), (80, 70), (90, 80)];
/// wParam of a `WM_APP_HWEVENT` that is no event, but asks to compare the Turbo flag.
const CHECK_TURBO_FLAG: usize = usize::MAX;
/// A `--toggle` this soon after a raw-input press of the PredatorSense button is the launcher's
/// echo of that press (Explorer takes up to ~1 s to start it).
const TOGGLE_ECHO_MS: u64 = 2500;

// Raw control styles / messages (kept as plain integers to avoid newtype juggling; the
// trailing `_` keeps them apart from the windows crate's typed constants of the same name).
const BS_AUTOCHECKBOX_: u32 = 0x3;
const BS_GROUPBOX_: u32 = 0x7;
const BS_AUTORADIOBUTTON_: u32 = 0x9;
const BS_OWNERDRAW_: u32 = 0xB;
const BS_PUSHLIKE_: u32 = 0x1000;
const SS_CENTERIMAGE_: u32 = 0x200;
const SS_ENDELLIPSIS_: u32 = 0x4000;
const CBS_DROPDOWNLIST_: u32 = 0x3;
const TBS_AUTOTICKS_: u32 = 0x1;
const TBS_NOTICKS_: u32 = 0x10;
const TBM_GETPOS_: u32 = WM_USER;
const TBM_SETPOS_: u32 = WM_USER + 5;
const TBM_SETRANGE_: u32 = WM_USER + 6;
const TBM_SETTICFREQ_: u32 = WM_USER + 20;
const TBM_SETPAGESIZE_: u32 = WM_USER + 21;
const TB_THUMBTRACK_: u32 = 5;
const CB_ADDSTRING_: u32 = 0x143;
const CB_GETCURSEL_: u32 = 0x147;
const CB_SETCURSEL_: u32 = 0x14E;
const CBN_SELCHANGE_: u32 = 1;
const BM_GETCHECK_: u32 = 0xF0;
const BM_SETCHECK_: u32 = 0xF1;
const BN_CLICKED_: u32 = 0;
const PBT_APMPOWERSTATUSCHANGE_: usize = 0xA;
const APPCOMMAND_LAUNCH_APP1_: u32 = 17;
const PBT_APMRESUMEAUTOMATIC_: usize = 0x12;

/// Fan modes in radio-button order.
const FAN_MODES: [FanMode; 3] = [FanMode::Auto, FanMode::Max, FanMode::Custom];

/// Everything the window procedure works with.
#[allow(clippy::struct_excessive_bools, reason = "independent facts about the window and the session")]
struct App {
    ctl: Controller<Wmi>,
    hwnd: HWND,
    font: HFONT,
    icon: HICON,
    icon_small: HICON,
    /// System DPI / 96: layout coordinates are in 96-DPI pixels.
    scale: f32,
    /// A settings file exists (or the user changed something): reapply on resume, save on change.
    has_saved_settings: bool,
    /// `sync` is updating the controls: ignore the notifications that causes.
    syncing: bool,
    /// Message id Explorer broadcasts when it restarts (the tray icon must be re-added).
    taskbar_created: u32,
    /// The color dialog's custom colors, kept for the session.
    custom_colors: [COLORREF; 16],
    /// Text shown per sensor label, to skip redundant redraws.
    sensor_text: Vec<String>,
    /// PredatorSense button currently held (ignore auto-repeat).
    predator_key_held: bool,
    /// When the button was last handled from raw input; the `--toggle` request Explorer sends
    /// for the same press (remapped key) arrives later and must not toggle again.
    predator_key_pressed_at: Option<std::time::Instant>,
    /// When the mode key and the PredatorSense key were last handled (`KEY_ECHO_MS`).
    mode_key_at: Option<std::time::Instant>,
    /// GPU mode in use since boot, and the one the firmware will use from the next start (`None`
    /// without a GPU mode switch). `gpu_mode_changed`: it was switched since Windows started.
    gpu_mode_running: GpuMode,
    gpu_mode_next: Option<GpuMode>,
    gpu_mode_changed: bool,
    /// The operating mode the mode key's own light shows.
    mode_shown: Option<OpMode>,
    /// The user was told that the battery charges past the limit.
    limit_warned: bool,
    /// Windows-key lock and backlight timeout of a USB keyboard, which replace the firmware's.
    key_options: Option<hid::key_options::KeyOptions>,
    /// Acer HID lights found at start (`hid::detect`) and, per light, the effect (combo index)
    /// and colour last chosen here (the devices can't report them).
    lights: Vec<hid::Light>,
    light_state: Vec<(Option<usize>, Rgb)>,
    /// The open per-key window (default when closed) and the light it edits.
    per_key: HWND,
    per_key_light: usize,
    /// The colours it shows; they go into the settings when applied.
    per_key_colors: Vec<Rgb>,
    /// While the window is built: how far right the current column starts.
    column_x: i32,
}

/// UTF-16 string for Win32 calls.
pub(crate) fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

/// `SendMessageW` with plain integers.
unsafe fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    SendMessageW(h, msg, Some(WPARAM(wp)), Some(LPARAM(lp))).0
}

/// The child control with this id.
unsafe fn item(parent: HWND, id: i32) -> HWND {
    GetDlgItem(Some(parent), id).unwrap_or_default()
}

/// Low 16 bits of a message parameter (Win32 `LOWORD`).
#[allow(clippy::cast_possible_truncation, reason = "keeping the low 16 bits is the point")]
const fn loword(v: usize) -> u16 {
    v as u16
}

/// Bits 16..32 of a message parameter (Win32 `HIWORD`).
#[allow(clippy::cast_possible_truncation, reason = "keeping 16 bits is the point")]
const fn hiword(v: usize) -> u16 {
    (v >> 16) as u16
}

/// Control id of item `index` in a row of controls whose ids start at `base` (sensor labels,
/// zone buttons).
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "rows hold fewer than 16 controls")]
const fn row_id(base: i32, index: usize) -> i32 {
    base + index as i32
}

/// Position of control `id` in the row of `len` controls starting at `base`, if it is in it.
fn row_index(id: i32, base: i32, len: usize) -> Option<usize> {
    usize::try_from(id - base).ok().filter(|&i| i < len)
}

/// Id offset of fan group `g`'s row of controls: its ids are `ID_FAN_*` plus this.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "there are two fan groups")]
const fn fan_row(g: FanGroup) -> i32 {
    g.index() as i32 * FAN_ID_STRIDE
}

/// The fan group and mode of a fan mode radio button; `None` for any other control.
fn fan_radio(id: i32) -> Option<(FanGroup, FanMode)> {
    let offset = id - ID_FAN_RADIO;
    let group = FanGroup::ALL.get(usize::try_from(offset / FAN_ID_STRIDE).ok()?)?;
    let mode = FAN_MODES.get(usize::try_from(offset % FAN_ID_STRIDE).ok()?)?;
    Some((*group, *mode))
}

/// `v` layout pixels (96 DPI) in device pixels at display `scale`.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "layout sizes are far below 2^23")]
fn scale_px(v: i32, scale: f32) -> i32 {
    (v as f32 * scale).round() as i32
}

/// Main window style (also used to size it from its client area).
const MAIN_STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);
/// Layout in 96-DPI pixels: client width, group box x and width, first control x, gaps.
const CLIENT_W: i32 = 460;
const GROUP_X: i32 = 8;
const GROUP_W: i32 = 444;
const ROW_X: i32 = 20;
/// From one column of groups to the next.
const COLUMN: i32 = GROUP_W + GROUP_X;
/// Right end of the rows, as far from the window's edge as their left end.
const ROW_END: i32 = CLIENT_W - ROW_X;
/// Width of the Support report button.
const DETECT_W: i32 = 110;
/// Width of the status line: what the button next to it leaves.
const STATUS_W: i32 = ROW_END - ROW_X - DETECT_W - GAP_X;
const GAP_X: i32 = 6;
const GAP_Y: i32 = 6;
/// Space above a group's first row (its title) and below its last row.
const GROUP_TOP: i32 = 20;
const GROUP_BOTTOM: i32 = 10;

/// What a layout row control is.
#[derive(Clone, Copy)]
enum Kind<'a> {
    Label(&'a str),
    Check(&'a str),
    /// Push-like check box; `true` starts a Tab group.
    Toggle(&'a str, bool),
    /// Radio button; `true` starts its group.
    Radio(&'a str, bool),
    Combo(&'a [&'a str]),
    Slider(u8, u8),
    /// Owner-drawn colour swatch button.
    Swatch(&'a str),
    Button(&'a str),
}

impl Kind<'_> {
    /// Height in 96-DPI pixels, and the offset from the row's top that lines it up with labels.
    const fn metrics(self) -> (i32, i32) {
        match self {
            Kind::Toggle(..) => (28, 0),
            Kind::Slider(..) => (28, -2),
            Kind::Swatch(_) => (30, 0),
            Kind::Combo(_) => (24, -1),
            _ => (24, 0),
        }
    }
}

/// One control of a layout row: what it is, its id (-1 when never addressed), its width, and
/// whether this laptop has the feature. Hidden controls are still created (so the code that
/// addresses controls by id needs no checks) but take no space.
struct Ctl<'a> {
    kind: Kind<'a>,
    id: i32,
    w: i32,
    show: bool,
}

/// x of each control of a row: shown ones packed left to right from `x0` with `GAP_X` between;
/// hidden ones get the x where they would go, without advancing it.
fn pack_row(x0: i32, items: &[(i32, bool)]) -> Vec<i32> {
    let mut x = x0;
    items
        .iter()
        .map(|&(w, show)| {
            let at = x;
            if show {
                x += w + GAP_X;
            }
            at
        })
        .collect()
}

/// Group boxes of the main window.
const GROUPS: usize = 6;

/// The number of the first group of the second column, so that the taller column is as short as
/// possible. `ends`: where the first group starts, then where each one ends, in one column.
fn best_split(ends: &[i32]) -> usize {
    let last = ends.len() - 1;
    (1..last).min_by_key(|&i| (ends[i] - ends[0]).max(ends[last] - ends[i])).unwrap_or(last)
}

/// The part of the screen with most of `window` (or of the main screen) that the taskbar leaves free.
pub(crate) unsafe fn work_area(window: Option<HWND>) -> Option<RECT> {
    let default = if window.is_some() { MONITOR_DEFAULTTONEAREST } else { MONITOR_DEFAULTTOPRIMARY };
    let mut screen = MONITORINFO { cbSize: size_u32::<MONITORINFO>(), ..Default::default() };
    let monitor = MonitorFromWindow(window.unwrap_or_default(), default);
    GetMonitorInfoW(monitor, &raw mut screen).as_bool().then_some(screen.rcWork)
}

/// Height of a row: its tallest shown control, 0 when nothing in it is shown.
fn row_height(items: &[(i32, bool)]) -> i32 {
    items.iter().filter(|(_, show)| *show).map(|(h, _)| *h).max().unwrap_or(0)
}

/// The read-only line under the firmware mode on EC HID models: the mode's GPU overclock profile
/// and power limits.
fn ec_oc_text(p: Option<OcProfile>) -> String {
    let Some(p) = p else { return "GPU overclock of this mode: none".into() };
    let mut text = format!("GPU +{}/+{} MHz", p.core_mhz, p.memory_mhz);
    if let Some(w) = p.gpu_max_w {
        let _ = write!(text, ", {w} W");
    }
    if let (Some(pl1), Some(pl2)) = (p.cpu_pl1_w, p.cpu_pl2_w) {
        let _ = write!(text, "; CPU {pl1}/{pl2} W");
    }
    if p.whisper {
        text += "; Whisper Mode";
    }
    text
}

/// A Custom fan speed as the window shows it: extra speed where the firmware adds it to Auto.
fn fan_pct_text(caps: &Capabilities, pct: u8) -> String {
    format!("{}{pct}%", if caps.fan_boost().is_some() { "+" } else { "" })
}

/// The HID keyboard whose colour zones fit the window's zone buttons, and their number.
fn zoned_light(lights: &[hid::Light]) -> Option<(usize, usize)> {
    lights.iter().map(hid::Light::color_zones).enumerate().find(|(_, zones)| (2..=KB_ZONES).contains(zones))
}

/// Lights that are HID devices of their own: their firmware controls answer too, but would write to
/// the same light or to nothing.
fn hide_wmi_twins(caps: &mut Capabilities, lights: &[hid::Light]) {
    for id in lights.iter().filter_map(hid::Light::kyd100_id) {
        match id {
            0x80 | 0x83 | 0x84 => caps.logo = false,
            0x20 | 0x22..=0x25 => caps.light_bars.clear(),
            0x21 => {
                caps.zones = 0;
                caps.kb_effects = false;
                caps.kb_zones_off = false;
            }
            _ => {}
        }
    }
}

/// The EC charge-window line, as read from the controller.
fn ec_charge_text(w: Option<ChargeWindow>) -> String {
    match w {
        Some(w) if w.on => format!("Charge window: charging stops at {}%, starts below {}%", w.upper, w.lower),
        _ => "Charge window: off".into(),
    }
}

/// The read-only adaptive-charging line of the System section.
fn adaptive_text(a: Option<AdaptiveCharging>) -> String {
    match a {
        None => "Adaptive charging: unknown".into(),
        Some(a) if !a.on => "Adaptive charging: off".into(),
        Some(a) if a.start.0 > 23 || a.stop.0 > 23 => "Adaptive charging: on, still learning when you charge".into(),
        Some(AdaptiveCharging { start: (h1, m1), stop: (h2, m2), .. }) => {
            format!("Adaptive charging: on, learned window {h1:02}:{m1:02} to {h2:02}:{m2:02}")
        }
    }
}

/// GPU modes the combo box offers, in its order: Automatic only where the firmware has it.
fn gpu_modes(caps: &Capabilities) -> Vec<GpuMode> {
    let mut modes = vec![GpuMode::Hybrid, GpuMode::Discrete];
    if caps.gpu_auto {
        modes.push(GpuMode::Auto);
    }
    modes
}

/// This laptop has a feature that needs Experimental to be changed (`Error::Experimental`):
/// one of the newer firmware features, or an HID light (`has_lights`).
fn has_experimental(caps: &Capabilities, has_lights: bool) -> bool {
    caps.op_transport.is_some()
        || caps.battery_limit
        || caps.logo
        || caps.gpu_auto
        || !caps.light_bars.is_empty()
        || caps.dust_defender
        || caps.kb_timeout_ec
        || caps.kb_experimental()
        || caps.fn_lock
        || caps.kb_plain_brightness
        || has_lights
}

/// First control id of the Lighting rows; light `i` uses `ID_LIGHT + 3*i` .. `+ 2`.
const ID_LIGHT: i32 = 300;
/// Most HID lights shown.
const MAX_LIGHTS: usize = 30;

/// The controls of one Lighting row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LightCtl {
    Effect,
    Color,
    PerKey,
}

/// Control id of `ctl` in the row of light `i`.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "at most MAX_LIGHTS rows")]
const fn light_id(i: usize, ctl: LightCtl) -> i32 {
    ID_LIGHT + 3 * i as i32 + ctl as i32
}

/// The light and control a Lighting-row id belongs to.
fn light_ctl(id: i32) -> Option<(usize, LightCtl)> {
    let offset = usize::try_from(id - ID_LIGHT).ok().filter(|&o| o < 3 * MAX_LIGHTS)?;
    let ctl = [LightCtl::Effect, LightCtl::Color, LightCtl::PerKey][offset % 3];
    Some((offset / 3, ctl))
}

/// Paint an owner-drawn colour button as a swatch of `color`, with its label in black or white,
/// whichever reads better.
unsafe fn paint_swatch(dis: &DRAWITEMSTRUCT, color: Rgb) {
    let disabled = dis.itemState.0 & ODS_DISABLED.0 != 0;
    let mut rc = dis.rcItem;
    let edge = if dis.itemState.0 & ODS_SELECTED.0 != 0 { EDGE_SUNKEN } else { EDGE_RAISED };
    let _ = DrawEdge(dis.hDC, &raw mut rc, edge, BF_RECT | BF_ADJUST);
    let fill = if disabled { GetSysColor(COLOR_BTNFACE) } else { color.colorref() };
    let brush = CreateSolidBrush(COLORREF(fill));
    FillRect(dis.hDC, &raw const rc, brush);
    let _ = DeleteObject(brush.into());
    // Perceived brightness (Rec. 601 weights, x1000); above ~55 % black text reads better.
    let luma = u32::from(color.r) * 299 + u32::from(color.g) * 587 + u32::from(color.b) * 114;
    let text_color = if disabled {
        GetSysColor(COLOR_GRAYTEXT)
    } else if luma > 140_000 {
        0
    } else {
        WHITE
    };
    SetTextColor(dis.hDC, COLORREF(text_color));
    SetBkMode(dis.hDC, TRANSPARENT);
    let mut text = [0u16; 32];
    let len = usize::try_from(GetWindowTextW(dis.hwndItem, &mut text)).unwrap_or(0);
    let mut text_rc = rc;
    DrawTextW(dis.hDC, &mut text[..len], &raw mut text_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    if dis.itemState.0 & ODS_FOCUS.0 != 0 {
        let _ = InflateRect(&raw mut rc, -2, -2);
        let _ = DrawFocusRect(dis.hDC, &raw const rc);
    }
}

/// Per-key window: class, control ids (key `led` = `ID_KEY + led`), and grid cell size. Acer's
/// tables list LEDs column by column, six rows each, bottom row first (Left Control, Left
/// Shift, Caps Lock, Tab, backtick, Escape), so LED n sits at column n / 6, row 5 - n % 6.
const PER_KEY_CLASS: PCWSTR = w!("RustyPredator.PerKey");
const ID_KEY: i32 = 1000;
const ID_FILL: i32 = 900;
const ID_APPLY: i32 = 901;
const KEY_W: i32 = 44;
const KEY_H: i32 = 32;
const KEY_GAP: i32 = 2;

/// Grid position (96-DPI x, y) of LED `led` in the per-key window.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap, reason = "fewer than 126 LEDs")]
const fn key_pos(led: usize) -> (i32, i32) {
    let col = (led / 6) as i32;
    let row = 5 - (led % 6) as i32;
    (8 + col * (KEY_W + KEY_GAP), 8 + row * (KEY_H + KEY_GAP))
}

/// Restart Windows in a few seconds (GPU mode changes need it).
fn restart_windows() -> std::io::Result<()> {
    hidden_command("shutdown.exe")
        .args(["/r", "/t", "5", "/c", "Rusty Predator: switching the GPU mode"])
        .spawn()
        .map(drop)
}

impl App {
    /// 96-DPI layout pixels -> device pixels.
    fn px(&self, v: i32) -> i32 {
        scale_px(v, self.scale)
    }

    /// Create a child control at a 96-DPI position, with the dialog font.
    #[allow(clippy::too_many_arguments, reason = "mirrors CreateWindowExW: class, text, style, rectangle, id")]
    unsafe fn child(&self, class: PCWSTR, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        self.child_of(self.hwnd, class, text, style, (self.column_x + x, y, w, h), id)
    }

    /// `child` in another parent window (the per-key window); `rect` is x, y, w, h.
    unsafe fn child_of(
        &self,
        parent: HWND,
        class: PCWSTR,
        text: &str,
        style: u32,
        (x, y, w, h): (i32, i32, i32, i32),
        id: i32,
    ) -> HWND {
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &wide(text),
            WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
            self.px(x),
            self.px(y),
            self.px(w),
            self.px(h),
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            None,
            None,
        )
        .unwrap_or_default();
        send(hwnd, WM_SETFONT, self.font.0 as usize, 0);
        hwnd
    }

    /// One-line static text (id -1 when it is never updated).
    unsafe fn label(&self, text: &str, x: i32, y: i32, w: i32, id: i32) -> HWND {
        self.child(w!("STATIC"), text, SS_CENTERIMAGE_ | SS_ENDELLIPSIS_, x, y, w, 24, id)
    }

    /// Horizontal slider over `min..=max`; page steps of 10 on wide ranges, else 1.
    #[allow(clippy::too_many_arguments, reason = "rectangle, id, range and tick style of one slider")]
    unsafe fn trackbar(&self, x: i32, y: i32, w: i32, id: i32, min: u8, max: u8, ticks: bool) -> HWND {
        let style = WS_TABSTOP.0 | if ticks { TBS_AUTOTICKS_ } else { TBS_NOTICKS_ };
        let h = self.child(w!("msctls_trackbar32"), "", style, x, y, w, 28, id);
        send(h, TBM_SETRANGE_, 1, (isize::from(max) << 16) | isize::from(min));
        send(h, TBM_SETTICFREQ_, 10, 0);
        send(h, TBM_SETPAGESIZE_, 0, if max > 20 { 10 } else { 1 });
        h
    }

    /// Drop-down list with `items` (the height includes the open list).
    unsafe fn combo(&self, x: i32, y: i32, w: i32, id: i32, items: &[&str]) -> HWND {
        let combo = self.child(w!("COMBOBOX"), "", CBS_DROPDOWNLIST_ | WS_TABSTOP.0 | WS_VSCROLL.0, x, y, w, 200, id);
        for item in items {
            let text = wide(item);
            send(combo, CB_ADDSTRING_, 0, text.as_ptr() as isize);
        }
        combo
    }

    /// Check box / radio button `id` is checked.
    unsafe fn is_checked(&self, id: i32) -> bool {
        send(item(self.hwnd, id), BM_GETCHECK_, 0, 0) == 1
    }

    unsafe fn set_checked(&self, id: i32, on: bool) {
        send(item(self.hwnd, id), BM_SETCHECK_, usize::from(on), 0);
    }

    /// Selected index of combo box `id` (negative when nothing is selected).
    unsafe fn combo_sel(&self, id: i32) -> isize {
        send(item(self.hwnd, id), CB_GETCURSEL_, 0, 0)
    }

    /// Select index `sel` of combo box `id` (`usize::MAX` clears the selection).
    unsafe fn set_combo_sel(&self, id: i32, sel: usize) {
        send(item(self.hwnd, id), CB_SETCURSEL_, sel, 0);
    }

    /// Show `msg` as a tray balloon when the window is hidden (no other feedback then).
    unsafe fn notify_if_hidden(&self, msg: &str) {
        if !IsWindowVisible(self.hwnd).as_bool() {
            self.tray(NIM_MODIFY, Some(msg));
        }
    }

    /// Create one control of a layout row at a 96-DPI position.
    unsafe fn make(&self, kind: Kind, x: i32, y: i32, w: i32, id: i32) -> HWND {
        let tab = WS_TABSTOP.0;
        let group = |first: bool| if first { WS_GROUP.0 } else { 0 };
        match kind {
            Kind::Label(text) => self.label(text, x, y, w, id),
            Kind::Check(text) => self.child(w!("BUTTON"), text, BS_AUTOCHECKBOX_ | tab, x, y, w, 24, id),
            Kind::Toggle(text, first) => {
                self.child(w!("BUTTON"), text, BS_AUTOCHECKBOX_ | BS_PUSHLIKE_ | tab | group(first), x, y, w, 28, id)
            }
            Kind::Radio(text, first) => {
                self.child(w!("BUTTON"), text, BS_AUTORADIOBUTTON_ | tab | group(first), x, y, w, 24, id)
            }
            Kind::Combo(items) => self.combo(x, y, w, id, items),
            Kind::Slider(min, max) => self.trackbar(x, y, w, id, min, max, true),
            Kind::Swatch(text) => self.child(w!("BUTTON"), text, BS_OWNERDRAW_ | tab, x, y, w, 30, id),
            Kind::Button(text) => self.child(w!("BUTTON"), text, tab, x, y, w, 24, id),
        }
    }

    /// Create one row of controls at `y`; returns the y below it, or `y` itself when nothing in
    /// the row is shown.
    unsafe fn row(&self, y: i32, ctls: &[Ctl]) -> i32 {
        let widths: Vec<(i32, bool)> = ctls.iter().map(|c| (c.w, c.show)).collect();
        let heights: Vec<(i32, bool)> = ctls.iter().map(|c| (c.kind.metrics().0, c.show)).collect();
        for (c, x) in ctls.iter().zip(pack_row(ROW_X, &widths)) {
            let h = self.make(c.kind, x, y + c.kind.metrics().1, c.w, c.id);
            if !c.show {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
        match row_height(&heights) {
            0 => y,
            h => y + h + GAP_Y,
        }
    }

    /// A group box titled `title` around `rows`, starting at `y`; returns the y below it. When no
    /// row has a shown control the group is left out (its hidden controls are still created).
    unsafe fn section(&self, title: &str, y: i32, rows: &[&[Ctl]]) -> i32 {
        if !rows.iter().any(|r| r.iter().any(|c| c.show)) {
            for r in rows {
                self.row(y, r);
            }
            return y;
        }
        let frame = self.child(w!("BUTTON"), title, BS_GROUPBOX_, GROUP_X, y, GROUP_W, GROUP_TOP, -1);
        let mut next = y + GROUP_TOP;
        for r in rows {
            next = self.row(next, r);
        }
        let bottom = next - GAP_Y + GROUP_BOTTOM;
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        let _ = SetWindowPos(frame, None, 0, 0, self.px(GROUP_W), self.px(bottom - y), flags);
        bottom + GAP_Y
    }

    /// Create every control, showing only what this laptop has, and size the window to fit: one column
    /// of groups, or two when one is taller than the screen.
    unsafe fn build(&mut self) {
        let ends = self.build_groups(usize::MAX);
        let (mut width, mut height) = (CLIENT_W, ends[ends.len() - 1]);
        if work_area(Some(self.hwnd)).is_some_and(|work| self.outer_size(width, height).1 > work.bottom - work.top) {
            while let Ok(old) = GetWindow(self.hwnd, GW_CHILD) {
                let _ = DestroyWindow(old);
            }
            let ends = self.build_groups(best_split(&ends[..ends.len() - 1]));
            (width, height) = (CLIENT_W + COLUMN, ends[ends.len() - 1]);
        }
        self.fit_window(width, height);
    }

    /// Create the group boxes, from number `split` on in a second column, and below them the status line
    /// and the report buttons. Returns where the first group starts, where each one ends and the height
    /// of it all.
    unsafe fn build_groups(&mut self, split: usize) -> Vec<i32> {
        let caps = self.ctl.caps.clone();
        let mut ends = vec![GAP_Y];
        let (mut y, mut lowest) = (GAP_Y, GAP_Y);
        for i in 0..GROUPS {
            if i == split {
                (y, self.column_x) = (GAP_Y, COLUMN);
            }
            y = match i {
                0 => self.build_monitoring(&caps, y),
                1 => self.build_fans(&caps, y),
                2 => self.build_performance(&caps, y),
                3 => self.build_keyboard(&caps, y),
                4 => self.build_lighting(&caps, y),
                _ => self.build_system(&caps, y),
            };
            ends.push(y);
            lowest = lowest.max(y);
        }
        self.column_x = 0;
        let send = crate::send::configured();
        let columns = if split < GROUPS { COLUMN } else { 0 };
        let status = |w| Ctl { kind: Kind::Label(""), id: ID_STATUS, w, show: true };
        let save = Ctl { kind: Kind::Button("Support report"), id: ID_DETECT, w: DETECT_W, show: true };
        let send_button = Ctl { kind: Kind::Button("Send report"), id: ID_SEND_REPORT, w: DETECT_W, show: send };
        let beside = if send { STATUS_W - DETECT_W - GAP_X } else { STATUS_W };
        let bottom = if send && columns == 0 {
            // Next to two buttons the status line would be too short.
            let next = self.row(lowest, &[status(ROW_END - ROW_X)]);
            let space = Ctl { kind: Kind::Label(""), id: -1, w: beside, show: true };
            self.row(next, &[space, save, send_button])
        } else {
            self.row(lowest, &[status(beside + columns), save, send_button])
        };
        // Below the last row, the same space as below a group's.
        ends.push(bottom - GAP_Y + GROUP_BOTTOM);
        ends
    }

    /// Size in pixels of the window around a client area of `width` x `height` (96-DPI pixels).
    unsafe fn outer_size(&self, width: i32, height: i32) -> (i32, i32) {
        let mut rc = RECT { left: 0, top: 0, right: self.px(width), bottom: self.px(height) };
        let _ = AdjustWindowRectEx(&raw mut rc, MAIN_STYLE, false, WINDOW_EX_STYLE(0));
        (rc.right - rc.left, rc.bottom - rc.top)
    }

    /// Resize the window so its client area is `width` x `height` (96-DPI pixels), and keep it on the
    /// screen: Windows chose its place before the size was known.
    unsafe fn fit_window(&self, width: i32, height: i32) {
        let (w, h) = self.outer_size(width, height);
        let mut at = RECT::default();
        let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
        let (mut x, mut y) = (0, 0);
        match work_area(Some(self.hwnd)) {
            Some(work) if GetWindowRect(self.hwnd, &raw mut at).is_ok() => {
                x = at.left.min(work.right - w).max(work.left);
                y = at.top.min(work.bottom - h).max(work.top);
            }
            _ => flags |= SWP_NOMOVE,
        }
        let _ = SetWindowPos(self.hwnd, None, x, y, w, h, flags);
    }

    /// One label per sensor that answers, three per row.
    unsafe fn build_monitoring(&mut self, caps: &Capabilities, y: i32) -> i32 {
        let texts: Vec<String> = Sensor::ALL.iter().map(|s| format_sensor(*s, None, None)).collect();
        let ctls: Vec<Ctl> = Sensor::ALL
            .iter()
            .enumerate()
            .map(|(i, s)| Ctl {
                kind: Kind::Label(&texts[i]),
                id: row_id(ID_SENSOR, i),
                w: 138,
                show: caps.sensors.contains(s),
            })
            .collect();
        let (shown, hidden): (Vec<Ctl>, Vec<Ctl>) = ctls.into_iter().partition(|c| c.show);
        let mut rows: Vec<&[Ctl]> = shown.chunks(3).collect();
        rows.push(&hidden);
        self.section("Monitoring", y, &rows)
    }

    /// Auto / Max / Custom and a speed slider per fan group, and CoolBoost.
    unsafe fn build_fans(&mut self, caps: &Capabilities, y: i32) -> i32 {
        let rows: Vec<Vec<Ctl>> = FanGroup::ALL
            .into_iter()
            .map(|g| {
                let base = fan_row(g);
                let show = caps.has_group(g);
                vec![
                    Ctl { kind: Kind::Label(g.label()), id: -1, w: 36, show },
                    Ctl { kind: Kind::Radio("Auto", true), id: ID_FAN_RADIO + base, w: 52, show },
                    Ctl { kind: Kind::Radio("Max", false), id: ID_FAN_RADIO + base + 1, w: 48, show },
                    Ctl { kind: Kind::Radio("Custom", false), id: ID_FAN_RADIO + base + 2, w: 64, show },
                    Ctl { kind: Kind::Slider(0, 100), id: ID_FAN_TRACK + base, w: 144, show },
                    Ctl { kind: Kind::Label(""), id: ID_FAN_PCT + base, w: 44, show },
                ]
            })
            .collect();
        let coolboost = [Ctl {
            kind: Kind::Check("CoolBoost (stronger Auto fan curve)"),
            id: ID_COOLBOOST,
            w: 300,
            show: caps.coolboost,
        }];
        let dust = [
            Ctl { kind: Kind::Button("Dust Defender"), id: ID_DUST_DEFENDER, w: 120, show: caps.dust_defender },
            Ctl { kind: Kind::Label(""), id: ID_DUST_STATUS, w: 260, show: caps.dust_defender },
        ];
        let has_note = caps.fan_slots != 0 && (caps.fan_boost().is_some() || caps.op_transport.is_some());
        let note = [Ctl { kind: Kind::Label(""), id: ID_FAN_NOTE, w: 420, show: has_note }];
        let mut all: Vec<&[Ctl]> = rows.iter().map(Vec::as_slice).collect();
        all.push(&note);
        all.push(&coolboost);
        all.push(&dust);
        self.section("Fans", y, &all)
    }

    /// The three modes, GPU overclock, LCD overdrive and GPU mode.
    unsafe fn build_performance(&mut self, caps: &Capabilities, y: i32) -> i32 {
        let turbo = caps.has_turbo();
        let oc_levels = GpuOc::ALL.map(GpuOc::label);
        let gpu_modes: Vec<&str> = gpu_modes(caps).iter().map(|m| m.label()).collect();
        let op_modes: Vec<&str> = caps.op_modes.iter().map(|m| m.label()).collect();
        let has_op = caps.op_transport.is_some();
        let firmware_mode = [
            Ctl { kind: Kind::Label("Firmware mode"), id: -1, w: 90, show: has_op },
            Ctl { kind: Kind::Combo(&op_modes), id: ID_OP_MODE, w: 140, show: has_op },
        ];
        let modes = [
            Ctl { kind: Kind::Toggle("Turbo", true), id: ID_TURBO, w: 56, show: turbo },
            Ctl { kind: Kind::Toggle("Balanced", false), id: ID_BALANCED, w: 66, show: caps.fan_slots != 0 },
            // Eco's CPU/GPU limits work on any machine; its fan part follows the detected fans.
            Ctl { kind: Kind::Toggle("Eco", false), id: ID_ECO, w: 48, show: true },
            Ctl { kind: Kind::Label("GPU OC"), id: -1, w: 44, show: caps.gpu_oc },
            Ctl { kind: Kind::Combo(&oc_levels), id: ID_GPU_OC, w: 76, show: caps.gpu_oc },
            Ctl { kind: Kind::Check("LCD overdrive"), id: ID_LCD, w: 100, show: caps.lcd_overdrive },
        ];
        let gpu_mode = [
            Ctl { kind: Kind::Label("GPU mode"), id: -1, w: 60, show: caps.gpu_mode },
            Ctl { kind: Kind::Combo(&gpu_modes), id: ID_GPU_MODE, w: 150, show: caps.gpu_mode },
            Ctl { kind: Kind::Label(""), id: ID_GPU_MODE_NOTE, w: 200, show: caps.gpu_mode },
        ];
        let ec_info = [Ctl { kind: Kind::Label(""), id: ID_EC_INFO, w: 420, show: self.ctl.ec_hid.is_some() }];
        self.section("Performance", y, &[&modes, &firmware_mode, &ec_info, &gpu_mode])
    }

    /// Lighting effect and its options, zone colors, Win key and backlight timeout.
    unsafe fn build_keyboard(&mut self, caps: &Capabilities, y: i32) -> i32 {
        let fx = caps.kb_effects;
        let plain = caps.kb_plain_brightness;
        let effects: Vec<&str> = caps.effects().iter().map(|e| e.label(caps.kb_layout)).collect();
        let directions = ["Left to right", "Right to left"];
        let timeouts: Vec<String> = self.timeouts().iter().map(|&t| kb_timeout_label(t)).collect();
        let timeouts: Vec<&str> = timeouts.iter().map(String::as_str).collect();
        let (win_key, timeout) = match &self.key_options {
            Some(k) => (caps.win_key || k.win_lock.is_some(), caps.kb_timeout || k.timeout_30s.is_some()),
            None => (caps.win_key, caps.kb_timeout),
        };
        let hid_zones = zoned_light(&self.lights).map_or(0, |(_, zones)| zones);
        let zone_names: Vec<String> = (1..=KB_ZONES).map(|z| format!("Zone {z}")).collect();
        let effect_row = [
            Ctl { kind: Kind::Label("Effect"), id: -1, w: 44, show: fx },
            Ctl { kind: Kind::Combo(&effects), id: ID_KB_EFFECT, w: 110, show: fx },
            Ctl { kind: Kind::Label("Direction"), id: -1, w: 58, show: fx },
            Ctl { kind: Kind::Combo(&directions), id: ID_KB_DIR, w: 130, show: fx },
        ];
        let slider_row = [
            Ctl { kind: Kind::Label("Brightness"), id: -1, w: 64, show: fx || plain },
            Ctl {
                kind: Kind::Slider(0, KB_MAX_BRIGHTNESS / KB_BRIGHTNESS_STEP),
                id: ID_KB_BRIGHT,
                w: 140,
                show: fx || plain,
            },
            Ctl { kind: Kind::Label("Speed"), id: -1, w: 38, show: fx },
            Ctl { kind: Kind::Slider(1, KB_MAX_SPEED), id: ID_KB_SPEED, w: 150, show: fx },
        ];
        let mut swatches: Vec<Ctl> = (0..KB_ZONES)
            .map(|z| Ctl {
                kind: Kind::Swatch(&zone_names[z]),
                id: row_id(ID_ZONE, z),
                w: 70,
                show: caps.has_zone(z) || z < hid_zones,
            })
            .collect();
        swatches.push(Ctl { kind: Kind::Swatch("Effect color"), id: ID_KB_COLOR, w: 116, show: fx });
        let keys_row = [
            Ctl { kind: Kind::Check("Win key"), id: ID_WIN_KEY, w: 70, show: win_key },
            Ctl { kind: Kind::Label("Backlight off when idle"), id: -1, w: 136, show: timeout },
            Ctl { kind: Kind::Combo(&timeouts), id: ID_KB_TIMEOUT, w: 90, show: timeout },
            Ctl { kind: Kind::Check("Fn lock"), id: ID_FN_LOCK, w: 70, show: caps.fn_lock },
        ];
        let logo_effects = LogoEffect::ALL.map(LogoEffect::label);
        let logo_row = [
            Ctl { kind: Kind::Label("Logo"), id: -1, w: 44, show: caps.logo },
            Ctl { kind: Kind::Combo(&logo_effects), id: ID_LOGO_EFFECT, w: 110, show: caps.logo },
            Ctl { kind: Kind::Swatch("Logo color"), id: ID_LOGO_COLOR, w: 116, show: caps.logo },
        ];
        self.section("Keyboard", y, &[&effect_row, &slider_row, &swatches, &keys_row, &logo_row])
    }

    /// The EC light bar, then one row per HID light: effect, colour and, for per-key keyboards, the
    /// per-key window.
    unsafe fn build_lighting(&mut self, caps: &Capabilities, y: i32) -> i32 {
        let bar = !caps.light_bars.is_empty();
        let bar_effects: Vec<&str> =
            LightBarEffect::offered(&caps.light_bars).into_iter().map(LightBarEffect::label).collect();
        let bar_row = vec![
            Ctl { kind: Kind::Label("Light bar"), id: -1, w: 140, show: bar },
            Ctl { kind: Kind::Combo(&bar_effects), id: ID_LIGHT_BAR_EFFECT, w: 110, show: bar },
            Ctl { kind: Kind::Swatch("Color"), id: ID_LIGHT_BAR_COLOR, w: 70, show: bar },
        ];
        let lights = self.lights.clone();
        let names: Vec<String> = lights.iter().map(hid::Light::name).collect();
        let effects: Vec<Vec<&str>> = lights.iter().map(hid::Light::effects).collect();
        let rows: Vec<Vec<Ctl>> = lights
            .iter()
            .enumerate()
            .map(|(i, light)| {
                vec![
                    Ctl { kind: Kind::Label(&names[i]), id: -1, w: 140, show: true },
                    Ctl { kind: Kind::Combo(&effects[i]), id: light_id(i, LightCtl::Effect), w: 110, show: true },
                    Ctl { kind: Kind::Swatch("Color"), id: light_id(i, LightCtl::Color), w: 70, show: true },
                    Ctl {
                        kind: Kind::Button("Per-key..."),
                        id: light_id(i, LightCtl::PerKey),
                        w: 90,
                        show: light.keys().is_some(),
                    },
                ]
            })
            .collect();
        // Shared by every HID light.
        let has_lights = !lights.is_empty();
        let look_row = vec![
            Ctl { kind: Kind::Label("Brightness"), id: -1, w: 64, show: has_lights },
            Ctl { kind: Kind::Slider(0, 100), id: ID_LIGHT_BRIGHT, w: 110, show: has_lights },
            Ctl { kind: Kind::Label("Speed"), id: -1, w: 40, show: has_lights },
            Ctl { kind: Kind::Slider(1, 9), id: ID_LIGHT_SPEED, w: 90, show: has_lights },
            Ctl { kind: Kind::Combo(&["Right to left", "Left to right"]), id: ID_LIGHT_DIR, w: 110, show: has_lights },
        ];
        let rows: Vec<&[Ctl]> =
            std::iter::once(&bar_row).chain(&rows).chain(std::iter::once(&look_row)).map(Vec::as_slice).collect();
        self.section("Lighting", y, &rows)
    }

    /// Boot animation and USB charging when off.
    unsafe fn build_system(&mut self, caps: &Capabilities, y: i32) -> i32 {
        let floors = USB_CHARGE_FLOORS.map(usb_charge_label);
        let floors = floors.each_ref().map(String::as_str);
        let row = [
            Ctl { kind: Kind::Check("Boot animation and sound"), id: ID_BOOT, w: 186, show: caps.boot_animation },
            Ctl { kind: Kind::Label("USB charging when off"), id: -1, w: 128, show: caps.usb_charge },
            Ctl { kind: Kind::Combo(&floors), id: ID_USB_CHARGE, w: 94, show: caps.usb_charge },
        ];
        let battery = [Ctl {
            kind: Kind::Check("Battery charge limit (stop at 80%)"),
            id: ID_BATTERY_LIMIT,
            w: 260,
            show: caps.battery_limit,
        }];
        let cycles = caps.battery_limit && self.ctl.battery_cycles.is_some();
        let battery_info = [Ctl { kind: Kind::Label(""), id: ID_BATTERY_INFO, w: 420, show: cycles }];
        let window_names: Vec<String> = std::iter::once("Off".to_string())
            .chain(CHARGE_WINDOWS.map(|(upper, lower)| format!("Stop at {upper}%, start at {lower}%")))
            .collect();
        let window_names: Vec<&str> = window_names.iter().map(String::as_str).collect();
        let settable = self.ctl.charge_window_settable();
        let charge_window = [
            Ctl { kind: Kind::Label("Charge window"), id: -1, w: 90, show: settable },
            Ctl { kind: Kind::Combo(&window_names), id: ID_CHARGE_WINDOW, w: 190, show: settable },
        ];
        let adaptive = [Ctl { kind: Kind::Label(""), id: ID_ADAPTIVE, w: 380, show: caps.adaptive_charging }];
        let ec_charge = [Ctl { kind: Kind::Label(""), id: ID_EC_CHARGE, w: 380, show: self.ctl.ec_charge.is_some() }];
        let experimental = [Ctl {
            kind: Kind::Check("Experimental features (untested on this model)"),
            id: ID_EXPERIMENTAL,
            w: 320,
            show: has_experimental(caps, !self.lights.is_empty() || self.key_options.is_some() || settable),
        }];
        // How well the app knows this laptop (`models`).
        let about = caps.model.describe(&firmware_ids().0);
        let model = [Ctl { kind: Kind::Label(&about), id: ID_MODEL, w: 420, show: true }];
        let rows: [&[Ctl]; 8] =
            [&row, &battery, &battery_info, &charge_window, &ec_charge, &adaptive, &experimental, &model];
        self.section("System", y, &rows)
    }

    /// Reflect controller state in the controls without triggering handlers.
    unsafe fn sync(&mut self) {
        self.syncing = true;
        let s = self.ctl.settings.clone();
        self.sync_fans();
        self.set_checked(ID_TURBO, s.turbo);
        self.set_checked(ID_ECO, s.eco);
        self.set_checked(ID_BALANCED, s.balanced);
        self.set_combo_sel(ID_GPU_OC, self.ctl.effective_gpu_oc() as usize);
        self.set_checked(ID_LCD, s.lcd_overdrive);
        self.set_checked(ID_COOLBOOST, s.coolboost);
        let usb = self.key_options.as_ref().map(|k| (k.win_lock, k.timeout_30s)).unwrap_or_default();
        self.set_checked(ID_WIN_KEY, usb.0.map_or(s.win_key, |locked| !locked));
        self.set_checked(ID_FN_LOCK, self.ctl.fn_lock == Some(true));
        self.set_checked(ID_BOOT, s.boot_animation);
        // A value the combo box does not offer shows as no selection.
        let idle = usb.1.map_or(s.kb_timeout, |on| if on { 30 } else { 0 });
        let timeout = self.timeouts().iter().position(|&t| t == idle).unwrap_or(usize::MAX);
        self.set_combo_sel(ID_KB_TIMEOUT, timeout);
        let floor = USB_CHARGE_FLOORS.iter().position(|&f| f == s.usb_charge).unwrap_or(usize::MAX);
        self.set_combo_sel(ID_USB_CHARGE, floor);
        let modes = gpu_modes(&self.ctl.caps);
        let gpu_mode = self.gpu_mode_next.and_then(|m| modes.iter().position(|x| *x == m)).unwrap_or(usize::MAX);
        self.set_combo_sel(ID_GPU_MODE, gpu_mode);
        // Firmware-kept state and the features that need Experimental.
        let experimental = s.experimental;
        self.set_checked(ID_EXPERIMENTAL, experimental);
        let caps = &self.ctl.caps;
        let op = self.ctl.op_mode.and_then(|m| caps.op_modes.iter().position(|x| *x == m)).unwrap_or(usize::MAX);
        self.set_combo_sel(ID_OP_MODE, op);
        self.set_checked(ID_BATTERY_LIMIT, self.ctl.battery_limit_on);
        self.set_combo_sel(ID_LOGO_EFFECT, s.logo_effect as usize);
        let bar = LightBarEffect::offered(&caps.light_bars).iter().position(|e| *e == s.light_bar_effect);
        self.set_combo_sel(ID_LIGHT_BAR_EFFECT, bar.unwrap_or(usize::MAX));
        self.sync_battery();
        let _ = SetWindowTextW(item(self.hwnd, ID_ADAPTIVE), &wide(&adaptive_text(self.ctl.adaptive)));
        let _ = SetWindowTextW(item(self.hwnd, ID_EC_INFO), &wide(&ec_oc_text(self.ctl.ec_oc)));
        let _ = SetWindowTextW(item(self.hwnd, ID_EC_CHARGE), &wide(&ec_charge_text(self.ctl.ec_charge)));
        if self.ctl.caps.kb_timeout_ec || usb.1.is_some() {
            let _ = EnableWindow(item(self.hwnd, ID_KB_TIMEOUT), experimental);
        }
        if usb.0.is_some() {
            let _ = EnableWindow(item(self.hwnd, ID_WIN_KEY), experimental);
        }
        let _ = EnableWindow(item(self.hwnd, ID_BATTERY_LIMIT), experimental && !self.ctl.battery_calibrating);
        for id in [
            ID_OP_MODE,
            ID_FN_LOCK,
            ID_CHARGE_WINDOW,
            ID_LOGO_EFFECT,
            ID_LOGO_COLOR,
            ID_LIGHT_BAR_EFFECT,
            ID_LIGHT_BAR_COLOR,
            ID_DUST_DEFENDER,
        ] {
            let _ = EnableWindow(item(self.hwnd, id), experimental);
        }
        let _ = InvalidateRect(Some(item(self.hwnd, ID_LIGHT_BAR_COLOR)), None, true);
        send(item(self.hwnd, ID_LIGHT_BRIGHT), TBM_SETPOS_, 1, s.light_brightness as isize);
        send(item(self.hwnd, ID_LIGHT_SPEED), TBM_SETPOS_, 1, s.light_speed as isize);
        self.set_combo_sel(ID_LIGHT_DIR, usize::from(!s.light_left));
        for id in [ID_LIGHT_BRIGHT, ID_LIGHT_SPEED, ID_LIGHT_DIR] {
            let _ = EnableWindow(item(self.hwnd, id), experimental);
        }
        for i in 0..self.light_state.len() {
            self.set_combo_sel(light_id(i, LightCtl::Effect), self.light_state[i].0.unwrap_or(usize::MAX));
            for ctl in [LightCtl::Effect, LightCtl::Color, LightCtl::PerKey] {
                let _ = EnableWindow(item(self.hwnd, light_id(i, ctl)), experimental);
            }
            let _ = InvalidateRect(Some(item(self.hwnd, light_id(i, LightCtl::Color))), None, true);
        }
        // The note is hidden on models without a GPU mode switch.
        let note = match self.gpu_mode_next {
            Some(next) if self.gpu_mode_changed && next != self.gpu_mode_running => {
                format!("Restart to switch to {}", next.label())
            }
            _ => format!("Running: {}", self.gpu_mode_running.label()),
        };
        let _ = SetWindowTextW(item(self.hwnd, ID_GPU_MODE_NOTE), &wide(&note));
        let effect = self.ctl.caps.effects().iter().position(|e| *e == s.kb.effect).unwrap_or(usize::MAX);
        self.set_combo_sel(ID_KB_EFFECT, effect);
        // Directions are 1-based.
        self.set_combo_sel(ID_KB_DIR, s.kb.direction as usize - 1);
        self.sync_keyboard(&s);
        for id in (ID_ZONE..row_id(ID_ZONE, KB_ZONES)).chain([ID_KB_COLOR, ID_LOGO_COLOR]) {
            let _ = InvalidateRect(Some(item(self.hwnd, id)), None, true);
        }
        self.show_mode_on_key();
        self.syncing = false;
    }

    /// `sync` for the keyboard's sliders, and which of its controls can be used.
    unsafe fn sync_keyboard(&self, s: &settings::Settings) {
        let experimental = s.experimental;
        // The brightness slider counts steps of KB_BRIGHTNESS_STEP (rounded to the nearest).
        let plain = self.ctl.caps.kb_plain_brightness;
        let brightness = if plain { self.ctl.kb_plain_brightness.unwrap_or(0) } else { s.kb.brightness };
        let brightness_step = (brightness.min(KB_MAX_BRIGHTNESS) + KB_BRIGHTNESS_STEP / 2) / KB_BRIGHTNESS_STEP;
        send(item(self.hwnd, ID_KB_BRIGHT), TBM_SETPOS_, 1, brightness_step as isize);
        send(item(self.hwnd, ID_KB_SPEED), TBM_SETPOS_, 1, s.kb.speed.max(1) as isize);
        if self.ctl.caps.kb_effects {
            let (effect, layout) = (s.kb.effect, self.ctl.caps.kb_layout);
            let unlocked = experimental || !self.ctl.caps.kb_experimental();
            let _ = EnableWindow(item(self.hwnd, ID_KB_EFFECT), unlocked);
            let _ = EnableWindow(item(self.hwnd, ID_KB_BRIGHT), unlocked);
            let _ = EnableWindow(item(self.hwnd, ID_KB_DIR), unlocked && effect.uses_direction(layout));
            let _ = EnableWindow(item(self.hwnd, ID_KB_SPEED), unlocked && effect != KbEffect::Static);
            let _ = EnableWindow(item(self.hwnd, ID_KB_COLOR), unlocked && effect.uses_color(layout));
            for z in 0..KB_ZONES {
                let _ = EnableWindow(item(self.hwnd, row_id(ID_ZONE, z)), unlocked && effect == KbEffect::Static);
            }
        }
        if plain {
            let _ = EnableWindow(item(self.hwnd, ID_KB_BRIGHT), experimental);
        }
        if zoned_light(&self.lights).is_some() {
            for z in 0..KB_ZONES {
                let _ = EnableWindow(item(self.hwnd, row_id(ID_ZONE, z)), experimental);
            }
        }
    }

    /// `sync` for the Fans group, and the timer behind it.
    unsafe fn sync_fans(&self) {
        for g in FanGroup::ALL {
            let base = fan_row(g);
            let mode = self.ctl.effective_fan_mode(g);
            for (i, m) in (0..).zip(FAN_MODES) {
                self.set_checked(ID_FAN_RADIO + base + i, m == mode);
            }
            // The slider shows the user's own speed, also while a curve drives the fans.
            let pct = self.ctl.settings.fan_pct[g.index()];
            send(item(self.hwnd, ID_FAN_TRACK + base), TBM_SETPOS_, 1, pct as isize);
            let _ = SetWindowTextW(item(self.hwnd, ID_FAN_PCT + base), &wide(&fan_pct_text(&self.ctl.caps, pct)));
            for id in [ID_FAN_RADIO, ID_FAN_RADIO + 1, ID_FAN_RADIO + 2, ID_FAN_TRACK] {
                let _ = EnableWindow(item(self.hwnd, id + base), !self.ctl.fans_locked());
            }
        }
        let note = match self.ctl.op_mode {
            Some(m) if self.ctl.fans_locked() => format!("The firmware mode {} keeps the fans on Auto.", m.label()),
            _ if self.ctl.caps.fan_boost().is_some() => {
                "Custom and the fan curves add speed to Auto: 0% is Auto, 100% is full speed.".into()
            }
            _ => String::new(),
        };
        let _ = SetWindowTextW(item(self.hwnd, ID_FAN_NOTE), &wide(&note));
        // The fan timer runs only while a curve or a Custom speed needs it.
        if self.ctl.needs_fan_tick() {
            SetTimer(Some(self.hwnd), TIMER_CURVE, CURVE_PERIOD_MS, None);
        } else {
            let _ = KillTimer(Some(self.hwnd), TIMER_CURVE);
        }
    }

    /// `sync` for the charge window and the battery line.
    unsafe fn sync_battery(&self) {
        let window = match self.ctl.ec_charge {
            Some(w) if w.on => {
                CHARGE_WINDOWS.iter().position(|&c| c == (w.upper, w.lower)).map_or(usize::MAX, |i| i + 1)
            }
            _ => 0,
        };
        self.set_combo_sel(ID_CHARGE_WINDOW, window);
        let cycles = self.ctl.battery_cycles.map_or(String::new(), |n| format!("Battery: {n} charge cycles"));
        let running = if self.ctl.battery_calibrating { ", calibration running" } else { "" };
        let _ = SetWindowTextW(item(self.hwnd, ID_BATTERY_INFO), &wide(&(cycles + running)));
    }

    /// The backlight timeouts offered: a USB keyboard has only its own 30 s.
    fn timeouts(&self) -> &'static [u8] {
        if self.key_options.as_ref().is_some_and(|k| k.timeout_30s.is_some()) {
            &[0, 30]
        } else {
            self.ctl.caps.kb_timeouts()
        }
    }

    /// The effect chosen for light `i`, if it was set in this app.
    fn light_choice(&self, i: usize) -> Option<&LightChoice> {
        let key = self.lights.get(i)?.key();
        self.ctl.settings.lights.iter().find(|l| l.key == key)
    }

    /// The mode key with a light of its own shows the operating mode's colour. Acer's app does this
    /// after a change; left alone once the user has given that light an effect.
    fn show_mode_on_key(&mut self) {
        let mode = self.ctl.op_mode;
        if self.ctl.caps.op_transport != Some(OpTransport::EcHid)
            || !self.ctl.settings.experimental
            || mode == self.mode_shown
        {
            return;
        }
        self.mode_shown = mode;
        let light = (0..self.lights.len()).find(|&i| self.lights[i].kyd100_id() == Some(hid::kyd100::MODE_KEY));
        if let (Some(i), Some(mode)) = (light, mode) {
            if self.light_choice(i).is_none() {
                if let Err(e) = self.lights[i].show_mode(mode) {
                    crate::log::line(&format!("mode key light: {e}"));
                }
            }
        }
    }

    /// Send the HID lights set in this app again: the devices forget them when they lose power.
    fn restore_lights(&self) -> Result<(), Error> {
        let s = &self.ctl.settings;
        if !s.experimental {
            return Ok(());
        }
        let look = self.look();
        let zoned = zoned_light(&self.lights).filter(|_| s.restore_light_zones);
        let mut result = Ok(());
        for (i, light) in self.lights.iter().enumerate() {
            let sent = if light.keys().is_some() && s.restore_per_key && !s.per_key.is_empty() {
                light.apply_keys(&s.per_key, look)
            } else if let Some((_, zones)) = zoned.filter(|(zi, _)| *zi == i) {
                light.apply_zones(&s.zones[..zones], look)
            } else if let Some(choice) = self.light_choice(i) {
                match light.effect_values().iter().position(|v| *v == choice.effect) {
                    Some(index) => light.apply(index, choice.color, look),
                    None => Ok(()),
                }
            } else {
                Ok(())
            };
            result = result.and(sent);
        }
        result
    }

    /// Show `text` in the status line; it goes into the log too (every action and its result).
    unsafe fn set_status(&self, text: &str) {
        crate::log::line(text);
        let _ = SetWindowTextW(item(self.hwnd, ID_STATUS), &wide(text));
    }

    /// Common tail of every user action: report, persist, refresh the controls.
    unsafe fn done(&mut self, r: Result<(), Error>, ok_msg: &str) {
        match r {
            Ok(()) => {
                self.has_saved_settings = true;
                let msg = match settings::save(&self.ctl.settings) {
                    Ok(()) => ok_msg.to_string(),
                    Err(e) => format!("{ok_msg} (settings not saved: {e})"),
                };
                self.set_status(&msg);
            }
            Err(e) => self.set_status(&e.to_string()),
        }
        self.sync();
    }

    /// Re-read the sensors and update the labels whose text changed.
    unsafe fn refresh_sensors(&mut self) {
        for (s, v) in self.ctl.read_sensors() {
            let Some(i) = Sensor::ALL.iter().position(|x| *x == s) else { continue };
            let text = format_sensor(s, v, self.ctl.read_fan_duty(s));
            if self.sensor_text[i] != text {
                let _ = SetWindowTextW(item(self.hwnd, row_id(ID_SENSOR, i)), &wide(&text));
                self.sensor_text[i] = text;
            }
        }
        if self.ctl.caps.dust_defender {
            let text = if self.ctl.dust_defender_running() { "Running: the fans stop by themselves" } else { "" };
            let _ = SetWindowTextW(item(self.hwnd, ID_DUST_STATUS), &wide(text));
        }
    }

    /// Show the window in front and start sensor polling.
    unsafe fn show(&mut self) {
        let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
        self.bring_to_front();
        self.refresh_sensors();
        SetTimer(Some(self.hwnd), TIMER_SENSORS, SENSOR_PERIOD_MS, None);
    }

    /// Windows only lets the foreground thread hand out focus; borrow its input queue briefly.
    unsafe fn bring_to_front(&self) {
        let fg = GetForegroundWindow();
        let me = GetCurrentThreadId();
        let other = if fg.is_invalid() { 0 } else { GetWindowThreadProcessId(fg, None) };
        let attached = other != 0 && other != me && AttachThreadInput(me, other, true).as_bool();
        let _ = BringWindowToTop(self.hwnd);
        let _ = SetForegroundWindow(self.hwnd);
        if attached {
            let _ = AttachThreadInput(me, other, false);
        }
        if GetForegroundWindow() != self.hwnd {
            SwitchToThisWindow(self.hwnd, true);
        }
    }

    /// Follow the Turbo button, per the setting: by its event in Launch Manager mode, or by
    /// polling when the firmware refuses that mode. Also run after sleep, in case the firmware
    /// cleared the mode.
    unsafe fn watch_turbo_button(&self) {
        let want = self.ctl.caps.turbo_button() && self.ctl.settings.turbo_button;
        // Also sent when not wanted: clears a mode left on by a crash.
        let events = self.ctl.set_turbo_events(want).is_ok() && want;
        if want && !events && self.ctl.caps.turbo_flag {
            SetTimer(Some(self.hwnd), TIMER_TURBO_BUTTON, TURBO_BUTTON_PERIOD_MS, None);
        } else {
            let _ = KillTimer(Some(self.hwnd), TIMER_TURBO_BUTTON);
        }
    }

    /// The Turbo button's event (`pressed`), or a comparison of the firmware's Turbo flag.
    unsafe fn on_turbo_button(&mut self, pressed: bool) {
        let r = if pressed { self.ctl.turbo_key() } else { self.ctl.poll_turbo_button() };
        let msg = match &r {
            Ok(TurboButton::Unchanged) => return,
            Ok(TurboButton::On) => "Turbo on (button)".to_string(),
            Ok(TurboButton::Off) => "Turbo off (button)".to_string(),
            Ok(TurboButton::RefusedOnBattery) => Error::NeedsAc.to_string(),
            // Transient WMI trouble: show it in the status line, keep polling.
            Err(e) => {
                self.set_status(&format!("Turbo button: {e}"));
                return;
            }
        };
        self.notify_if_hidden(&msg);
        self.done(Ok(()), &msg);
    }

    /// PredatorSense button: bring the window up, or hide it if it is already in front.
    unsafe fn toggle_window_from_button(&mut self) {
        let visible = IsWindowVisible(self.hwnd).as_bool();
        let iconic = IsIconic(self.hwnd).as_bool();
        let fg = GetForegroundWindow();
        let front = visible && !iconic && fg == self.hwnd;
        crate::log::debug(&format!(
            "predator_key: visible={visible} iconic={iconic} foreground={:?} ours={:?} -> {}",
            fg.0,
            self.hwnd.0,
            if front { "hide" } else { "show" }
        ));
        if front {
            self.hide();
        } else {
            self.show();
        }
    }

    /// The mode key: the next operating mode. One press may arrive in two ways.
    unsafe fn on_mode_key(&mut self) {
        let echo = std::time::Duration::from_millis(KEY_ECHO_MS);
        if self.ctl.caps.op_transport.is_none() || self.mode_key_at.is_some_and(|t| t.elapsed() < echo) {
            return;
        }
        self.mode_key_at = Some(std::time::Instant::now());
        let r = self.ctl.mode_key();
        // Switching may take longer than the echo needs to arrive.
        self.mode_key_at = Some(std::time::Instant::now());
        let msg = match &r {
            Ok(m) => format!("Firmware mode: {} (mode key)", m.label()),
            Err(e) => e.to_string(),
        };
        self.notify_if_hidden(&msg);
        self.done(r.map(drop), &msg);
    }

    /// Ask for the keyboard's and the hotkey device's input, also while in the background.
    unsafe fn register_keys(&self) {
        // Keyboard raw input (also when in the background) for the PredatorSense button.
        // HID usage page 1 (generic desktop), usage 6 (keyboard).
        let kbd = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: self.hwnd };
        if RegisterRawInputDevices(&[kbd], size_u32::<RAWINPUTDEVICE>()).is_err() {
            self.set_status("PredatorSense button unavailable (raw input registration failed)");
        }
        // On its own, so that a failure doesn't take the keyboard with it.
        let hotkeys = RAWINPUTDEVICE { usUsagePage: HOTKEY_USAGE_PAGE, usUsage: 0x01, ..kbd };
        if let Err(e) = RegisterRawInputDevices(&[hotkeys], size_u32::<RAWINPUTDEVICE>()) {
            crate::log::line(&format!("hotkey device registration failed: {e}"));
        }
    }

    /// The GPU mode for the next start, as far as it can be told.
    fn read_gpu_mode(&mut self) {
        if self.ctl.caps.gpu_mode {
            let pending = pending_gpu_mode();
            // Without a list of modes the firmware's value can't be trusted: it reads Discrete after
            // every start on the PT515-51.
            let setting = if self.ctl.caps.gpu_modes_listed { self.ctl.gpu_mode_setting() } else { None };
            self.gpu_mode_next = Some(next_gpu_mode(self.gpu_mode_running, pending, setting));
            self.gpu_mode_changed = pending.is_some();
        }
    }

    /// The PredatorSense key was pressed.
    unsafe fn on_sense_key(&mut self) {
        let echo = std::time::Duration::from_millis(KEY_ECHO_MS);
        if self.predator_key_pressed_at.is_some_and(|t| t.elapsed() < echo) {
            return;
        }
        self.predator_key_pressed_at = Some(std::time::Instant::now());
        self.toggle_window_from_button();
    }

    /// `WM_INPUT`: react to the key-down of the PredatorSense button and the mode key, as keyboard
    /// keys or as reports of the hotkey device (`HOTKEY_USAGE_PAGE`).
    unsafe fn on_raw_input(&mut self, lp: LPARAM) {
        let mut ri = RAWINPUT::default();
        let mut size = size_u32::<RAWINPUT>();
        let header_size = size_u32::<RAWINPUTHEADER>();
        let n = GetRawInputData(
            HRAWINPUT(lp.0 as *mut _),
            RID_INPUT,
            Some((&raw mut ri).cast()),
            &raw mut size,
            header_size,
        );
        if n != u32::MAX && ri.header.dwType == RIM_TYPEHID.0 {
            // The reports follow the two counters; what doesn't fit into RAWINPUT was refused above.
            let start = (&raw const ri.data.hid.bRawData).cast::<u8>();
            let room = (&raw const ri).cast::<u8>().add(size_of::<RAWINPUT>()).offset_from_unsigned(start);
            let report = std::slice::from_raw_parts(start, room.min(ri.data.hid.dwSizeHid as usize));
            crate::log::debug(&format!("hotkey report {report:02X?}"));
            match decode_hid_key(report) {
                Some(HidKey::Mode) => self.on_mode_key(),
                Some(HidKey::Sense) => self.on_sense_key(),
                None => {}
            }
            return;
        }
        if n == u32::MAX || ri.header.dwType != RIM_TYPEKEYBOARD.0 {
            return;
        }
        let k = ri.data.keyboard;
        // Log anything that looks like the button (original or remapped codes, see is_predator_key).
        let maybe_button = matches!(k.VKey, VK_PREDATOR_KEY | VK_LAUNCH_APP1)
            || matches!(k.MakeCode, SCAN_PREDATOR_KEY | SCAN_LAUNCH_APP1);
        if crate::log::verbose() && maybe_button {
            let line = format!(
                "raw input: make={:#04x} flags={:#x} vkey={:#04x} message={:#x} device={:?} held={}",
                k.MakeCode, k.Flags, k.VKey, k.Message, ri.header.hDevice.0, self.predator_key_held
            );
            crate::log::debug(&line);
        }
        let (e0, down) = (u32::from(k.Flags) & RI_KEY_E0 != 0, u32::from(k.Flags) & RI_KEY_BREAK == 0);
        if e0 && down && k.MakeCode == SCAN_MODE_KEY {
            self.on_mode_key();
            return;
        }
        if !is_predator_key(k.MakeCode, e0, k.VKey) {
            return;
        }
        if down && !self.predator_key_held {
            self.on_sense_key();
        }
        self.predator_key_held = down;
    }

    /// Hide to the tray and stop sensor polling.
    unsafe fn hide(&mut self) {
        let _ = KillTimer(Some(self.hwnd), TIMER_SENSORS);
        let _ = ShowWindow(self.hwnd, SW_HIDE);
    }

    /// Add, update or remove the tray icon (`msg`), optionally with a balloon message.
    unsafe fn tray(&self, msg: NOTIFY_ICON_MESSAGE, balloon: Option<&str>) {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_u32::<NOTIFYICONDATAW>(),
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.icon_small,
            ..Default::default()
        };
        let tip: Vec<u16> = TITLE.encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        if let Some(text) = balloon {
            nid.uFlags |= NIF_INFO;
            // szInfo holds 256 units including the terminating zero.
            let info: Vec<u16> = text.encode_utf16().take(255).collect();
            nid.szInfo[..info.len()].copy_from_slice(&info);
            nid.szInfoTitle[..tip.len()].copy_from_slice(&tip);
            nid.dwInfoFlags = NIIF_NONE | NIIF_NOSOUND;
        }
        let _ = Shell_NotifyIconW(msg, &raw const nid);
    }

    /// Right-click menu of the tray icon; the choice arrives as `WM_COMMAND` with an IDM_* id.
    unsafe fn tray_menu(&mut self) {
        let Ok(menu) = CreatePopupMenu() else { return };
        let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
        let s = &self.ctl.settings;
        let _ = AppendMenuW(menu, MF_STRING, IDM_SHOW, w!("Show"));
        // Same rules as the window's buttons: only what this laptop can do.
        if self.ctl.caps.has_turbo() {
            let _ = AppendMenuW(menu, MF_STRING | check(s.turbo), IDM_TURBO, w!("Turbo"));
        }
        if self.ctl.caps.fan_slots != 0 {
            let _ = AppendMenuW(menu, MF_STRING | check(s.balanced), IDM_BALANCED, w!("Balanced"));
        }
        let _ = AppendMenuW(menu, MF_STRING | check(s.eco), IDM_ECO, w!("Eco"));
        if self.ctl.caps.turbo_button() {
            let _ = AppendMenuW(menu, MF_STRING | check(s.turbo_button), IDM_TURBO_BUTTON, w!("Watch Turbo button"));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, IDM_DETECT, w!("Support report"));
        if crate::send::configured() {
            let _ = AppendMenuW(menu, MF_STRING, IDM_SEND_REPORT, w!("Send report..."));
        }
        let _ = AppendMenuW(menu, MF_STRING, IDM_EXIT, w!("Exit"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&raw mut pt);
        // Required so the menu closes when clicking elsewhere.
        let _ = SetForegroundWindow(self.hwnd);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, None, self.hwnd, None);
        let _ = DestroyMenu(menu);
    }

    /// Eco from the button or the tray menu.
    unsafe fn toggle_eco(&mut self) {
        let r = self.ctl.toggle_eco();
        let msg = match &r {
            Ok((on, note)) => {
                let base = if *on {
                    let gpu = match self.ctl.settings.eco_gpu_mhz {
                        0 => "GPU at Normal".to_string(),
                        mhz => format!("GPU capped at {mhz} MHz"),
                    };
                    format!(
                        "Eco on: CPU boost off, {gpu}, fans off below {} °C. {}",
                        self.ctl.settings.eco_curve.start(),
                        self.ctl.curve_status()
                    )
                } else {
                    "Eco off".to_string()
                };
                match note {
                    Some(n) => format!("{base} ({n})"),
                    None => base,
                }
            }
            Err(e) => e.to_string(),
        };
        self.notify_if_hidden(&msg);
        self.done(r.map(drop), &msg);
    }

    /// GPU mode (MUX) from the combo box: confirm, write, optionally restart.
    unsafe fn change_gpu_mode(&mut self) {
        let modes = gpu_modes(&self.ctl.caps);
        let Some(&m) = usize::try_from(self.combo_sel(ID_GPU_MODE)).ok().and_then(|i| modes.get(i)) else { return };
        if Some(m) == self.gpu_mode_next {
            return;
        }
        let detail = match m {
            GpuMode::Hybrid => {
                "The integrated GPU drives the screen and the NVIDIA GPU works on demand: \
                 longer battery life, slightly lower game performance."
            }
            GpuMode::Discrete => {
                "The NVIDIA GPU drives the screen directly: best game performance, shorter battery life."
            }
            GpuMode::Auto => "The firmware chooses between the two GPUs.",
        };
        let text = format!(
            "Switch the GPU mode to {}?\n\n{detail}\n\nThe change takes effect after a restart.\n\n\
             Yes: switch and restart now (save your work first)\n\
             No: switch, restart later\n\
             Cancel: keep the current mode",
            m.label()
        );
        let answer =
            MessageBoxW(Some(self.hwnd), &wide(&text), &wide(TITLE), MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2);
        if answer != IDYES && answer != IDNO {
            self.sync();
            return;
        }
        let r = self.ctl.set_gpu_mode(m);
        if r.is_ok() {
            self.gpu_mode_next = Some(m);
            self.gpu_mode_changed = true;
            // So the box still shows the switch if the app is restarted before Windows is.
            if let Err(e) = remember_pending_gpu_mode(m as u8) {
                crate::log::debug(&format!("could not remember the GPU mode switch: {e}"));
            }
        }
        let msg = match (&r, answer == IDYES) {
            (Ok(()), true) => match restart_windows() {
                Ok(()) => format!("GPU mode {}: restarting in 5 seconds", m.label()),
                Err(e) => format!("GPU mode {} set; restart failed ({e}), restart manually", m.label()),
            },
            (Ok(()), false) => format!("GPU mode {} after the next restart", m.label()),
            (Err(_), _) => String::new(),
        };
        self.done(r, &msg);
    }

    /// Balanced from the button or the tray menu.
    unsafe fn toggle_balanced(&mut self) {
        let r = self.ctl.toggle_balanced();
        let msg = match &r {
            Ok(true) => format!(
                "Balanced on: full performance, fans off below {} °C. {}",
                self.ctl.settings.balanced_curve.start(),
                self.ctl.curve_status()
            ),
            Ok(false) => "Balanced off".to_string(),
            Err(e) => e.to_string(),
        };
        self.notify_if_hidden(&msg);
        self.done(r.map(drop), &msg);
    }

    /// `TIMER_CURVE`: one fan-curve step; the status line follows the curve.
    unsafe fn on_curve_timer(&mut self) {
        match self.ctl.curve_tick() {
            Ok(Some(note)) => {
                self.set_status(&note);
                self.sync();
            }
            Ok(None) => {}
            Err(e) => self.set_status(&format!("Fan curve: {e}")),
        }
    }

    /// Read-only: write the support report (`status_report::support_report`: the feature sweep,
    /// Windows version, settings and log) next to the settings file, open Explorer on it and say
    /// to send it. Uses its own short-lived WMI connection; writes nothing to the firmware.
    unsafe fn detect_features(&mut self) {
        crate::log::line("support report requested");
        match save_support_report(self.ctl.ec_hid.as_ref()) {
            Ok(()) => {
                let msg = "Support report saved: add what doesn't work, then send the file";
                self.notify_if_hidden(msg);
                self.set_status(msg);
            }
            Err(e) => self.set_status(&format!("Support report failed: {e}")),
        }
    }

    /// Open the Send report window with a fresh report. Nothing is sent before the user clicks Send there.
    unsafe fn send_report(&mut self) {
        // Collecting it takes a second or two.
        self.set_status("Preparing the report...");
        let _ = UpdateWindow(item(self.hwnd, ID_STATUS));
        crate::send_window::open(&status_report::support_report(self.ctl.ec_hid.as_ref()), Some(self.hwnd));
        self.set_status("The report is in its own window. Nothing is sent before you click Send there.");
    }

    /// Turbo from the window's button or the tray menu.
    unsafe fn toggle_turbo(&mut self) {
        let r = self.ctl.toggle_turbo();
        let msg = match &r {
            Ok(true) => "Turbo on".to_string(),
            Ok(false) => "Turbo off".to_string(),
            Err(e) => e.to_string(),
        };
        self.done(r.map(drop), &msg);
    }

    /// The color dialog, starting at `initial`; `None` when cancelled.
    unsafe fn pick_color(&mut self, initial: Rgb) -> Option<Rgb> {
        let mut cc = CHOOSECOLORW {
            lStructSize: size_u32::<CHOOSECOLORW>(),
            hwndOwner: self.hwnd,
            rgbResult: COLORREF(initial.colorref()),
            lpCustColors: self.custom_colors.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN,
            ..Default::default()
        };
        ChooseColorW(&raw mut cc).as_bool().then(|| Rgb::from_colorref(cc.rgbResult.0))
    }

    /// `WM_COMMAND` from a control: dispatch on the control id and notification code.
    unsafe fn on_command(&mut self, id: i32, code: u32) {
        if self.syncing {
            return;
        }
        if let Some((g, m)) = fan_radio(id).filter(|_| code == BN_CLICKED_) {
            if self.ctl.effective_fan_mode(g) != m
                || (self.ctl.guard != FanGuard::Off && self.ctl.settings.fan_mode[g.index()] != m)
            {
                let r = self.ctl.set_fan_mode(g, m);
                self.done(r, &format!("{} fans: {}", g.label(), m.as_str()));
            }
            return;
        }
        if let Some(z) = row_index(id, ID_ZONE, KB_ZONES).filter(|_| code == BN_CLICKED_) {
            if let Some(c) = self.pick_color(self.ctl.settings.zones[z]) {
                let r = match zoned_light(&self.lights) {
                    Some((i, zones)) => self.set_light_zone(i, zones, z, c),
                    None => self.ctl.set_zone_color(z, c),
                };
                self.done(r, &format!("Zone {}: {}", z + 1, c.to_hex()));
            }
            return;
        }
        match id {
            ID_TURBO if code == BN_CLICKED_ => self.toggle_turbo(),
            ID_ECO if code == BN_CLICKED_ => self.toggle_eco(),
            ID_BALANCED if code == BN_CLICKED_ => self.toggle_balanced(),
            ID_GPU_OC if code == CBN_SELCHANGE_ => {
                if let Some(level) = u8::try_from(self.combo_sel(ID_GPU_OC)).ok().and_then(GpuOc::from_u8) {
                    let r = self.ctl.set_gpu_oc(level);
                    self.done(r, &format!("GPU overclock: {}", level.label()));
                }
            }
            ID_GPU_MODE if code == CBN_SELCHANGE_ => self.change_gpu_mode(),
            ID_COOLBOOST if code == BN_CLICKED_ => {
                let on = self.is_checked(ID_COOLBOOST);
                let r = self.ctl.set_coolboost(on);
                self.done(r, if on { "CoolBoost on: stronger Auto fan curve" } else { "CoolBoost off" });
            }
            ID_LCD if code == BN_CLICKED_ => {
                let on = self.is_checked(ID_LCD);
                let r = self.ctl.set_lcd_overdrive(on);
                self.done(r, if on { "LCD overdrive on" } else { "LCD overdrive off" });
            }
            ID_WIN_KEY if code == BN_CLICKED_ => {
                let on = self.is_checked(ID_WIN_KEY);
                let r = match self.key_options.as_mut().filter(|k| k.win_lock.is_some()) {
                    Some(k) => self.ctl.require_experimental("The Win key lock").and_then(|()| k.set_win_lock(!on)),
                    None => self.ctl.set_win_key(on),
                };
                self.done(r, if on { "Win key on" } else { "Win key locked (Windows and Menu keys off)" });
            }
            ID_DETECT if code == BN_CLICKED_ => self.detect_features(),
            ID_SEND_REPORT if code == BN_CLICKED_ => self.send_report(),
            ID_BOOT if code == BN_CLICKED_ => {
                let on = self.is_checked(ID_BOOT);
                let r = self.ctl.set_boot_animation(on);
                self.done(r, if on { "Boot animation and sound on" } else { "Boot animation and sound off" });
            }
            ID_USB_CHARGE if code == CBN_SELCHANGE_ => {
                let sel = self.combo_sel(ID_USB_CHARGE);
                if let Some(&floor) = usize::try_from(sel).ok().and_then(|i| USB_CHARGE_FLOORS.get(i)) {
                    let r = self.ctl.set_usb_charge(floor);
                    let msg = if floor == 0 {
                        "USB ports off while the laptop is off".to_string()
                    } else {
                        format!("USB ports powered while off, until the battery is at {floor}%")
                    };
                    self.done(r, &msg);
                }
            }
            ID_KB_TIMEOUT if code == CBN_SELCHANGE_ => {
                let sel = self.combo_sel(ID_KB_TIMEOUT);
                if let Some(&secs) = usize::try_from(sel).ok().and_then(|i| self.timeouts().get(i)) {
                    let r = match self.key_options.as_mut().filter(|k| k.timeout_30s.is_some()) {
                        Some(k) => self
                            .ctl
                            .require_experimental("The backlight timeout")
                            .and_then(|()| k.set_timeout_30s(secs != 0)),
                        None => self.ctl.set_kb_timeout(secs),
                    };
                    let msg = if secs == 0 {
                        "Keyboard backlight stays on".to_string()
                    } else {
                        format!("Keyboard backlight off after {} idle", kb_timeout_label(secs))
                    };
                    self.done(r, &msg);
                }
            }
            ID_KB_EFFECT | ID_KB_DIR if code == CBN_SELCHANGE_ => {
                let mut kb = self.ctl.settings.kb;
                let effect = self.combo_sel(ID_KB_EFFECT);
                let direction = self.combo_sel(ID_KB_DIR);
                let effects = self.ctl.caps.effects();
                kb.effect = usize::try_from(effect).ok().and_then(|i| effects.get(i)).copied().unwrap_or(kb.effect);
                kb.direction = if direction == 1 { Direction::RightToLeft } else { Direction::LeftToRight };
                let r = self.ctl.set_kb(kb);
                self.done(r, &format!("Keyboard: {}", kb.effect.label(self.ctl.caps.kb_layout)));
            }
            _ => self.on_newer_feature_command(id, code),
        }
    }

    /// `WM_COMMAND` from the controls of the newer-firmware features (operating modes, charge
    /// limit, logo) and the Experimental switch that unlocks them.
    unsafe fn on_newer_feature_command(&mut self, id: i32, code: u32) {
        match id {
            ID_OP_MODE if code == CBN_SELCHANGE_ => {
                let sel = usize::try_from(self.combo_sel(ID_OP_MODE)).ok();
                if let Some(&mode) = sel.and_then(|i| self.ctl.caps.op_modes.get(i)) {
                    let r = self.ctl.set_op_mode(mode);
                    self.done(r, &format!("Firmware mode: {}", mode.label()));
                }
            }
            ID_BATTERY_LIMIT if code == BN_CLICKED_ => {
                let on = self.is_checked(ID_BATTERY_LIMIT);
                let r = self.ctl.set_battery_limit(on);
                self.done(
                    r,
                    if on { "Battery charge limit on: charging stops at 80%" } else { "Battery charge limit off" },
                );
            }
            ID_KB_COLOR if code == BN_CLICKED_ => {
                if let Some(c) = self.pick_color(self.ctl.settings.kb.color) {
                    let kb = KbBacklight { color: c, ..self.ctl.settings.kb };
                    let r = self.ctl.set_kb(kb);
                    self.done(r, &format!("Effect color: {}", c.to_hex()));
                }
            }
            ID_LOGO_EFFECT if code == CBN_SELCHANGE_ => {
                let sel = usize::try_from(self.combo_sel(ID_LOGO_EFFECT)).ok();
                if let Some(&effect) = sel.and_then(|i| LogoEffect::ALL.get(i)) {
                    let r = self.ctl.set_logo(effect, self.ctl.settings.logo_color);
                    self.done(r, &format!("Logo: {}", effect.label()));
                }
            }
            ID_LOGO_COLOR if code == BN_CLICKED_ => {
                if let Some(c) = self.pick_color(self.ctl.settings.logo_color) {
                    let r = self.ctl.set_logo(self.ctl.settings.logo_effect, c);
                    self.done(r, &format!("Logo color: {}", c.to_hex()));
                }
            }
            ID_LIGHT_BAR_EFFECT if code == CBN_SELCHANGE_ => {
                let sel = usize::try_from(self.combo_sel(ID_LIGHT_BAR_EFFECT)).ok();
                let offered = LightBarEffect::offered(&self.ctl.caps.light_bars);
                if let Some(&effect) = sel.and_then(|i| offered.get(i)) {
                    let r = self.ctl.set_light_bar(effect, self.ctl.settings.light_bar_color);
                    self.done(r, &format!("Light bar: {}", effect.label()));
                }
            }
            ID_LIGHT_BAR_COLOR if code == BN_CLICKED_ => {
                if let Some(c) = self.pick_color(self.ctl.settings.light_bar_color) {
                    // A colour choice shows itself: effects without a colour switch to Static.
                    let effect = match self.ctl.settings.light_bar_effect {
                        e if e.takes_color() => e,
                        _ => LightBarEffect::Static,
                    };
                    let r = self.ctl.set_light_bar(effect, c);
                    self.done(r, &format!("Light bar color: {}", c.to_hex()));
                }
            }
            ID_LIGHT_DIR if code == CBN_SELCHANGE_ => {
                let left = self.combo_sel(ID_LIGHT_DIR) == 0;
                if left != self.ctl.settings.light_left {
                    self.ctl.settings.light_left = left;
                    self.on_look_changed("direction");
                }
            }
            ID_DUST_DEFENDER if code == BN_CLICKED_ => {
                let r = self.ctl.start_dust_defender();
                let busy = matches!(r, Err(Error::Hw(_, FirmwareError::Status(DUST_DEFENDER_BUSY))));
                let msg = "Dust Defender started: the fans blow dust out and stop by themselves";
                if busy {
                    self.set_status("Dust Defender can't start now: the firmware is busy");
                } else {
                    self.done(r, msg);
                }
                self.refresh_sensors();
            }
            ID_EXPERIMENTAL if code == BN_CLICKED_ => {
                let r = self.ctl.set_experimental(self.is_checked(ID_EXPERIMENTAL));
                let msg = if self.ctl.settings.experimental {
                    "Experimental features on: they follow Acer's own code but were never tested on this model"
                } else {
                    "Experimental features off"
                };
                self.done(r, msg);
            }
            _ => self.on_other_command(id, code),
        }
    }

    /// `WM_COMMAND` from Fn lock, the charge window and the Lighting rows.
    unsafe fn on_other_command(&mut self, id: i32, code: u32) {
        match id {
            ID_FN_LOCK if code == BN_CLICKED_ => {
                let on = self.is_checked(ID_FN_LOCK);
                let r = self.ctl.set_fn_lock(on);
                self.done(r, if on { "Fn lock on: F1-F12 first" } else { "Fn lock off: media keys first" });
            }
            ID_CHARGE_WINDOW if code == CBN_SELCHANGE_ => {
                let sel = usize::try_from(self.combo_sel(ID_CHARGE_WINDOW)).unwrap_or(0);
                let limits = sel.checked_sub(1).and_then(|i| CHARGE_WINDOWS.get(i)).copied();
                let r = self.ctl.set_charge_window(limits);
                let msg = match limits {
                    Some((upper, lower)) => format!("Charging stops at {upper}% and starts again at {lower}%"),
                    None => "Charge window off".into(),
                };
                self.done(r, &msg);
            }
            _ => {
                if let Some((i, ctl)) = light_ctl(id) {
                    self.on_light(i, ctl, code);
                }
            }
        }
    }

    /// A Lighting-row control: effect, colour (applied with the chosen effect, Static until one
    /// is chosen), or the per-key window.
    unsafe fn on_light(&mut self, i: usize, ctl: LightCtl, code: u32) {
        let Some(light) = self.lights.get(i).cloned() else { return };
        let apply = |app: &mut App, index: usize, color: Rgb| {
            let look = app.look();
            let r = app.ctl.require_experimental("HID lighting").and_then(|()| light.apply(index, color, look));
            if r.is_ok() {
                app.light_state[i] = (Some(index), color);
                let value = light.effect_values().get(index).copied().unwrap_or_default();
                app.ctl.settings.remember_light(LightChoice { key: light.key(), effect: value, color });
                // This replaced the keys' or zones' own colours.
                if light.keys().is_some() {
                    app.ctl.settings.restore_per_key = false;
                }
                if light.color_zones() > 0 {
                    app.ctl.settings.restore_light_zones = false;
                }
            }
            let effect = light.effects().get(index).copied().unwrap_or_default();
            app.done(r, &format!("{}: {effect} {}", light.name(), color.to_hex()));
        };
        match ctl {
            LightCtl::Effect if code == CBN_SELCHANGE_ => {
                if let Ok(index) = usize::try_from(self.combo_sel(light_id(i, ctl))) {
                    apply(self, index, self.light_state[i].1);
                }
            }
            LightCtl::Color if code == BN_CLICKED_ => {
                if let Some(c) = self.pick_color(self.light_state[i].1) {
                    apply(self, self.light_state[i].0.unwrap_or(1), c);
                }
            }
            LightCtl::PerKey if code == BN_CLICKED_ => self.open_per_key(i),
            _ => {}
        }
    }

    /// Brightness, speed and direction of the HID lights, from the settings.
    fn look(&self) -> hid::Look {
        let s = &self.ctl.settings;
        hid::Look { brightness: s.light_brightness, speed: s.light_speed, left: s.light_left }
    }

    /// A change of the shared brightness, speed or direction: kept in the settings and applied
    /// again to every light set in this app.
    unsafe fn on_look_changed(&mut self, what: &str) {
        let r = self.ctl.require_experimental("HID lighting").and_then(|()| self.restore_lights());
        self.done(r, &format!("Lighting {what} changed"));
    }

    /// Colour `c` for zone `z` of light `i`, a HID keyboard with `zones` zones.
    fn set_light_zone(&mut self, i: usize, zones: usize, z: usize, c: Rgb) -> Result<(), Error> {
        self.ctl.require_experimental("HID lighting")?;
        let mut colors = self.ctl.settings.zones;
        colors[z] = c;
        self.lights[i].apply_zones(&colors[..zones], self.look())?;
        self.ctl.settings.zones = colors;
        self.ctl.settings.restore_light_zones = true;
        Ok(())
    }

    /// Open the per-key window for light `i` (a keyboard with Acer's LED table), or bring it to
    /// the front if it is open.
    unsafe fn open_per_key(&mut self, i: usize) {
        if !self.per_key.is_invalid() && IsWindow(Some(self.per_key)).as_bool() {
            let _ = BringWindowToTop(self.per_key);
            return;
        }
        let Some(keys) = self.lights.get(i).and_then(hid::Light::keys) else { return };
        let leds = hid::keyboard::LEDS;
        self.per_key_colors.clone_from(&self.ctl.settings.per_key);
        self.per_key_colors.resize(leds, self.light_state[i].1);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let (grid_w, _) = key_pos(leds - 1);
        let bottom = 8 + 6 * (KEY_H + KEY_GAP) + 4;
        let mut rc = RECT { left: 0, top: 0, right: self.px(grid_w + KEY_W + 8), bottom: self.px(bottom + 34) };
        let _ = AdjustWindowRectEx(&raw mut rc, style, false, WINDOW_EX_STYLE(0));
        let title = format!("{TITLE}: per-key colours");
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PER_KEY_CLASS,
            &wide(&title),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rc.right - rc.left,
            rc.bottom - rc.top,
            Some(self.hwnd),
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        ) else {
            return;
        };
        self.per_key = hwnd;
        self.per_key_light = i;
        let tab = WS_TABSTOP.0;
        for k in &keys {
            let (x, y) = key_pos(k.led);
            self.child_of(
                hwnd,
                w!("BUTTON"),
                &k.name,
                BS_OWNERDRAW_ | tab,
                (x, y, KEY_W, KEY_H),
                row_id(ID_KEY, k.led),
            );
        }
        self.child_of(hwnd, w!("BUTTON"), "Fill all...", tab, (8, bottom, 90, 26), ID_FILL);
        self.child_of(hwnd, w!("BUTTON"), "Apply", tab, (104, bottom, 80, 26), ID_APPLY);
        let hint = "Click a key to choose its colour, then Apply.";
        self.child_of(hwnd, w!("STATIC"), hint, SS_CENTERIMAGE_, (192, bottom, 400, 26), -1);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    }

    /// `WM_COMMAND` in the per-key window: a key (pick its colour), Fill all, or Apply.
    unsafe fn on_per_key_command(&mut self, id: i32, code: u32) {
        if code != BN_CLICKED_ {
            return;
        }
        let leds = hid::keyboard::LEDS;
        let repaint = |app: &App, led: usize| {
            let _ = InvalidateRect(Some(item(app.per_key, row_id(ID_KEY, led))), None, true);
        };
        match id {
            ID_FILL => {
                let first = self.per_key_colors.first().copied().unwrap_or(Rgb::ACER_CYAN);
                if let Some(c) = self.pick_color(first) {
                    self.per_key_colors = vec![c; leds];
                    (0..leds).for_each(|led| repaint(self, led));
                }
            }
            ID_APPLY => {
                let Some(light) = self.lights.get(self.per_key_light).cloned() else { return };
                let look = self.look();
                let r = self
                    .ctl
                    .require_experimental("HID lighting")
                    .and_then(|()| light.apply_keys(&self.per_key_colors, look));
                if r.is_ok() {
                    self.ctl.settings.per_key.clone_from(&self.per_key_colors);
                    self.ctl.settings.restore_per_key = true;
                }
                self.done(r, &format!("{}: per-key colours applied", light.name()));
            }
            _ => {
                if let Some(led) = row_index(id, ID_KEY, leds) {
                    if let Some(c) = self.pick_color(self.per_key_colors[led]) {
                        self.per_key_colors[led] = c;
                        repaint(self, led);
                    }
                }
            }
        }
    }

    /// `WM_HSCROLL` from a slider: fan speed, keyboard brightness or effect speed.
    unsafe fn on_hscroll(&mut self, ctrl: HWND, code: u32) {
        if self.syncing {
            return;
        }
        let id = GetDlgCtrlID(ctrl);
        // Every slider's range is within 0..=100.
        let pos = u8::try_from(send(ctrl, TBM_GETPOS_, 0, 0)).unwrap_or(0);
        // The percentage label follows the slider live, also while dragging.
        if id == ID_FAN_TRACK || id == ID_FAN_TRACK_GPU {
            let base = id - ID_FAN_TRACK;
            let _ = SetWindowTextW(item(self.hwnd, ID_FAN_PCT + base), &wide(&fan_pct_text(&self.ctl.caps, pos)));
        }
        // Apply when the drag ends (or on keyboard/wheel steps), not on every pixel.
        if code == TB_THUMBTRACK_ {
            return;
        }
        match id {
            ID_FAN_TRACK | ID_FAN_TRACK_GPU => {
                let g = if id == ID_FAN_TRACK { FanGroup::Cpu } else { FanGroup::Gpu };
                if self.ctl.settings.fan_pct[g.index()] != pos {
                    let r = self.ctl.set_fan_pct(g, pos);
                    self.done(r, &format!("Fan speed: {}", fan_pct_text(&self.ctl.caps, pos)));
                }
            }
            ID_LIGHT_BRIGHT | ID_LIGHT_SPEED => {
                let s = &mut self.ctl.settings;
                let (slot, value, what) = if id == ID_LIGHT_BRIGHT {
                    (&mut s.light_brightness, pos.min(100), "brightness")
                } else {
                    (&mut s.light_speed, pos.clamp(1, 9), "speed")
                };
                if *slot != value {
                    *slot = value;
                    self.on_look_changed(what);
                }
            }
            ID_KB_BRIGHT if self.ctl.caps.kb_plain_brightness => {
                let level = pos.min(KB_MAX_BRIGHTNESS / KB_BRIGHTNESS_STEP) * KB_BRIGHTNESS_STEP;
                if self.ctl.kb_plain_brightness != Some(level) {
                    let r = self.ctl.set_kb_plain_brightness(level);
                    self.done(r, &format!("Keyboard brightness: {level}%"));
                }
            }
            ID_KB_BRIGHT | ID_KB_SPEED => {
                let mut kb = self.ctl.settings.kb;
                let (what, value) = if id == ID_KB_BRIGHT {
                    // The slider counts brightness steps.
                    kb.brightness = (pos.min(KB_MAX_BRIGHTNESS / KB_BRIGHTNESS_STEP)) * KB_BRIGHTNESS_STEP;
                    ("brightness", format!("{}%", kb.brightness))
                } else {
                    kb.speed = pos.clamp(1, KB_MAX_SPEED);
                    ("speed", kb.speed.to_string())
                };
                if kb != self.ctl.settings.kb {
                    let r = self.ctl.set_kb(kb);
                    self.done(r, &format!("Keyboard {what}: {value}"));
                }
            }
            _ => {}
        }
    }

    /// `WM_DRAWITEM` of the main window: paint a colour button (zone, effect colour, logo, light)
    /// as a swatch of its colour.
    unsafe fn draw_swatch(&self, dis: &DRAWITEMSTRUCT) {
        let id = i32::try_from(dis.CtlID).unwrap_or(-1);
        let color = if let Some(z) = row_index(id, ID_ZONE, KB_ZONES) {
            self.ctl.settings.zones[z]
        } else if id == ID_LOGO_COLOR {
            self.ctl.settings.logo_color
        } else if id == ID_LIGHT_BAR_COLOR {
            self.ctl.settings.light_bar_color
        } else if let Some((i, LightCtl::Color)) = light_ctl(id) {
            self.light_state.get(i).map_or(Rgb::ACER_CYAN, |s| s.1)
        } else {
            self.ctl.settings.kb.color
        };
        paint_swatch(dis, color);
    }

    /// `WM_POWERBROADCAST`: AC/battery change (`resumed` = false) or resume from sleep.
    unsafe fn on_power(&mut self, resumed: bool) {
        let (ac, pct) = power_status();
        crate::log::line(&format!("power: AC {ac}, battery {pct:?}%{}", if resumed { ", resumed" } else { "" }));
        match self.ctl.on_power(ac, pct) {
            Ok(Some(note)) => {
                self.set_status(note);
                self.notify_if_hidden(note);
            }
            Ok(None) => {}
            Err(e) => self.set_status(&e.to_string()),
        }
        SetTimer(Some(self.hwnd), TIMER_POWER, POWER_SETTLE_MS, None);
        self.warn_past_limit(ac, pct);
        // The firmware may reset fans/lighting across sleep; put the user's settings back.
        // Settings the firmware owns are read instead.
        if resumed {
            if let Some(ec) = &self.ctl.ec_hid {
                if let Err(e) = ec.reopen() {
                    crate::log::line(&format!("EC HID after sleep: {e}"));
                }
            }
            self.ctl.refresh_firmware_state();
            self.mode_shown = None;
            if self.key_options.is_some() {
                self.key_options = hid::key_options::detect().or(self.key_options.take());
            }
        }
        if resumed && self.has_saved_settings {
            if self.ctl.sync_firmware_owned() {
                let _ = settings::save(&self.ctl.settings);
            }
            if let Err(e) = self.ctl.restore() {
                self.set_status(&format!("Restore after sleep failed: {e}"));
            }
            if self.ctl.settings.eco {
                if let Err(e) = self.ctl.sync_limits() {
                    self.set_status(&format!("Eco after sleep: {e}"));
                }
            }
            if let Err(e) = self.restore_lights() {
                self.set_status(&format!("Lighting after sleep: {e}"));
            }
            // Not needless: each time the fan mode is sent, the PT515-51's fans start over.
            if self.ctl.caps.op_transport.is_some() || !self.lights.is_empty() {
                SetTimer(Some(self.hwnd), TIMER_RESUME, RESUME_AGAIN_MS, None);
            }
        }
        if resumed {
            self.watch_turbo_button();
        }
        self.sync();
    }

    /// `TIMER_POWER`: the power source has settled; the operating mode follows it.
    unsafe fn on_power_settled(&mut self) {
        let _ = KillTimer(Some(self.hwnd), TIMER_POWER);
        // What the adapter allows may have changed since the event.
        let (ac, pct) = power_status();
        match self.ctl.on_power(ac, pct) {
            Ok(Some(note)) => {
                self.set_status(note);
                self.sync();
            }
            Ok(None) => {}
            Err(e) => self.set_status(&e.to_string()),
        }
        match self.ctl.follow_power_source() {
            Ok(Some(mode)) => {
                self.set_status(&format!("Firmware mode: {} (power source changed)", mode.label()));
                self.sync();
            }
            Ok(None) => {}
            Err(e) => self.set_status(&format!("Firmware mode: {e}")),
        }
    }

    /// `TIMER_RESUME`: a while after sleep, once more what `on_power` restored.
    unsafe fn on_resume_again(&mut self) {
        let _ = KillTimer(Some(self.hwnd), TIMER_RESUME);
        let r = self.ctl.restore().and(self.restore_lights());
        if let Err(e) = r {
            self.set_status(&format!("Restore after sleep failed: {e}"));
        }
        self.sync();
    }

    /// Some firmware reports the charge limit as on and charges past it: say so, once each time.
    unsafe fn warn_past_limit(&mut self, ac: bool, pct: Option<u8>) {
        let window = self.ctl.ec_charge.is_some_and(|w| w.on);
        let past = ac && self.ctl.battery_limit_on && !window && pct.is_some_and(|p| p > 81) && battery_charging();
        if past && !self.limit_warned {
            self.set_status("The charge limit is on, but the battery is charging above 80%");
        }
        self.limit_warned = past;
    }

    /// `WM_APP_HWEVENT`: an `APGeEvent` from the event thread.
    unsafe fn on_hw_event(&mut self, detail0: u8, detail1: u8) {
        crate::log::line(&format!("firmware event {detail0}/{detail1}"));
        match decode_event(&[detail0, detail1]) {
            // On laptops with operating modes the firmware leaves the mode key to the app.
            Some(HwEvent::TurboKey) if self.ctl.caps.has_mode_key() => self.on_mode_key(),
            Some(HwEvent::ModeKey) => self.on_mode_key(),
            Some(HwEvent::TurboKey) if self.ctl.settings.turbo_button => self.on_turbo_button(true),
            Some(HwEvent::PowerChanged) => self.on_power(false),
            Some(HwEvent::BatteryChanged) => {
                if let Err(e) = self.ctl.follow_firmware_state() {
                    self.set_status(&e.to_string());
                }
                match detail1 {
                    0 => self.set_status("Battery calibration stopped"),
                    1 => self.set_status("Battery calibration finished"),
                    _ => {}
                }
                self.sync();
            }
            Some(HwEvent::Other(a, b)) => self.set_status(&format!("Hotkey event {a}/{b} (not handled)")),
            // TurboKey here: the user turned "Watch Turbo button" off.
            Some(HwEvent::TurboKey | HwEvent::Handled) | None => {}
        }
    }
}

/// White as a COLORREF (0x00BBGGRR).
const WHITE: u32 = 0x00FF_FFFF;
/// Icon background, as COLORREF (0x00BBGGRR): near-black.
const ICON_BACKGROUND: u32 = 0x0020_1C1A;

/// Draw the app icon (a cyan "P" on near-black) at `size` x `size` pixels; no icon resource
/// is needed.
pub(crate) unsafe fn make_icon(size: i32) -> HICON {
    let screen = GetDC(None);
    let dc = CreateCompatibleDC(Some(screen));
    let color = CreateCompatibleBitmap(screen, size, size);
    // All-zero AND mask (rows padded to 16 bits): every pixel opaque.
    let mask_bits = vec![0u8; usize::try_from(((size + 15) / 16) * 2 * size).unwrap_or(0)];
    let mask = CreateBitmap(size, size, 1, 1, Some(mask_bits.as_ptr().cast()));
    let old = SelectObject(dc, color.into());
    let rc = RECT { left: 0, top: 0, right: size, bottom: size };
    let bg = CreateSolidBrush(COLORREF(ICON_BACKGROUND));
    FillRect(dc, &raw const rc, bg);
    let _ = DeleteObject(bg.into());
    let font = CreateFontW(
        -(size * 9 / 10),
        0,
        0,
        0,
        FW_HEAVY.0.cast_signed(),
        0,
        0,
        0,
        DEFAULT_CHARSET,
        OUT_DEFAULT_PRECIS,
        CLIP_DEFAULT_PRECIS,
        ANTIALIASED_QUALITY,
        0,
        w!("Segoe UI"),
    );
    let old_font = SelectObject(dc, font.into());
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, COLORREF(Rgb::ACER_CYAN.colorref()));
    let mut text: Vec<u16> = "P".encode_utf16().collect();
    let mut text_rc = rc;
    DrawTextW(dc, &mut text, &raw mut text_rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    SelectObject(dc, old_font);
    let _ = DeleteObject(font.into());
    SelectObject(dc, old);
    let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&raw const info).unwrap_or_default();
    let _ = DeleteObject(color.into());
    let _ = DeleteObject(mask.into());
    let _ = DeleteDC(dc);
    ReleaseDC(None, screen);
    icon
}

impl App {
    /// A tray menu item was chosen.
    unsafe fn on_menu_command(&mut self, id: usize) {
        match id {
            IDM_SHOW => self.show(),
            IDM_TURBO => self.toggle_turbo(),
            IDM_ECO => self.toggle_eco(),
            IDM_BALANCED => self.toggle_balanced(),
            IDM_DETECT => self.detect_features(),
            IDM_SEND_REPORT => self.send_report(),
            IDM_TURBO_BUTTON => {
                self.ctl.settings.turbo_button = !self.ctl.settings.turbo_button;
                self.watch_turbo_button();
                let on = self.ctl.settings.turbo_button;
                self.done(Ok(()), if on { "Watching the Turbo button" } else { "Turbo button ignored" });
            }
            IDM_EXIT => {
                let _ = DestroyWindow(self.hwnd);
            }
            _ => {}
        }
    }

    /// `WM_TIMER`.
    unsafe fn on_timer(&mut self, timer: usize) {
        match timer {
            TIMER_SENSORS => self.refresh_sensors(),
            TIMER_CURVE => self.on_curve_timer(),
            TIMER_TURBO_BUTTON => self.on_turbo_button(false),
            TIMER_POWER => self.on_power_settled(),
            TIMER_RESUME => self.on_resume_again(),
            _ => {}
        }
    }

    /// `WM_SIZE`: stop polling the sensors while minimized, resume when restored.
    unsafe fn on_size(&mut self, kind: usize) {
        if kind == SIZE_MINIMIZED as usize {
            let _ = KillTimer(Some(self.hwnd), TIMER_SENSORS);
        } else if kind == SIZE_RESTORED as usize && IsWindowVisible(self.hwnd).as_bool() {
            self.refresh_sensors();
            SetTimer(Some(self.hwnd), TIMER_SENSORS, SENSOR_PERIOD_MS, None);
        }
    }

    /// `--toggle` from the PredatorSense button's launcher. Ignored when raw input already
    /// handled the same press (Explorer takes up to ~1 s to start the launcher).
    unsafe fn on_toggle_request(&mut self) {
        let echo_window = std::time::Duration::from_millis(TOGGLE_ECHO_MS);
        let dup = self.predator_key_pressed_at.is_some_and(|t| t.elapsed() < echo_window);
        let since = self.predator_key_pressed_at.map(|t| t.elapsed().as_millis());
        crate::log::debug(&format!("WM_APP_TOGGLE (launcher): ms since last raw press={since:?} duplicate={dup}"));
        if !dup {
            self.toggle_window_from_button();
        }
    }

    /// The window is closing for good (Exit): remove the tray icon and timers, and leave no fan
    /// curve unguarded (fans back to Auto, Eco's limits removed).
    unsafe fn on_destroy(&mut self) {
        crate::log::line("exit");
        self.tray(NIM_DELETE, None);
        for timer in [TIMER_SENSORS, TIMER_TURBO_BUTTON, TIMER_CURVE, TIMER_POWER, TIMER_RESUME] {
            let _ = KillTimer(Some(self.hwnd), timer);
        }
        let _ = self.ctl.set_turbo_events(false);
        self.ctl.release_modes_on_exit();
    }
}

/// The `App` stored in the window, once `run` has set it (messages before that, and after
/// shutdown, get default handling).
unsafe fn app<'a>(hwnd: HWND) -> Option<&'a mut App> {
    (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App).as_mut()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(a) = app(hwnd) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_COMMAND => {
            let id = loword(wp.0);
            // lParam 0: from a menu (the tray menu), not a control.
            if lp.0 == 0 {
                a.on_menu_command(usize::from(id));
            } else {
                a.on_command(i32::from(id), u32::from(hiword(wp.0)));
            }
            LRESULT(0)
        }
        WM_HSCROLL => {
            a.on_hscroll(HWND(lp.0 as *mut _), u32::from(loword(wp.0)));
            LRESULT(0)
        }
        WM_DRAWITEM => {
            a.draw_swatch(&*(lp.0 as *const DRAWITEMSTRUCT));
            LRESULT(1)
        }
        WM_TIMER => {
            a.on_timer(wp.0);
            LRESULT(0)
        }
        WM_SIZE => {
            a.on_size(wp.0);
            LRESULT(0)
        }
        WM_CLOSE => {
            a.hide();
            LRESULT(0)
        }
        WM_APP_TRAY => {
            match u32::from(loword(lp.0.cast_unsigned())) {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => a.show(),
                WM_RBUTTONUP | WM_CONTEXTMENU => a.tray_menu(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_APP_SHOW => {
            crate::log::debug("WM_APP_SHOW (second instance)");
            a.show();
            LRESULT(0)
        }
        WM_APP_TOGGLE => {
            a.on_toggle_request();
            LRESULT(0)
        }
        // The remapped button reaches us through raw input (any window in front, elevated ones
        // too). When our window is in front it also arrives as an app command: swallow it so it
        // neither toggles twice nor makes Explorer start another instance.
        WM_APPCOMMAND if u32::from(hiword(lp.0.cast_unsigned()) & 0x0FFF) == APPCOMMAND_LAUNCH_APP1_ => {
            crate::log::debug("WM_APPCOMMAND launch-app1 (swallowed)");
            LRESULT(1)
        }
        WM_INPUT => {
            a.on_raw_input(lp);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_APP_HWEVENT if wp.0 == CHECK_TURBO_FLAG => {
            if a.ctl.settings.turbo_button {
                a.on_turbo_button(false);
            }
            LRESULT(0)
        }
        WM_APP_HWEVENT => {
            // `spawn_event_thread` posts the two detail bytes.
            a.on_hw_event(u8::try_from(wp.0).unwrap_or(0), u8::try_from(lp.0).unwrap_or(0));
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            match wp.0 {
                PBT_APMPOWERSTATUSCHANGE_ => a.on_power(false),
                PBT_APMRESUMEAUTOMATIC_ => a.on_power(true),
                _ => {}
            }
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC => {
            // Keep labels on the window background color.
            SetBkMode(HDC(wp.0 as *mut _), TRANSPARENT);
            LRESULT(GetSysColorBrush(COLOR_BTNFACE).0 as isize)
        }
        // Sign-out and shutdown end the process without WM_DESTROY: release the modes now.
        WM_ENDSESSION if wp.0 != 0 => {
            a.on_destroy();
            LRESULT(0)
        }
        WM_DESTROY => {
            a.on_destroy();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ if msg == a.taskbar_created && msg != 0 => {
            // Explorer restarted: the tray icon is gone, add it again.
            a.tray(NIM_ADD, None);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// The per-key window's procedure. It reaches the `App` through its owner, the main window.
unsafe extern "system" fn per_key_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let owner = GetWindow(hwnd, GW_OWNER).unwrap_or_default();
    let Some(a) = app(owner) else { return DefWindowProcW(hwnd, msg, wp, lp) };
    match msg {
        WM_COMMAND => {
            a.on_per_key_command(i32::from(loword(wp.0)), u32::from(hiword(wp.0)));
            LRESULT(0)
        }
        WM_DRAWITEM => {
            let dis = &*(lp.0 as *const DRAWITEMSTRUCT);
            let led = i32::try_from(dis.CtlID).ok().and_then(|id| row_index(id, ID_KEY, hid::keyboard::LEDS));
            let color = led.and_then(|l| a.per_key_colors.get(l)).copied().unwrap_or(Rgb::new(0, 0, 0));
            paint_swatch(dis, color);
            LRESULT(1)
        }
        WM_CTLCOLORSTATIC => {
            SetBkMode(HDC(wp.0 as *mut _), TRANSPARENT);
            LRESULT(GetSysColorBrush(COLOR_BTNFACE).0 as isize)
        }
        WM_DESTROY => {
            a.per_key = HWND::default();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Register the per-key window's class (once, at start).
unsafe fn register_per_key_class() {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: size_u32::<WNDCLASSEXW>(),
        lpfnWndProc: Some(per_key_proc),
        hInstance: hinst.into(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
        lpszClassName: PER_KEY_CLASS,
        ..Default::default()
    };
    RegisterClassExW(&raw const wc);
}

/// Background thread that blocks on `APGeEvent` and posts each event to the window as
/// `WM_APP_HWEVENT`. Ends when the window is gone.
fn spawn_event_thread(hwnd: HWND) {
    // HWND is not Send; pass the raw value.
    let raw = hwnd.0 as isize;
    let _ = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || unsafe {
        let hwnd = HWND(raw as *mut _);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        loop {
            if let Ok(events) = EventStream::open() {
                // A press before this subscription gave no event: check the Turbo flag once.
                let _ = PostMessageW(Some(hwnd), WM_APP_HWEVENT, WPARAM(CHECK_TURBO_FLAG), LPARAM(0));
                while let Ok(detail) = events.next() {
                    if detail.len() >= 2 {
                        let (wp, lp) = (WPARAM(usize::from(detail[0])), LPARAM(isize::from(detail[1])));
                        let _ = PostMessageW(Some(hwnd), WM_APP_HWEVENT, wp, lp);
                    }
                }
            }
            if !IsWindow(Some(hwnd)).as_bool() {
                return;
            }
            // WMI hiccup: back off, then resubscribe.
            std::thread::sleep(std::time::Duration::from_secs(5));
        }
    });
}

unsafe fn error_box(text: &str) {
    MessageBoxW(None, &wide(text), &wide(TITLE), MB_ICONERROR | MB_OK);
}

/// Write the support report next to the settings file and open Explorer on it.
fn save_support_report(ec: Option<&hid::ec_hid::EcHid>) -> std::result::Result<(), String> {
    let text = status_report::support_report(ec);
    let dir = settings::path().and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let dir = dir.ok_or("%APPDATA% is not set")?;
    let product = firmware_ids().0;
    let safe: String = product.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let path = dir.join(if safe.is_empty() { "support.txt".into() } else { format!("support-{safe}.txt") });
    // With the user's own rights, like everything in this folder.
    let write = || {
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&path, &text)
    };
    crate::system::as_plain_user(write).map_err(|e| e.to_string())?;
    reveal_in_explorer(&path);
    Ok(())
}

/// The app can't run here (`why`): say so, and offer the support report that could change that.
unsafe fn offer_support_report(why: &Error) {
    let text = format!(
        "Cannot reach the Acer gaming interface.\n\n{why}\n\nIs this an Acer gaming laptop? Then a support report \
         shows what it has instead. It only reads.\n\nCreate the report now?"
    );
    if MessageBoxW(None, &wide(&text), &wide(TITLE), MB_YESNO | MB_ICONERROR) != IDYES {
        return;
    }
    let ec = hid::ec_hid::detect();
    if let Err(e) = save_support_report(ec.as_ref()) {
        error_box(&format!("Support report failed: {e}"));
    }
    let ask = "Send the report to the developer too? You will see all of it before anything is sent.";
    if crate::send::configured() && MessageBoxW(None, &wide(ask), &wide(TITLE), MB_YESNO | MB_ICONQUESTION) == IDYES {
        if let Some(window) = crate::send_window::open(&status_report::support_report(ec.as_ref()), None) {
            let _ = window.join();
        }
    }
}

/// Another instance is already running: ask it to show (or, for `--toggle`, show or hide) its
/// window.
unsafe fn signal_running_instance(mode: StartMode) {
    if let Ok(h) = FindWindowW(CLASS, None) {
        // Let the running instance take focus from whoever has it now.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let msg = if mode == StartMode::Toggle { WM_APP_TOGGLE } else { WM_APP_SHOW };
        let _ = PostMessageW(Some(h), msg, WPARAM(0), LPARAM(0));
    }
}

/// Build the controller and put the saved settings back on the hardware. Returns it, whether a
/// settings file existed, and the start-up status line.
fn start_controller(wmi: Wmi, product: &str, lights: &[hid::Light]) -> (Controller<Wmi>, bool, String) {
    // 2025+ models: the EC HID interface (read-only probe).
    let ec_hid = hid::ec_hid::detect();
    let mut caps = Capabilities::detect(&wmi, models::find(product, ec_hid.is_some()));
    hide_wmi_twins(&mut caps, lights);
    let saved = settings::load();
    let has_saved_settings = saved.is_some();
    let mut ctl = Controller::new(wmi, caps, settings::Settings::default());
    if let Some(ec) = ec_hid {
        ctl.attach_ec_hid(ec);
    }
    ctl.read_power = Some(power_status);
    ctl.limiter = Box::new(WindowsEcoLimiter);
    let (ac, pct) = power_status();
    ctl.read_power_source(ac, pct);
    ctl.settings = match saved {
        Some(mut s) => {
            // Saved Turbo does not come back on battery.
            if !ctl.power.allowed() {
                s.turbo = false;
            }
            s
        }
        // No settings yet: show what the firmware has, change nothing.
        None => ctl.read_state(),
    };
    ctl.prime_mode_curve();
    ctl.refresh_firmware_state();
    // Boot animation and LCD overdrive may have been changed in BIOS setup, USB charging in
    // Acer Care Center: show what the firmware holds (and remember it) instead of
    // overwriting it with the saved value.
    if has_saved_settings && ctl.sync_firmware_owned() {
        let _ = settings::save(&ctl.settings);
    }
    let restore_err = if has_saved_settings { ctl.restore().err() } else { None };
    // Re-apply Eco's OS limits, or clean up after a crash that left them on.
    let limits_note = match ctl.sync_limits() {
        Ok(n) => n,
        Err(e) => Some(e.to_string()),
    };

    let status = match restore_err {
        Some(e) => format!("Could not restore settings: {e}"),
        None if ctl.caps.kb_zones_off && !ctl.settings.experimental => {
            "The keyboard's colour zones are off: turn on Experimental features and choose a colour".into()
        }
        None if has_saved_settings => "Settings restored".into(),
        None => "Ready".into(),
    };
    let status = match limits_note {
        Some(n) => format!("{status} ({n})"),
        None => status,
    };
    (ctl, has_saved_settings, status)
}

/// Effect (combo index) and colour saved for each light.
fn saved_light_state(lights: &[hid::Light], settings: &settings::Settings) -> Vec<(Option<usize>, Rgb)> {
    lights
        .iter()
        .map(|light| {
            let saved = settings.lights.iter().find(|l| l.key == light.key());
            let effect = saved.and_then(|l| light.effect_values().iter().position(|v| *v == l.effect));
            (effect, saved.map_or(Rgb::ACER_CYAN, |l| l.color))
        })
        .collect()
}

/// How the app was started (see main.rs for the command line).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    /// Open the window.
    Window,
    /// `--hidden`: start in the tray only.
    Hidden,
    /// `--toggle`: started by the PredatorSense button (via the remapped key). A running instance
    /// shows or hides its window; otherwise this instance starts with the window open.
    Toggle,
}

/// Register the window class and create the (still hidden) main window, sized for the layout
/// at the system DPI. Returns the window and the DPI scale.
unsafe fn create_main_window(icon: HICON, icon_small: HICON) -> Option<(HWND, f32)> {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: size_u32::<WNDCLASSEXW>(),
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        hIcon: icon,
        hIconSm: icon_small,
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
        lpszClassName: CLASS,
        ..Default::default()
    };
    RegisterClassExW(&raw const wc);

    let dpi = u16::try_from(GetDpiForSystem()).unwrap_or(96).max(96);
    let scale = f32::from(dpi) / 96.0;
    // A provisional size; `build` sizes the window to the controls this laptop has.
    let mut rc = RECT { left: 0, top: 0, right: scale_px(CLIENT_W, scale), bottom: scale_px(572, scale) };
    let _ = AdjustWindowRectEx(&raw mut rc, MAIN_STYLE, false, WINDOW_EX_STYLE(0));
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        CLASS,
        &wide(&format!("{TITLE} {}", env!("CARGO_PKG_VERSION"))),
        MAIN_STYLE,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        rc.right - rc.left,
        rc.bottom - rc.top,
        None,
        None,
        Some(hinst.into()),
        None,
    )
    .ok()?;
    Some((hwnd, scale))
}

/// The system's message-box font, used for all controls.
pub(crate) unsafe fn message_font() -> HFONT {
    let mut ncm = NONCLIENTMETRICSW { cbSize: size_u32::<NONCLIENTMETRICSW>(), ..Default::default() };
    let ncm_ptr = Some((&raw mut ncm).cast());
    let _ = SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, ncm.cbSize, ncm_ptr, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    CreateFontIndirectW(&raw const ncm.lfMessageFont)
}

/// Dispatch messages until the window is destroyed (`PostQuitMessage`). `IsDialogMessageW`
/// gives the controls Tab-key navigation.
unsafe fn message_loop(hwnd: HWND) {
    let mut msg = MSG::default();
    while GetMessageW(&raw mut msg, None, 0, 0).as_bool() {
        if !IsDialogMessageW(hwnd, &raw const msg).as_bool() {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

/// Run the app until Exit; returns the process exit code. Only one instance runs: a second
/// one just signals the first and exits.
#[must_use]
pub fn run(mode: StartMode) -> i32 {
    unsafe {
        let _mutex = CreateMutexW(None, true, w!("Local\\RustyPredator.Instance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            signal_running_instance(mode);
            return 0;
        }
        settings::migrate_old_folder();
        crate::log::init();
        let (product, bios) = firmware_ids();
        crate::log::line(&format!(
            "Rusty Predator {} start; {product}, BIOS {bios}, {}",
            env!("CARGO_PKG_VERSION"),
            crate::system::windows_version()
        ));

        let wmi = match Wmi::connect() {
            Ok(w) => w,
            Err(e) => {
                offer_support_report(&e);
                return 1;
            }
        };
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_u32::<INITCOMMONCONTROLSEX>(),
            dwICC: ICC_BAR_CLASSES | ICC_STANDARD_CLASSES,
        });
        // Read-only: lists HID collections and asks KYD100 devices for their lights.
        let lights: Vec<hid::Light> = hid::detect(&product).into_iter().take(MAX_LIGHTS).collect();
        let (ctl, has_saved_settings, startup_status) = start_controller(wmi, &product, &lights);
        let icon = make_icon(32);
        let icon_small = make_icon(16);
        let Some((hwnd, scale)) = create_main_window(icon, icon_small) else {
            error_box("Could not create the main window.");
            return 1;
        };
        let font = message_font();
        let key_options = hid::key_options::detect();
        crate::log::line(&format!(
            "detected: {}HID lights {:?}; EC HID {:?}",
            status_report::capability_lines(&ctl.caps),
            lights.iter().map(hid::Light::name).collect::<Vec<_>>(),
            ctl.ec_hid.as_ref().map(|e| (e.version, e.modes.clone()))
        ));
        register_per_key_class();

        let light_state = saved_light_state(&lights, &ctl.settings);
        let app = Box::into_raw(Box::new(App {
            ctl,
            hwnd,
            font,
            icon,
            icon_small,
            scale,
            has_saved_settings,
            syncing: false,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            custom_colors: [COLORREF(WHITE); 16],
            sensor_text: vec![String::new(); Sensor::ALL.len()],
            predator_key_held: false,
            predator_key_pressed_at: None,
            gpu_mode_running: running_gpu_mode(&display_adapter_ids()),
            gpu_mode_next: None,
            gpu_mode_changed: false,
            mode_key_at: None,
            mode_shown: None,
            limit_warned: false,
            key_options,
            lights,
            light_state,
            per_key: HWND::default(),
            per_key_light: 0,
            per_key_colors: Vec::new(),
            column_x: 0,
        }));
        let a = &mut *app;
        a.read_gpu_mode();
        a.build();
        a.sync();
        a.set_status(&startup_status);
        if a.has_saved_settings {
            if let Err(e) = a.restore_lights() {
                a.set_status(&format!("Could not restore the lighting: {e}"));
            }
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, app as isize);
        a.tray(NIM_ADD, None);
        spawn_event_thread(hwnd);
        a.watch_turbo_button();
        a.register_keys();
        if mode == StartMode::Hidden {
            a.hide();
        } else {
            a.show();
        }

        message_loop(hwnd);

        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let a = Box::from_raw(app);
        let _ = DeleteObject(a.font.into());
        let _ = DestroyIcon(a.icon);
        let _ = DestroyIcon(a.icon_small);
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Every control id `build` creates.
    fn control_ids() -> Vec<i32> {
        let mut ids = Vec::new();
        for g in FanGroup::ALL {
            let base = fan_row(g);
            ids.extend((0..FAN_MODES.len()).map(|i| row_id(ID_FAN_RADIO + base, i)));
            ids.extend([ID_FAN_TRACK + base, ID_FAN_PCT + base]);
        }
        ids.extend([
            ID_TURBO,
            ID_GPU_OC,
            ID_LCD,
            ID_ECO,
            ID_GPU_MODE,
            ID_GPU_MODE_NOTE,
            ID_COOLBOOST,
            ID_BALANCED,
            ID_WIN_KEY,
            ID_BOOT,
            ID_KB_EFFECT,
            ID_KB_DIR,
            ID_KB_BRIGHT,
            ID_KB_SPEED,
            ID_KB_TIMEOUT,
            ID_USB_CHARGE,
            ID_KB_COLOR,
            ID_STATUS,
            ID_DETECT,
            ID_SEND_REPORT,
            ID_OP_MODE,
            ID_BATTERY_LIMIT,
            ID_LOGO_EFFECT,
            ID_LOGO_COLOR,
            ID_EXPERIMENTAL,
            ID_LIGHT_BAR_EFFECT,
            ID_LIGHT_BAR_COLOR,
            ID_DUST_DEFENDER,
            ID_DUST_STATUS,
            ID_ADAPTIVE,
            ID_EC_INFO,
            ID_EC_CHARGE,
            ID_LIGHT_BRIGHT,
            ID_LIGHT_SPEED,
            ID_LIGHT_DIR,
            ID_MODEL,
        ]);
        ids.extend((0..KB_ZONES).map(|z| row_id(ID_ZONE, z)));
        ids.extend((0..Sensor::ALL.len()).map(|i| row_id(ID_SENSOR, i)));
        ids
    }

    #[test]
    fn ec_hid_lines() {
        let p = OcProfile { core_mhz: 150, memory_mhz: 200, whisper: true, ..OcProfile::default() };
        assert_eq!(ec_oc_text(Some(p)), "GPU +150/+200 MHz; Whisper Mode");
        let limits = OcProfile { cpu_pl1_w: Some(80), cpu_pl2_w: Some(150), gpu_max_w: Some(115), whisper: false, ..p };
        assert_eq!(ec_oc_text(Some(limits)), "GPU +150/+200 MHz, 115 W; CPU 80/150 W");
        assert_eq!(ec_oc_text(None), "GPU overclock of this mode: none");
        let w = ChargeWindow { on: true, upper: 80, lower: 50 };
        assert_eq!(ec_charge_text(Some(w)), "Charge window: charging stops at 80%, starts below 50%");
        assert_eq!(ec_charge_text(Some(ChargeWindow { on: false, ..w })), "Charge window: off");
    }

    #[test]
    fn adaptive_charging_line() {
        let on = AdaptiveCharging { on: true, start: (23, 5), stop: (7, 30) };
        assert_eq!(adaptive_text(Some(on)), "Adaptive charging: on, learned window 23:05 to 07:30");
        assert!(adaptive_text(Some(AdaptiveCharging { start: (255, 255), ..on })).contains("learning"));
        assert_eq!(adaptive_text(Some(AdaptiveCharging { on: false, ..on })), "Adaptive charging: off");
        assert_eq!(adaptive_text(None), "Adaptive charging: unknown");
    }

    #[test]
    fn control_ids_are_unique_and_positive() {
        let ids = control_ids();
        let unique: HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
        assert!(ids.iter().all(|&id| id > 0));
    }

    #[test]
    fn id_ranges_do_not_overlap() {
        const {
            assert!(ID_FAN_PCT - ID_FAN_RADIO < FAN_ID_STRIDE);
            assert!(ID_FAN_RADIO + fan_row(FanGroup::Gpu) + FAN_ID_STRIDE <= ID_TURBO);
            assert!(row_id(ID_ZONE, KB_ZONES) <= ID_KB_COLOR);
            assert!(row_id(ID_SENSOR, Sensor::ALL.len()) <= ID_STATUS);
            assert!(row_id(ID_FAN_RADIO, FAN_MODES.len()) <= ID_FAN_TRACK);
        }
    }

    #[test]
    fn rows_pack_shown_controls_and_skip_hidden_ones() {
        // Shown controls follow each other with GAP_X; hidden ones take no space.
        assert_eq!(pack_row(20, &[(58, true), (68, false), (50, true)]), [20, 84, 84]);
        assert_eq!(pack_row(20, &[(10, false), (10, false)]), [20, 20]);
        assert_eq!(pack_row(20, &[]), Vec::<i32>::new());
        // The row is as tall as its tallest shown control; empty when nothing is shown.
        assert_eq!(row_height(&[(24, true), (28, false), (30, true)]), 30);
        assert_eq!(row_height(&[(24, false), (28, false)]), 0);
        assert_eq!(row_height(&[]), 0);
    }

    #[test]
    fn two_columns_are_balanced() {
        // Every group shown, then a laptop with only the first and last.
        assert_eq!(best_split(&[6, 127, 314, 438, 634, 700, 910]), 3);
        assert_eq!(best_split(&[6, 106, 106, 106, 106, 106, 206]), 1);
        assert_eq!(best_split(&[6, 6, 6, 6, 6, 6, 206]), 1);
        // The rows of the second column end inside the wider window.
        assert_eq!(COLUMN + GROUP_X + GROUP_W + GROUP_X, CLIENT_W + COLUMN);
    }

    #[test]
    fn widest_rows_fit_inside_the_group_box() {
        // Every row at full width (all features present) must end inside the group box.
        let rows: [&[i32]; 8] = [
            &[138, 138, 138],
            &[36, 52, 48, 64, 160, 36],
            &[58, 68, 50, 44, 82, 100],
            &[60, 150, 200],
            &[44, 110, 58, 130],
            &[64, 140, 38, 150],
            &[70, 70, 70, 70, 116],
            &[STATUS_W, DETECT_W],
        ];
        for widths in rows {
            let items: Vec<(i32, bool)> = widths.iter().map(|&w| (w, true)).collect();
            let xs = pack_row(ROW_X, &items);
            let end = xs.last().unwrap() + widths.last().unwrap();
            assert!(end <= GROUP_X + GROUP_W, "{widths:?} ends at {end}");
        }
        // The Support report button ends where the rows do.
        assert_eq!(pack_row(ROW_X, &[(STATUS_W, true), (DETECT_W, true)])[1] + DETECT_W, ROW_END);
    }

    #[test]
    fn fan_radio_decodes_every_radio_and_nothing_else() {
        for g in FanGroup::ALL {
            for (i, m) in (0..).zip(FAN_MODES) {
                assert_eq!(fan_radio(ID_FAN_RADIO + fan_row(g) + i), Some((g, m)));
            }
            // The slider and its label are not radio buttons.
            assert_eq!(fan_radio(ID_FAN_TRACK + fan_row(g)), None);
            assert_eq!(fan_radio(ID_FAN_PCT + fan_row(g)), None);
        }
        for id in [ID_FAN_RADIO - 1, ID_FAN_RADIO - FAN_ID_STRIDE, ID_TURBO, ID_ZONE, -1, 0] {
            assert_eq!(fan_radio(id), None, "{id}");
        }
        assert_eq!(FAN_MODES.map(FanMode::as_str), ["auto", "max", "custom"]);
    }

    #[test]
    fn menu_message_and_timer_ids_are_distinct() {
        let menu = [IDM_SHOW, IDM_TURBO, IDM_EXIT, IDM_TURBO_BUTTON, IDM_ECO, IDM_BALANCED];
        assert_eq!(menu.iter().collect::<HashSet<_>>().len(), menu.len());
        // 0 is the separator's id.
        assert!(!menu.contains(&0));
        let messages = [WM_APP_TRAY, WM_APP_HWEVENT, WM_APP_SHOW, WM_APP_TOGGLE];
        assert_eq!(messages.iter().collect::<HashSet<_>>().len(), messages.len());
        assert!(messages.iter().all(|&m| (WM_APP..0xC000).contains(&m)));
        let timers = [TIMER_SENSORS, TIMER_TURBO_BUTTON, TIMER_CURVE];
        assert_eq!(timers.iter().collect::<HashSet<_>>().len(), timers.len());
        assert!(!timers.contains(&0));
    }

    #[test]
    fn tray_texts_fit_the_notify_icon_buffers() {
        let nid = NOTIFYICONDATAW::default();
        let title = TITLE.encode_utf16().count();
        assert!(title < nid.szTip.len());
        assert!(title < nid.szInfoTitle.len());
        // `tray` keeps 255 units of a balloon text plus the terminating zero.
        assert_eq!(nid.szInfo.len(), 256);
    }

    #[test]
    fn wide_round_trips() {
        assert_eq!(wide(TITLE).to_string(), TITLE);
        assert!(wide("").is_empty());
        assert_eq!(wide("CPU: 77 °C").to_string(), "CPU: 77 °C");
        assert_eq!(wide("\u{1F600}").len(), 2);
        assert_eq!(wide("a\0b").len(), 3);
    }
}
