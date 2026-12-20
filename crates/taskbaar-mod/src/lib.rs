//! Taskbaar's mod: the part that runs inside explorer.exe and makes the
//! Windows 11 taskbar scroll.
//!
//! Loading it (with `taskbaar-ctl inject`) does three things:
//!
//! 1. `TaskbaarStart` registers a XAML diagnostics consumer
//!    (`InitializeXamlDiagnosticsEx`), which makes XAML create the TAP object
//!    served by this DLL's `DllGetClassObject` and call `SetSite` on it.
//! 2. The TAP registers a tree-change callback, so every element added to any
//!    XAML tree in explorer is reported, on the XAML UI thread that owns it.
//! 3. From those reports the taskbar's item repeater is found and its layout
//!    is intercepted (see `layout`).
//!
//! Rules for everything in this crate:
//! - nothing may panic across an FFI boundary (`guard`/`guard_xaml` catch
//!   everything, and back the mod off when it happens);
//! - nothing runs under the loader lock (`DllMain` is empty);
//! - nothing is released from a static or thread-local (see `kept`);
//! - the safe-mode flag makes the mod inert (`safe`);
//! - whatever throws or crashes the host is written down first (`crash`).
//!
//! Logs are in `%LOCALAPPDATA%\Taskbaar`: `mod.log` is the mod's own,
//! `crash.log` what the host did wrong.

#![allow(non_snake_case)]

mod arrows;
mod bounds;
mod compdiag;
mod config;
mod crash;
mod flow;
mod host;
mod iat;
mod input;
mod kept;
mod layout;
#[macro_use]
mod log;
mod probe;
mod release;
mod safe;
mod tap;
mod taskbar;
mod watcher;
mod winui;
mod xaml;
mod xamlom;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use windows::Win32::Foundation::{
    E_FAIL, E_NOTIMPL, ERROR_ALREADY_EXISTS, ERROR_UNHANDLED_EXCEPTION, HINSTANCE, HMODULE, S_FALSE, S_OK,
};
use windows_core::{GUID, HRESULT};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleExW, GetProcAddress, LoadLibraryExW,
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows_core::w;

use crate::tap::CLSID_TASKBAAR_TAP;
use crate::watcher::FLAGS;

const ERROR_NOT_FOUND: u32 = 1168;

type PanicHook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync + 'static>;

/// A mutex that keeps working after a panic poisoned it.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Runs `f`, turning a panic into a logged error, the safe-mode flag and a
/// failing HRESULT instead of a dead shell. For the exports.
pub fn guard<F: FnOnce() -> HRESULT + std::panic::UnwindSafe>(f: F) -> HRESULT {
    match std::panic::catch_unwind(f) {
        Ok(hr) => hr,
        Err(payload) => {
            let text = safe::panic_text(&*payload);
            log::error(&format!("panic: {text}"));
            log_backtrace();
            safe::enter(&format!("panic inside the host: {text}"));
            deactivate();
            HRESULT::from_win32(ERROR_UNHANDLED_EXCEPTION.0)
        }
    }
}

/// The same, for the code XAML calls into (tree changes). An error HRESULT is
/// swallowed there where it would stop the notifications.
pub fn guard_xaml<F: FnOnce() -> HRESULT + std::panic::UnwindSafe>(f: F) -> HRESULT {
    match std::panic::catch_unwind(f) {
        Ok(hr) => hr,
        Err(payload) => {
            let text = safe::panic_text(&*payload);
            log::error(&format!("panic in a XAML callback: {text}"));
            log_backtrace();
            safe::enter(&format!("panic inside the host: {text}"));
            // Not from here: this is a XAML UI thread, possibly inside a tree walk.
            static BACKING_OFF: AtomicBool = AtomicBool::new(false);
            if !BACKING_OFF.swap(true, Ordering::SeqCst) {
                std::thread::spawn(|| {
                    std::thread::sleep(Duration::from_millis(200));
                    deactivate();
                    log::error("backed off: the mod is inert until the host restarts");
                });
            }
            HRESULT::from_win32(ERROR_UNHANDLED_EXCEPTION.0)
        }
    }
}

fn log_backtrace() {
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let backtrace: String = backtrace.chars().take(3000).collect();
    log::error(&format!("backtrace:\n{backtrace}"));
}

type InitializeXamlDiagnosticsExFn = unsafe extern "system" fn(
    end_point_name: *const u16,
    pid: u32,
    dll_xaml_diagnostics: *const u16,
    tap_dll_name: *const u16,
    tap_clsid: *const GUID,
    initialization_data: *const u16,
) -> HRESULT;

