//! Keeps the XAML diagnostics from creating their composition-diagnostics
//! component in explorer.exe.
//!
//! That component rebuilds a process-wide visual tree walker without locking
//! whenever a DirectComposition visual is added, and explorer has several UI
//! threads adding visuals, so it can corrupt the heap. Only element mutations
//! are needed here, and those come from another code path.
//!
//! `XamlDiagnostics::CreateCompVisualDiag` skips the component when
//! `HKLM\Software\Microsoft\XAML\Debug\DisableCompositionDiag` is 1.
//! Windows.UI.Xaml.dll reads that value exactly once, from inside
//! `AdviseVisualTreeChange`. So while advising, two imports of
//! Windows.UI.Xaml.dll are made to answer that read affirmatively (same trick
//! as the Taskbar Styler mod), and the real registry is left alone.

use std::cell::Cell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use windows::Win32::Foundation::HMODULE;
use windows_core::w;

use crate::iat::{self, Hook};

type RegOpenKeyExWFn = unsafe extern "system" fn(isize, *const u16, u32, u32, *mut isize) -> i32;
type RegQueryValueExWFn =
    unsafe extern "system" fn(isize, *const u16, *mut u32, *mut u32, *mut u8, *mut u32) -> i32;

const HKEY_LOCAL_MACHINE: isize = 0x8000_0002;
const ERROR_SUCCESS: i32 = 0;
const ERROR_MORE_DATA: i32 = 234;
const REG_DWORD: u32 = 4;

static ORIGINAL_OPEN: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_QUERY: AtomicUsize = AtomicUsize::new(0);
static HOOKS: Mutex<Option<(Hook, Hook)>> = Mutex::new(None);

thread_local! {
    /// Set only while `AdviseVisualTreeChange` runs on the current thread.
    static FAKING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with the registry answers faked on the current thread.
pub fn while_faking<R>(f: impl FnOnce() -> R) -> R {
    FAKING.with(|cell| cell.set(true));
    let result = f();
    FAKING.with(|cell| cell.set(false));
    result
}

/// Installs the hooks on the registry imports of `xaml_module`.
///
/// # Safety
/// `xaml_module` must be the loaded Windows.UI.Xaml.dll.
pub unsafe fn install(xaml_module: HMODULE) -> bool {
    let mut hooks = crate::lock(&HOOKS);
    if hooks.is_some() {
        return true;
    }

    let open: RegOpenKeyExWFn = open_hook;
    let Some(hook_open) = iat::hook(xaml_module, "RegOpenKeyExW", open as *mut c_void) else {
        crate::log_warn!("compdiag: Windows.UI.Xaml.dll has no RegOpenKeyExW import; composition diagnostics stay enabled");
        return false;
    };
    ORIGINAL_OPEN.store(hook_open.original() as usize, Ordering::SeqCst);

    let query: RegQueryValueExWFn = query_hook;
    let Some(hook_query) = iat::hook(xaml_module, "RegQueryValueExW", query as *mut c_void) else {
        crate::log_warn!("compdiag: Windows.UI.Xaml.dll has no RegQueryValueExW import; composition diagnostics stay enabled");
        hook_open.remove();
        return false;
    };
    ORIGINAL_QUERY.store(hook_query.original() as usize, Ordering::SeqCst);

    *hooks = Some((hook_open, hook_query));
    crate::log_info!("compdiag: registry imports of Windows.UI.Xaml.dll hooked");
    true
}

/// Undoes the hooks. No-op if they aren't installed.
///
/// # Safety
/// No other thread may be inside either hooked function.
pub unsafe fn remove() {
    let mut hooks = crate::lock(&HOOKS);
    if let Some((open, query)) = hooks.take() {
        open.remove();
        query.remove();
    }
}

fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

fn is_faking() -> bool {
    FAKING.with(|cell| cell.get())
}

unsafe extern "system" fn open_hook(hkey: isize, subkey: *const u16, options: u32, sam: u32, result: *mut isize) -> i32 {
    let original: RegOpenKeyExWFn = std::mem::transmute(ORIGINAL_OPEN.load(Ordering::SeqCst));
    let status = original(hkey, subkey, options, sam, result);
    if status != ERROR_SUCCESS
        || !is_faking()
        || hkey != HKEY_LOCAL_MACHINE
        || subkey.is_null()
        || !wide_to_string(subkey).eq_ignore_ascii_case("Software\\Microsoft\\XAML\\Debug")
    {
        return status;
    }
    // The key usually doesn't exist and the value is only queried when the key
    // opens, so hand out a key that does exist.
    crate::log_info!("compdiag: substituting the XAML debug key");
    original(hkey, w!("Software\\Microsoft").as_ptr(), options, sam, result)
}

unsafe extern "system" fn query_hook(
    hkey: isize,
    value_name: *const u16,
    reserved: *mut u32,
    value_type: *mut u32,
    data: *mut u8,
    data_size: *mut u32,
) -> i32 {
    let original: RegQueryValueExWFn = std::mem::transmute(ORIGINAL_QUERY.load(Ordering::SeqCst));
    if !is_faking() || value_name.is_null() || !wide_to_string(value_name).eq_ignore_ascii_case("DisableCompositionDiag") {
        return original(hkey, value_name, reserved, value_type, data, data_size);
    }

    crate::log_info!("compdiag: reporting DisableCompositionDiag as set");
    if !value_type.is_null() {
        *value_type = REG_DWORD;
    }
    let size = std::mem::size_of::<u32>() as u32;
    if !data.is_null() && (data_size.is_null() || *data_size < size) {
        if !data_size.is_null() {
            *data_size = size;
        }
        return ERROR_MORE_DATA;
    }
    if !data.is_null() {
        *(data as *mut u32) = 1;
    }
    if !data_size.is_null() {
        *data_size = size;
    }
    ERROR_SUCCESS
}
