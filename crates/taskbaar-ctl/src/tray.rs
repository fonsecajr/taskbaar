//! The watcher's icon in the notification area, with the settings menu.
//!
//! A click on the icon opens a menu of what the user most often changes:
//! the speed of the wheel, the running programs first, following the active
//! window, the wheel inverted, the settings file itself, and whether Taskbaar
//! starts with Windows. A choice among the first ones is written to
//! `config.toml` (see `settings`), which the mod rereads on its own: nothing
//! restarts. Starting with Windows is Windows' own to keep (see `autostart`).
//!
//! The icon lives on a thread of its own, with a hidden window for its
//! messages. When explorer.exe starts over, the notification area is new and
//! empty: Windows says so to every top-level window (`TaskbarCreated`), and
//! the icon is put back.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::OnceLock;
use std::thread::JoinHandle;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuRadioItem, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    CreateIconIndirect, DispatchMessageW, GetCursorPos, HICON, ICONINFO, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage, HMENU, IDI_APPLICATION,
    MF_BYCOMMAND, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, SW_SHOWNORMAL, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_DESTROY, WM_LBUTTONUP, WM_NULL,
    WM_RBUTTONUP, WNDCLASSW,
};

use crate::{
    autostart,
    settings::{self, Choice, SPEEDS},
};

/// The message the icon sends its window.
const CALLBACK: u32 = WM_APP + 1;

/// The menu's commands.
const SPEED: usize = 100;
const RUNNING_FIRST: usize = 110;
const FOLLOW_ACTIVE: usize = 111;
const INVERT: usize = 112;
const START_WITH_WINDOWS: usize = 113;
const OPEN: usize = 120;

/// What the menu says of each speed.
const SPEED_NAMES: [PCWSTR; 3] = [w!("Slow"), w!("Medium"), w!("Fast")];

/// The icon's window, as an `HWND`: 0 while there is none.
static WINDOW: AtomicIsize = AtomicIsize::new(0);

/// The message Windows sends when the notification area is made anew.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// Puts the icon up, on a thread of its own.
pub fn start() -> Option<JoinHandle<()>> {
    std::thread::Builder::new().name("tray".into()).spawn(run).ok()
}

/// Takes the icon down and waits for its thread.
pub fn stop(thread: Option<JoinHandle<()>>) {
    let window = WINDOW.load(Ordering::Acquire);
    if window != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    if let Some(thread) = thread {
        let _ = thread.join();
    }
}

fn run() {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Release);
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: w!("Taskbaar.Tray"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // A hidden top-level window, not a message-only one: those don't hear
        // that the notification area was made anew.
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("Taskbaar.Tray"),
            w!("Taskbaar"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        );
        let Ok(window) = window else {
            crate::watch::say("tray: no window for the icon");
            return;
        };
        WINDOW.store(window.0 as isize, Ordering::Release);
        add_icon(window);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        WINDOW.store(0, Ordering::Release);
    }
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: CALLBACK,
        hIcon: icon(),
        ..Default::default()
    };
    for (slot, unit) in data.szTip.iter_mut().zip("Taskbaar: scrolling taskbar".encode_utf16()) {
        *slot = unit;
    }
    data
}

/// How many pixels a side the «T» is drawn with: the notification area
/// shrinks it to its own size (16 to 32, by the display's scale).
const ICON_SIDE: usize = 32;

/// The «T» (see `glyph`), made once; Windows' plain program icon if that fails.
fn icon() -> HICON {
    static ICON: OnceLock<isize> = OnceLock::new();
    let made = *ICON.get_or_init(|| unsafe {
        let pixels = crate::glyph::t_pixels(ICON_SIDE);
        let side = ICON_SIDE as i32;
        let color = CreateBitmap(side, side, 1, 32, Some(pixels.as_ptr().cast()));
        // All zero: with colour that carries its own alpha, the mask only has to be there.
        let mask_bits = [0u8; ICON_SIDE * ICON_SIDE / 8];
        let mask = CreateBitmap(side, side, 1, 1, Some(mask_bits.as_ptr().cast()));
        let info = ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.map(|icon| icon.0 as isize).unwrap_or(0)
    });
    if made != 0 {
        HICON(made as *mut _)
    } else {
        unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default()
    }
}