#[no_mangle]
extern "system" fn DllMain(_module: HINSTANCE, _reason: u32, _reserved: *mut c_void) -> windows_core::BOOL {
    // Never do anything under the loader lock.
    windows_core::BOOL(1)
}

#[no_mangle]
extern "system" fn DllGetClassObject(rclsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    guard(|| tap::get_class_object(rclsid, riid, ppv))
}

/// The mod unloads only through `TaskbaarStop`, on its own terms.
#[no_mangle]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

/// Called by the controller on a remote thread after the DLL is loaded.
///
/// `mode` bits: 1 when the controller loaded the mod somewhere other than the
/// shell's explorer.exe (a dry run: it only observes and logs, see `host`);
/// 2 for a probe in explorer, which observes the taskbar but hooks nothing.
#[no_mangle]
extern "system" fn TaskbaarStart(mode: u32) -> HRESULT {
    host::set_dry_run(mode & 1 != 0);
    host::set_probe(mode & 2 != 0);
    guard(start)
}

/// Called by the controller on a remote thread to eject the mod.
#[no_mangle]
extern "system" fn TaskbaarStop() -> HRESULT {
    guard(stop)
}

/// Status bits, see `watcher::FLAG_*`.
#[no_mangle]
extern "system" fn TaskbaarStatus() -> u32 {
    FLAGS.load(Ordering::SeqCst)
}

fn start() -> HRESULT {
    // One launch per process, outside dry runs (see `host::claim_launch`).
    // Asked before anything else, so that a second copy leaves the log to the
    // copy at work.
    let claim = (!host::is_dry_run()).then(host::claim_launch).flatten();
    log::init(claim.is_none());
    let mode = match (host::is_dry_run(), host::is_probe()) {
        (true, _) => "dry run",
        (false, true) => "probe: observing only",
        (false, false) => "for real",
    };
    log::info(&format!(
        "=== taskbaar-mod {} starting in {} (pid {}), {mode} ===",
        env!("CARGO_PKG_VERSION"),
        host::exe(),
        unsafe { GetCurrentProcessId() }
    ));
    let Some(claim) = claim else {
        log::error("diagnostics were already launched in this process, or being launched: a second copy would leave XAML's tree tracking dangling. Restart explorer to attach again.");
        return HRESULT::from_win32(ERROR_ALREADY_EXISTS.0);
    };
    // From here on, whatever throws or crashes the host is written down. The
    // logger takes once; the panic hook is swapped for the mod's the first
    // time only (a start that is tried again must not keep its own hook as
    // "the previous one").
    crash::install();
    if !PANIC_HOOK_SET.swap(true, Ordering::SeqCst) {
        *lock(&PREVIOUS_PANIC_HOOK) = Some(std::panic::take_hook());
        std::panic::set_hook(Box::new(|info| {
            let text = format!("{info}");
            log::error(&format!("panic (hook): {text}"));
        }));
    }

    if safe::is_on() {
        log::info("safe-mode flag present: staying inert (run `taskbaar-ctl safe-mode off` to re-enable)");
        return S_OK;
    }
    let result = launch();
    if result.is_err() && watcher::sites_seen() == 0 {
        // Nothing was launched: the claim goes back, and a later attempt may
        // get through (the taskbar's XAML core may not have been up yet).
        claim.give_up();
    }
    result
}

