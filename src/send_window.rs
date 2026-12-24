//! The Report a problem window: asks what doesn't work, shows everything else in the report, and sends
//! it to the developer or saves it as a file, only on a click. Runs on a thread of its own, so the
//! main window keeps its timers and hotkeys, and it also works when the main window can't start.

use crate::gui::{make_icon, message_font, save_report, wide, work_area};
use crate::send;
use crate::system::size_u32;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetSysColorBrush, SetBkMode, COLOR_BTNFACE, HDC, HFONT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, GetKeyState, SetFocus, VK_SHIFT, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, FindWindowW,
    GetDlgItem, GetMessageW, GetNextDlgTabItem, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    IsDialogMessageW, LoadCursorW, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, TranslateMessage, CW_USEDEFAULT, GWLP_USERDATA,
    HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO, MSG, SW_HIDE,
    SW_SHOWNORMAL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC, WM_DESTROY,
    WM_KEYDOWN, WM_SETFONT, WM_SETICON, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

const CLASS: PCWSTR = w!("RustyPredator.Send");
const TITLE: PCWSTR = w!("Rusty Predator: report a problem");
const ID_ANSWER: i32 = 10;
const ID_SEND: i32 = 11;
const ID_NOTE: i32 = 12;
const ID_DETAILS: i32 = 13;
const ID_QUESTION: i32 = 14;
const ID_DETAILS_TITLE: i32 = 15;
const ID_SAVE: i32 = 16;
const ID_ABOUT_SEND: i32 = 17;
const ID_ABOUT_SAVE: i32 = 18;
/// The result from the sending thread: lParam is a `Box<Result<String, String>>`.
const WM_APP_SENT: u32 = WM_APP + 1;
/// `GWLP_USERDATA` once the report was sent: the button closes the window, and nothing can be lost.
const SENT: isize = 1;
/// The same once it was saved, until the text changes.
const SAVED: isize = 2;
// Edit control styles and messages (`winuser.h`).
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETLIMITTEXT: u32 = 0xC5;
const EM_SETREADONLY: u32 = 0xCF;
const EN_CHANGE: usize = 0x300;
const WIDTH: i32 = 640;
const HEIGHT: i32 = 610;
const MIN_HEIGHT: i32 = 430;
const QUESTION: &str = "What doesn't work, and what happens instead?\n\
    Name the key, light or fan, and say whether it works in PredatorSense or NitroSense. Any language is fine.";
const ABOUT_SEND: &str =
    "Sends it straight to the developer, encrypted. You need no account, and it doesn't say who you \
    are, so you get no answer. It is deleted after 90 days. Cloudflare runs the mailbox and sees your IP address \
    while you send; it isn't stored with the report.";
const ABOUT_SAVE: &str = "Sends nothing. The report stays on this PC and Explorer shows you the file; you decide who \
    gets it. Choose this without internet, or if you want an answer: attach the file to an issue on GitHub. You \
    need an account there, and everyone can read it.";
const START_NOTE: &str = "Nothing has been sent or saved yet. Please don't type your name, email address or passwords.";

static OPEN: AtomicBool = AtomicBool::new(false);

/// Show `report` (`status_report::support_report`) in a window of its own in front of `over`, or bring
/// the open one to the front. The thread ends when the window is closed.
pub fn open(report: &str, over: Option<HWND>) -> Option<std::thread::JoinHandle<()>> {
    if OPEN.swap(true, Ordering::AcqRel) {
        if let Ok(h) = unsafe { FindWindowW(CLASS, None) } {
            let _ = unsafe { SetForegroundWindow(h) };
        }
        return None;
    }
    let details = send::for_sending(report).replace('\n', "\r\n");
    // HWND is not Send; pass the raw value.
    let over = over.map(|h| h.0 as usize);
    Some(std::thread::spawn(move || {
        unsafe { run(&details, over.map(|h| HWND(h as *mut _))) };
        OPEN.store(false, Ordering::Release);
    }))
}

/// Top left corner for a window of `w` x `h` pixels: over the middle of `over`, inside `work`.
unsafe fn place(over: Option<HWND>, work: Option<RECT>, w: i32, h: i32) -> (i32, i32) {
    let mut rc = RECT::default();
    let (Some(over), Some(work)) = (over, work) else { return (CW_USEDEFAULT, CW_USEDEFAULT) };
    if GetWindowRect(over, &raw mut rc).is_err() {
        return (CW_USEDEFAULT, CW_USEDEFAULT);
    }
    let inside = |middle: i32, size: i32, from: i32, to: i32| (middle - size / 2).min(to - size).max(from);
    let x = inside(i32::midpoint(rc.left, rc.right), w, work.left, work.right);
    (x, inside(i32::midpoint(rc.top, rc.bottom), h, work.top, work.bottom))
}

