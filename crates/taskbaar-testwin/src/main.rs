//! Test windows for the taskbar.
//!
//! Opens small windows off-screen, each with a taskbar button of its own,
//! without taking the focus or showing anything: a way to make the taskbar's
//! list of buttons grow and shrink on cue, for testing the mod. Each window
//! claims an application ID of its own, or the taskbar would group them all
//! under one button.
//!
//!   taskbaar-testwin [count] [seconds] [--stagger <ms>]
//!
//! `count` windows open one after another, `stagger` milliseconds apart
//! (default 200), stay for `seconds` (default 10) and close. The program
//! exits when they are gone.

use std::time::{Duration, Instant};

use windows::core::{w, GUID, PWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, PROPERTYKEY, WPARAM};
use windows::Win32::System::Com::{CoTaskMemAlloc, StructuredStorage};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, LoadCursorW,
    MsgWaitForMultipleObjects, PeekMessageW, QS_ALLINPUT, RegisterClassExW, ShowWindow,
    SW_SHOWNOACTIVATE, TranslateMessage, MSG, PM_REMOVE,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW, WNDCLASSEXW,
};

struct Settings {
    count: i32,
    seconds: u64,
    stagger_millis: u64,
}

fn main() {
    let settings = match parse(std::env::args().skip(1)) {
        Ok(settings) => settings,
        Err(usage) => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    };
    let windows = Windows::open(&settings);
    if windows.handles.is_empty() {
        eprintln!("taskbaar-testwin: no window could be created");
        std::process::exit(1);
    }
    println!("{} test window(s) were open for {} s", windows.handles.len(), settings.seconds);
}

fn parse(arguments: impl Iterator<Item = String>) -> Result<Settings, String> {
    const USAGE: &str = "usage: taskbaar-testwin [count] [seconds] [--stagger <ms>]";
    let mut settings = Settings { count: 3, seconds: 10, stagger_millis: 200 };
    let mut positional = 0;
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        if argument == "--stagger" || argument.starts_with("--stagger=") {
            let value = if argument == "--stagger" { arguments.next() } else { Some(argument[10..].to_string()) };
            settings.stagger_millis = value.and_then(|value| value.parse().ok()).filter(|ms| *ms <= 60_000).ok_or(USAGE)?;
        } else {
            let Ok(number) = argument.parse::<u64>() else {
                return Err(USAGE.into());
            };
            match positional {
                0 => settings.count = number.min(500) as i32,
                1 => settings.seconds = number.min(3600),
                _ => return Err(USAGE.into()),
            }
            positional += 1;
        }
    }
    if settings.count == 0 || settings.seconds == 0 {
        return Err(USAGE.into());
    }
    Ok(settings)
}

struct Windows {
    handles: Vec<HWND>,
    instance: HINSTANCE,
}

impl Drop for Windows {
    fn drop(&mut self) {
        for handle in &self.handles {
            unsafe {
                let _ = DestroyWindow(*handle);
            }
        }
        // Lets the taskbar hear that they are gone.
        pump(Duration::from_millis(300));
    }
}

impl Windows {
    /// Opens the windows one after another, each followed by a pause so the
    /// taskbar deals with them one at a time, then waits.
    fn open(settings: &Settings) -> Windows {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.expect("no module handle").into();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_procedure),
            hInstance: instance,
            hCursor: unsafe { LoadCursorW(None, windows::Win32::UI::WindowsAndMessaging::IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: w!("TaskbaarTestWindow"),
            ..Default::default()
        };
        unsafe {
            let _ = RegisterClassExW(&class);
        }

        let mut windows = Windows { handles: Vec::new(), instance };
        let pause = Duration::from_millis(settings.stagger_millis);
        for index in 1..=settings.count {
            if let Some(handle) = windows.create(index, settings.count) {
                windows.handles.push(handle);
            }
            pump(pause);
        }
        pump(Duration::from_secs(settings.seconds));
        windows
    }

    /// One window, off-screen, that can't be activated: the taskbar lists it,
    /// and nothing of it is ever seen.
    fn create(&self, index: i32, count: i32) -> Option<HWND> {
        let title: Vec<u16> = format!("Taskbaar test {index}/{count}").encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
                w!("TaskbaarTestWindow"),
                windows::core::PCWSTR(title.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                -8000,
                -8000,
                200,
                120,
                None,
                None,
                Some(self.instance),
                None,
            )
            .ok()?
        };
        // Before the taskbar hears of the window, which is when it's shown.
        stand_apart(handle, index);
        unsafe {
            let _ = ShowWindow(handle, SW_SHOWNOACTIVATE);
        }
        Some(handle)
    }
}

/// `PKEY_AppUserModelID`: the windows crate of this version doesn't ship it.
const PKEY_APPUSERMODELID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c_2855_9f79_4b39_a8d0_e1d4_2de1_d5f3),
    pid: 5,
};

/// Gives the window a button of its own: without this the taskbar groups all
/// the program's windows under one.
fn stand_apart(handle: HWND, index: i32) {
    // The value is a string the variant owns, as `InitPropVariantFromStringAlloc` would make.
    let id: Vec<u16> = format!("Taskbaar.TestWindow.{index}").encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(handle) else {
            return;
        };
        let copy = CoTaskMemAlloc(id.len() * 2).cast::<u16>();
        if copy.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(id.as_ptr(), copy, id.len());
        let mut value = StructuredStorage::PROPVARIANT::default();
        // The explicit dereference is what makes the compiler look past the union.
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_LPWSTR;
        inner.Anonymous.pwszVal = PWSTR(copy);
        // The store keeps a copy of its own; this one is let go below.
        let _ = store.SetValue(&PKEY_APPUSERMODELID, &value);
        let _ = store.Commit();
        let _ = StructuredStorage::PropVariantClear(&mut value);
    }
}

unsafe extern "system" fn window_procedure(handle: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    DefWindowProcW(handle, message, wparam, lparam)
}

/// Answers the windows' messages for `how_long`.
fn pump(how_long: Duration) {
    let until = Instant::now() + how_long;
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        unsafe {
            MsgWaitForMultipleObjects(None, false, left.as_millis().min(u32::MAX as u128) as u32, QS_ALLINPUT);
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}