/// Connects the mod to the XAML cores of this process: the taskbar's tree
/// changes are reported from then on. Nothing is hooked here.
fn launch() -> HRESULT {
    let xaml = match unsafe { LoadLibraryExW(w!("Windows.UI.Xaml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        Ok(module) => module,
        Err(err) => {
            log::error(&format!("can't load Windows.UI.Xaml.dll: {err:?}"));
            return err.code();
        }
    };

    let initialize = unsafe { GetProcAddress(xaml, windows_core::s!("InitializeXamlDiagnosticsEx")) };
    let Some(initialize) = initialize else {
        log::error("Windows.UI.Xaml.dll has no InitializeXamlDiagnosticsEx");
        return E_NOTIMPL;
    };
    let initialize: InitializeXamlDiagnosticsExFn = unsafe { std::mem::transmute(initialize) };

    // Must be in place before the tree changes are advised (see `compdiag`).
    unsafe { compdiag::install(xaml) };

    let location = match module_path() {
        Some(path) => path,
        None => {
            log::error("can't get this module's path");
            return E_FAIL;
        }
    };
    let location: Vec<u16> = location.encode_utf16().chain(std::iter::once(0)).collect();
    let empty: [u16; 1] = [0];

    // Explorer names its XAML diagnostics connections VisualDiagConnection1,
    // VisualDiagConnection2, ... in the order its XAML cores were created,
    // minus the ones already gone. There is one connection per XAML core, and
    // the first is the taskbar's: that is the one the mod watches, and no
    // other (see `watcher`). Each connection is posted on its own, and the
    // next only once this one's diagnostics were created and handed over.
    // The taskbar's own elements come through here even though they are WinUI
    // classes: the in-box Microsoft.UI.Xaml.dll that implements them has no
    // diagnostics of its own and runs on the system XAML's core.
    // XAML creates the TAP through COM, so the thread needs an apartment.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let pid = unsafe { GetCurrentProcessId() };
    let not_found = HRESULT::from_win32(ERROR_NOT_FOUND);
    let mut result = not_found;
    let mut misses = 0;
    for index in 1..=LAST_CONNECTION_TRIED {
        let name: Vec<u16> = format!("VisualDiagConnection{index}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let sites_before = watcher::sites_seen();
        let hr = unsafe {
            initialize(
                name.as_ptr(),
                pid,
                empty.as_ptr(),
                location.as_ptr(),
                &CLSID_TASKBAAR_TAP,
                std::ptr::null(),
            )
        };
        if hr == not_found {
            // A name without a connection costs a swallowed exception inside
            // XAML: past a few in a row there are no more cores.
            misses += 1;
            if misses >= NAMES_WITHOUT_A_CONNECTION {
                break;
            }
            continue;
        }
        misses = 0;
        let connection = String::from_utf16_lossy(&name[..name.len() - 1]);
        log::info(&format!("InitializeXamlDiagnosticsEx({connection}) -> {hr:?}"));
        result = hr;
        if hr.is_ok() {
            let waited = wait_for(|| watcher::sites_seen() > sites_before, SITE_TIMEOUT);
            if !waited {
                log::warn(&format!("{connection}: XAML created no diagnostics to hand over"));
            }
        }
    }
    if com.is_ok() {
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
    if result.is_ok() {
        // Not a store: XAML may already have called back with the site.
        FLAGS.fetch_or(watcher::FLAG_STARTED, Ordering::SeqCst);
    } else if result == not_found {
        log::info("no XAML connection yet: this process's cores aren't up; a later attempt may find them");
    }
    result
}

/// Names are handed out in order, cores come and go, and a process has a
/// handful: this many covers them.
const LAST_CONNECTION_TRIED: u32 = 16;

/// How many names in a row may have no connection before the rest are given up on.
const NAMES_WITHOUT_A_CONNECTION: u32 = 4;

/// How long XAML gets to hand over the site of a connection it accepted.
const SITE_TIMEOUT: Duration = Duration::from_millis(2000);

/// Sleeps in small steps until `done`, or `timeout` goes by: whether it did.
fn wait_for(done: impl Fn() -> bool, timeout: Duration) -> bool {
    let step = Duration::from_millis(5);
    let mut waited = Duration::ZERO;
    while !done() {
        if waited >= timeout {
            return false;
        }
        std::thread::sleep(step);
        waited += step;
    }
    true
}

static PREVIOUS_PANIC_HOOK: Mutex<Option<PanicHook>> = Mutex::new(None);
/// Whether the mod's panic hook is the one in force.
static PANIC_HOOK_SET: AtomicBool = AtomicBool::new(false);

fn stop() -> HRESULT {
    log::info("stopping");
    deactivate();
    PANIC_HOOK_SET.store(false, Ordering::SeqCst);
    if let Some(previous) = lock(&PREVIOUS_PANIC_HOOK).take() {
        std::panic::set_hook(previous);
    }
    log::info("stopped (the module stays loaded until the host restarts)");
    S_OK
}

/// Hooks out, vtables back, no more tree changes: from here the mod is inert
/// until the host restarts. May run on any thread.
fn deactivate() {
    // While the hook is still there to tell their threads: the taskbar would
    // keep the arrows as they last were.
    input::withdraw_arrows();
    input::remove_hook();
    layout::restore_all();
    watcher::shutdown();
    // Inert anyway unless a thread is advising; taking them out leaves Windows.UI.Xaml.dll as it was.
    unsafe { compdiag::remove() };
    FLAGS.store(0, Ordering::SeqCst);
}

/// Full path of this DLL.
fn module_path() -> Option<String> {
    let mut module = HMODULE::default();
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            windows_core::PCWSTR((module_path as *const () as usize) as *mut u16),
            &mut module,
        )
        .ok()?;
    }
    let mut buffer = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(Some(module), &mut buffer) } as usize;
    if len == 0 || len >= buffer.len() {
        return None;
    }
    Some(String::from_utf16_lossy(&buffer[..len]))
}