unsafe fn run(details: &str, over: Option<HWND>) {
    let hinst = GetModuleHandleW(None).unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: size_u32::<WNDCLASSEXW>(),
        lpfnWndProc: Some(proc),
        hInstance: hinst.into(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
        lpszClassName: CLASS,
        ..Default::default()
    };
    // Fails harmlessly the second time.
    RegisterClassExW(&raw const wc);
    let dpi = GetDpiForSystem().cast_signed();
    let px = |v: i32| v * dpi / 96;
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let work = work_area(over);
    // On a small or strongly scaled screen the list of details gets shorter (40: the title bar).
    let height = work.map_or(HEIGHT, |r| HEIGHT.min((r.bottom - r.top) * 96 / dpi - 40).max(MIN_HEIGHT));
    let mut rc = RECT { left: 0, top: 0, right: px(WIDTH), bottom: px(height) };
    let _ = AdjustWindowRectEx(&raw mut rc, style, false, WINDOW_EX_STYLE(0));
    let size = (rc.right - rc.left, rc.bottom - rc.top);
    let at = place(over, work, size.0, size.1);
    let plain = WINDOW_EX_STYLE(0);
    let Ok(hwnd) =
        CreateWindowExW(plain, CLASS, TITLE, style, at.0, at.1, size.0, size.1, None, None, Some(hinst.into()), None)
    else {
        return;
    };
    let icons = [(ICON_SMALL, make_icon(16)), (ICON_BIG, make_icon(32))];
    for (which, icon) in icons {
        SendMessageW(hwnd, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(icon.0 as isize)));
    }
    let font = message_font();
    let child = |class: PCWSTR, text: &str, ex: WINDOW_EX_STYLE, style: u32, (y, h): (i32, i32), id: i32| {
        let (x, w) = match id {
            ID_SEND | ID_SAVE => (12, 104),
            ID_ABOUT_SEND | ID_ABOUT_SAVE => (128, WIDTH - 140),
            _ => (12, WIDTH - 24),
        };
        let style = WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style);
        let menu = Some(HMENU(id as isize as *mut _));
        let c =
            CreateWindowExW(ex, class, &wide(text), style, px(x), px(y), px(w), px(h), Some(hwnd), menu, None, None);
        let c = c.unwrap_or_default();
        set_font(c, font);
        c
    };
    let edit_style = ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_VSCROLL.0 | WS_TABSTOP.0;
    child(w!("STATIC"), QUESTION, plain, 0, (10, 34), ID_QUESTION);
    let answer = child(w!("EDIT"), "", WS_EX_CLIENTEDGE, edit_style, (48, 84), ID_ANSWER);
    SendMessageW(answer, EM_SETLIMITTEXT, Some(WPARAM(send::MAX_ANSWER)), None);
    child(
        w!("STATIC"),
        "Also in the report. You can change or delete any line:",
        plain,
        0,
        (142, 18),
        ID_DETAILS_TITLE,
    );
    let edit = child(w!("EDIT"), "", WS_EX_CLIENTEDGE, edit_style, (162, height - 332), ID_DETAILS);
    SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(send::MAX_TEXT - 4 * send::MAX_ANSWER)), None);
    let _ = SetWindowTextW(edit, &wide(details));
    // The two choices, each with what it does next to it.
    let button = |text, y, id| child(w!("BUTTON"), text, plain, WS_TABSTOP.0, (y, 28), id);
    if send::configured() {
        button("Send", height - 156, ID_SEND);
        child(w!("STATIC"), ABOUT_SEND, plain, 0, (height - 158, 50), ID_ABOUT_SEND);
    }
    button("Save as file", height - 94, ID_SAVE);
    child(w!("STATIC"), ABOUT_SAVE, plain, 0, (height - 96, 50), ID_ABOUT_SAVE);
    child(w!("STATIC"), START_NOTE, plain, 0, (height - 32, 20), ID_NOTE);
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(Some(answer));

    let mut msg = MSG::default();
    while GetMessageW(&raw mut msg, None, 0, 0).as_bool() {
        // The text fields would take Tab as text.
        if msg.message == WM_KEYDOWN && msg.wParam.0 == usize::from(VK_TAB.0) {
            if let Ok(next) = GetNextDlgTabItem(hwnd, Some(GetFocus()), GetKeyState(i32::from(VK_SHIFT.0)) < 0) {
                let _ = SetFocus(Some(next));
            }
        } else if !IsDialogMessageW(hwnd, &raw const msg).as_bool() {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
    let _ = DeleteObject(font.into());
    for (_, icon) in icons {
        let _ = DestroyIcon(icon);
    }
}

unsafe fn set_font(control: HWND, font: HFONT) {
    SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
}

unsafe fn control(hwnd: HWND, id: i32) -> HWND {
    GetDlgItem(Some(hwnd), id).unwrap_or_default()
}

unsafe fn set_text(hwnd: HWND, id: i32, text: &str) {
    let _ = SetWindowTextW(control(hwnd, id), &wide(text));
}

unsafe fn text(hwnd: HWND, id: i32) -> String {
    let c = control(hwnd, id);
    let mut buf = vec![0u16; usize::try_from(GetWindowTextLengthW(c)).unwrap_or(0) + 1];
    let n = usize::try_from(GetWindowTextW(c, &mut buf)).unwrap_or(0);
    String::from_utf16_lossy(&buf[..n]).replace("\r\n", "\n")
}

/// A Yes/No question; No is the default.
unsafe fn ask(hwnd: HWND, question: PCWSTR) -> bool {
    MessageBoxW(Some(hwnd), question, TITLE, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES
}

/// The report as the texts now stand. Asks first when nothing says what doesn't work; `None`: the user
/// wants to write it.
unsafe fn report(hwnd: HWND) -> Option<String> {
    let answer = text(hwnd, ID_ANSWER);
    let question =
        w!("You haven't written what doesn't work. Without that, the report helps much less.\n\nContinue anyway?");
    if answer.trim().is_empty() && !ask(hwnd, question) {
        let _ = SetFocus(Some(control(hwnd, ID_ANSWER)));
        return None;
    }
    Some(send::compose(&answer, &text(hwnd, ID_DETAILS)))
}

unsafe fn save(hwnd: HWND) {
    let Some(report) = report(hwnd) else { return };
    match save_report(&report.replace('\n', "\r\n")) {
        Ok(name) => {
            crate::log::line("report saved");
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, SAVED);
            set_text(hwnd, ID_NOTE, &format!("Saved as {name}. Explorer shows the file. Nothing was sent."));
        }
        Err(e) => set_text(hwnd, ID_NOTE, &format!("Not saved: {e}")),
    }
}

/// Send the report on another thread: a slow connection must not freeze the window.
unsafe fn start_sending(hwnd: HWND) {
    let Some(report) = report(hwnd) else { return };
    lock(hwnd, true);
    set_text(hwnd, ID_NOTE, "Sending...");
    // HWND is not Send; pass the raw value.
    let raw = hwnd.0 as usize;
    std::thread::spawn(move || {
        let result = Box::into_raw(Box::new(send::send(&report)));
        let posted = PostMessageW(Some(HWND(raw as *mut _)), WM_APP_SENT, WPARAM(0), LPARAM(result as isize));
        if posted.is_err() {
            // The window was closed meanwhile.
            drop(Box::from_raw(result));
        }
    });
}

/// While sending, neither the texts nor the buttons can be used.
unsafe fn lock(hwnd: HWND, on: bool) {
    for id in [ID_ANSWER, ID_DETAILS] {
        SendMessageW(control(hwnd, id), EM_SETREADONLY, Some(WPARAM(usize::from(on))), None);
    }
    for id in [ID_SEND, ID_SAVE] {
        let _ = EnableWindow(control(hwnd, id), !on);
    }
}

unsafe fn on_sent(hwnd: HWND, result: Result<String, String>) {
    match result {
        Ok(code) => {
            crate::log::line("report sent");
            let sent = send::compose(&text(hwnd, ID_ANSWER), &text(hwnd, ID_DETAILS)).replace('\n', "\r\n");
            set_text(hwnd, ID_QUESTION, "Thank you, the report was sent.");
            let answer = format!(
                "Your code: {code}\r\n\r\nThe developer can't answer you, because the report doesn't say who you are. \
                 If you want an answer, open an issue at {}/issues and write this code in it.",
                env!("CARGO_PKG_REPOSITORY")
            );
            set_text(hwnd, ID_ANSWER, &answer);
            set_text(hwnd, ID_DETAILS_TITLE, "This was sent:");
            set_text(hwnd, ID_DETAILS, &sent);
            set_text(hwnd, ID_NOTE, &format!("Sent. Your code: {code}"));
            set_text(hwnd, ID_SEND, "Close");
            for id in [ID_ABOUT_SEND, ID_SAVE, ID_ABOUT_SAVE] {
                let _ = ShowWindow(control(hwnd, id), SW_HIDE);
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, SENT);
            let _ = EnableWindow(control(hwnd, ID_SEND), true);
            let _ = SetFocus(Some(control(hwnd, ID_SEND)));
        }
        Err(e) => {
            crate::log::line(&format!("report not sent: {e}"));
            lock(hwnd, false);
            set_text(hwnd, ID_NOTE, &format!("Not sent: {e}."));
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
    match msg {
        // Low word: the control's id, high word 0: clicked.
        WM_COMMAND if wp.0 == ID_SAVE as usize => {
            save(hwnd);
            LRESULT(0)
        }
        WM_COMMAND if wp.0 == ID_SEND as usize => {
            if state == SENT {
                let _ = DestroyWindow(hwnd);
            } else {
                start_sending(hwnd);
            }
            LRESULT(0)
        }
        // Changed after saving: closing would lose something again.
        WM_COMMAND if wp.0 >> 16 == EN_CHANGE && state == SAVED => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            LRESULT(0)
        }
        // Escape (IDCANCEL) must not throw away what was typed.
        WM_COMMAND => LRESULT(0),
        WM_CLOSE => {
            let typed = state == 0 && !text(hwnd, ID_ANSWER).trim().is_empty();
            if !typed || ask(hwnd, w!("Close without sending or saving? What you wrote will be lost.")) {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_SENT => {
            on_sent(hwnd, *Box::from_raw(lp.0 as *mut Result<String, String>));
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            SetBkMode(HDC(wp.0 as *mut _), TRANSPARENT);
            LRESULT(GetSysColorBrush(COLOR_BTNFACE).0 as isize)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