fn add_icon(window: HWND) {
    if !unsafe { Shell_NotifyIconW(NIM_ADD, &icon_data(window)) }.as_bool() {
        crate::watch::say("tray: the icon can't be added (no notification area yet?)");
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        CALLBACK if matches!(lparam.0 as u32, WM_RBUTTONUP | WM_LBUTTONUP) => {
            show_menu(window);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(window);
            LRESULT(0)
        }
        _ if message != 0 && message == TASKBAR_CREATED.load(Ordering::Acquire) => {
            add_icon(window);
            LRESULT(0)
        }
        _ => DefWindowProcW(window, message, wparam, lparam),
    }
}

/// The settings file as it is now: empty when there is none.
fn read() -> String {
    settings::path().and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default()
}

fn item(menu: HMENU, id: usize, text: PCWSTR, checked: bool) {
    let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
    unsafe {
        let _ = AppendMenuW(menu, flags, id, text);
    }
}

unsafe fn show_menu(window: HWND) {
    let shown = settings::shown(&read());
    let (Ok(menu), Ok(speeds)) = (CreatePopupMenu(), CreatePopupMenu()) else {
        return;
    };
    for (index, name) in SPEED_NAMES.iter().enumerate() {
        item(speeds, SPEED + index, *name, false);
    }
    if let Some(index) = shown.speed {
        let (first, last) = (SPEED as u32, (SPEED + SPEEDS.len() - 1) as u32);
        let _ = CheckMenuRadioItem(speeds, first, last, (SPEED + index) as u32, MF_BYCOMMAND.0);
    }
    let _ = AppendMenuW(menu, MF_POPUP, speeds.0 as usize, w!("Wheel speed"));
    item(menu, RUNNING_FIRST, w!("Running apps first"), shown.running_first);
    item(menu, FOLLOW_ACTIVE, w!("Follow the active window"), shown.follow_active);
    item(menu, INVERT, w!("Invert the wheel"), shown.invert);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(menu, START_WITH_WINDOWS, w!("Start with Windows"), autostart::on());
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    item(menu, OPEN, w!("Open config.toml"), false);

    let mut point = POINT::default();
    let _ = GetCursorPos(&mut point);
    // Without the window in front the menu wouldn't close when clicked away.
    let _ = SetForegroundWindow(window);
    let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, point.x, point.y, None, window, None).0 as usize;
    let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(menu);
    choose(chosen);
}

fn choose(id: usize) {
    let choice = match id {
        id if (SPEED..SPEED + SPEEDS.len()).contains(&id) => Choice::Speed(id - SPEED),
        RUNNING_FIRST => Choice::RunningFirst,
        FOLLOW_ACTIVE => Choice::FollowActive,
        INVERT => Choice::Invert,
        START_WITH_WINDOWS => return start_with_windows(),
        OPEN => return open(),
        _ => return,
    };
    let Some(path) = settings::path() else {
        return;
    };
    let text = settings::apply(&read(), choice);
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, text));
    match written {
        Ok(()) => crate::watch::say(&format!("tray: {choice:?} written to {}", path.display())),
        Err(err) => crate::watch::say(&format!("tray: {} can't be written: {err}", path.display())),
    }
}

/// Turns the start-with-Windows option the other way round. The menu shows
/// the option as it is the next time it opens, so what became of it is only
/// noted.
fn start_with_windows() {
    let told = if autostart::on() {
        autostart::turn_off()
    } else {
        autostart::installed()
            .ok_or_else(|| String::from("this program isn't an installed copy of any build; run `taskbaar-ctl install`"))
            .and_then(|watcher| autostart::turn_on(&autostart::command(&watcher)))
    };
    let told = match told {
        Ok(told) => told,
        Err(err) => format!("start with Windows: not changed ({err})"),
    };
    crate::watch::say(&format!("tray: {told}"));
}

/// Opens the settings file in Notepad: a `.toml` may have nothing else to open it.
fn open() {
    let Some(path) = settings::path() else {
        return;
    };
    if !path.exists() {
        let _ = path.parent().map(std::fs::create_dir_all);
        let _ = std::fs::write(&path, "");
    }
    let wide: Vec<u16> = format!("\"{}\"", path.display()).encode_utf16().chain(Some(0)).collect();
    unsafe {
        ShellExecuteW(None, w!("open"), w!("notepad.exe"), PCWSTR(wide.as_ptr()), PCWSTR::null(), SW_SHOWNORMAL);
    }
}
