//! The watcher: keeps the mod loaded across explorer restarts, with the crash
//! guard.
//!
//! If explorer.exe exits within a minute of an injection three times in ten
//! minutes, the mod is presumed to be the cause: safe-mode is turned on and
//! injecting stops until it's turned off by hand.
//!
//! There is never more than one watcher (it holds a named mutex), and it ends
//! when a named event is set (`stop`), which `install` and `uninstall` do.
//! What it has to say goes to `%LOCALAPPDATA%\Taskbaar\watch.log`: the
//! `taskbaar-watch` program has no console.

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, OpenMutexW, OpenProcess, ReleaseMutex, ResetEvent, SetEvent,
    WaitForSingleObject, EVENT_MODIFY_STATE, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    SYNCHRONIZATION_ACCESS_RIGHTS,
};

use crate::{inject, safe};

/// The `SYNCHRONIZE` access right: what it takes to wait for the watcher's mutex.
const SYNCHRONIZE: SYNCHRONIZATION_ACCESS_RIGHTS = SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000);

/// An explorer.exe that dies sooner than this after an injection counts as a crash.
const CRASH_WINDOW: Duration = Duration::from_secs(60);
const GUARD_WINDOW: Duration = Duration::from_secs(600);
const MAX_CRASHES: usize = 3;

/// How long to wait for a watcher that is on its way out.
const GONE: Duration = Duration::from_secs(5);

/// How long an explorer that just started is given before the mod is first
/// brought into it: its taskbar's XAML core comes up a moment after its window.
const SETTLE: Duration = Duration::from_secs(3);

/// How often, and for how long, the mod is brought into an explorer that keeps
/// refusing it.
const RETRY_EVERY: Duration = Duration::from_millis(500);
const RETRIES: u32 = 40;

/// The name the running watcher holds: one watcher at a time.
const INSTANCE: PCWSTR = w!("Local\\Taskbaar.Watch");

/// The name whose event, once set, has the watcher end.
const STOP: PCWSTR = w!("Local\\Taskbaar.Watch.Stop");

pub fn run() -> u32 {
    let dll = match crate::resolve_dll(&[]) {
        Ok(dll) => dll,
        Err(err) => {
            say(&format!("error: {err}"));
            return 1;
        }
    };
    let Some(instance) = hold(INSTANCE) else {
        return 0;
    };
    let stop = match unsafe { CreateEventW(None, true, false, STOP) } {
        Ok(stop) => stop,
        Err(err) => {
            say(&format!("error: can't make the event a watcher is told to stop by: {err}"));
            return 1;
        }
    };
    // Left set by an earlier `uninstall`: this watcher is starting over.
    unsafe {
        let _ = ResetEvent(stop);
    }
    say(&format!("watching explorer.exe; injecting {}", dll.display()));
    tidy();
    // The settings menu, in the notification area, for as long as this runs.
    let tray = crate::tray::start();

    let mut crashes: Vec<Instant> = Vec::new();

    loop {
        if safe::is_on() {
            // Stay alive so the mod comes back once the flag is removed.
            if rest(&stop, Duration::from_secs(5)) {
                break;
            }
            continue;
        }

        let Some(pid) = alive_shell() else {
            if rest(&stop, Duration::from_millis(500)) {
                break;
            }
            continue;
        };
        let Ok(process) = open_for_wait(pid) else {
            if rest(&stop, Duration::from_millis(500)) {
                break;
            }
            continue;
        };

        // An explorer that dies within the crash window of its injection counts
        // against the mod; one that was injected earlier doesn't.
        let long_ago = Instant::now() - CRASH_WINDOW - Duration::from_secs(1);
        let injected_at = match inject::call_export(pid, "TaskbaarStatus", None, &dll) {
            Ok(Some(_)) => long_ago,
            Ok(None) if inject::mod_loaded(pid).unwrap_or(false) => {
                // Another copy of the mod is at work in this explorer (a
                // build of it staged under another name): it stays the one.
                say(&format!("explorer.exe pid {pid} has another copy of the mod loaded: not injected"));
                long_ago
            }
            Ok(None) => {
                // Explorer's first moments have no XAML core for the mod to
                // connect to: give the taskbar time to be up before trying.
                let settled = rest(&stop, SETTLE);
                if settled {
                    long_ago
                } else {
                    let started = Instant::now();
                    inject_with_retry(&dll, pid);
                    started
                }
            }
            Err(err) => {
                // Another build's files are there under this name: the one
                // loaded stays until this explorer ends.
                say(&format!("explorer.exe pid {pid} keeps the build it has for now ({err})"));
                long_ago
            }
        };

        let ended = wait(process, &stop);
        unsafe {
            let _ = CloseHandle(process);
        }
        if told(&stop) {
            break;
        }
        if !ended {
            if rest(&stop, Duration::from_secs(1)) {
                break;
            }
            continue;
        }
        // Whatever was loaded in that explorer is free now.
        tidy();

        let lifetime = injected_at.elapsed();
        if lifetime < CRASH_WINDOW {
            crashes.push(Instant::now());
            say(&format!("explorer.exe pid {pid} exited {:.1}s after the injection", lifetime.as_secs_f32()));
            crashes.retain(|at| at.elapsed() < GUARD_WINDOW);
            if crashes.len() >= MAX_CRASHES {
                let reason = format!(
                    "explorer.exe exited within {}s of the injection {} times in {} minutes",
                    CRASH_WINDOW.as_secs(),
                    crashes.len(),
                    GUARD_WINDOW.as_secs() / 60
                );
                safe::enter(&reason);
                say(&format!("safe-mode ON: {reason}"));
                crashes.clear();
            }
        } else {
            crashes.clear();
            say(&format!("explorer.exe pid {pid} exited normally"));
        }
    }
    crate::tray::stop(tray);
    say("watcher stopped");
    unsafe {
        let _ = CloseHandle(stop);
        // Let go of the name properly: a watcher that merely dies leaves it
        // abandoned, and `gone` waits for better.
        let _ = ReleaseMutex(instance);
        let _ = CloseHandle(instance);
    }
    0
}

/// Removes the folders of builds nothing is loaded or running from any more.
fn tidy() {
    if let Some(own) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf)) {
        crate::install::sweep(Some(&own));
    }
}

/// Waits for the explorer `process` to end, or the stop event to be set,
/// whichever comes first: whether it was the process.
fn wait(process: HANDLE, stop: &HANDLE) -> bool {
    loop {
        match unsafe { WaitForSingleObject(process, 500) } {
            WAIT_OBJECT_0 => return true,
            WAIT_TIMEOUT => {}
            _ => return false,
        }
        if told(stop) {
            return false;
        }
    }
}

/// Sleeps `for`, unless the stop event is set first: whether it was.
fn rest(stop: &HANDLE, for_: Duration) -> bool {
    let millis = for_.as_millis().min(u32::MAX as u128) as u32;
    (unsafe { WaitForSingleObject(*stop, millis) }) == WAIT_OBJECT_0
}

fn told(stop: &HANDLE) -> bool {
    (unsafe { WaitForSingleObject(*stop, 0) }) == WAIT_OBJECT_0
}

/// Takes the named mutex the watcher holds, waiting for a watcher that is on
/// its way out to be gone: `None` if another one is staying.
fn hold(name: PCWSTR) -> Option<HANDLE> {
    let deadline = Instant::now() + GONE;
    loop {
        let taken = unsafe { CreateMutexW(None, true, name) };
        match taken {
            Ok(handle) if (unsafe { GetLastError() }) == ERROR_ALREADY_EXISTS => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                if Instant::now() >= deadline {
                    say("another watcher is already at it: nothing done here");
                    return None;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Ok(handle) => return Some(handle),
            Err(err) => {
                say(&format!("error: can't hold the watcher's mutex: {err}"));
                return None;
            }
        }
    }
}

/// Tells the watcher, if one is running, to end: whether there was one.
pub fn stop() -> bool {
    let Ok(event) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, STOP) }) else {
        return false;
    };
    unsafe {
        let _ = SetEvent(event);
        let _ = CloseHandle(event);
    }
    true
}

/// Waits up to `for` for no watcher to be running: whether none is.
pub fn gone(for_: Duration) -> bool {
    let Ok(watcher) = (unsafe { OpenMutexW(SYNCHRONIZE, false, INSTANCE) }) else {
        return true;
    };
    // Held while the watcher runs: free (or abandoned, if it died) once it is gone.
    let millis = for_.as_millis().min(u32::MAX as u128) as u32;
    let free = matches!(
        unsafe { WaitForSingleObject(watcher, millis) },
        WAIT_OBJECT_0 | WAIT_ABANDONED
    );
    unsafe {
        let _ = CloseHandle(watcher);
    }
    free
}

/// Starts the watcher program, once any running one is gone: whether it did.
pub fn start(watcher: &Path) -> bool {
    if !gone(GONE) {
        say("the watcher that was running took long to end; the new one may have found it and left");
    }
    let started = std::process::Command::new(watcher)
        .arg("watch")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match started {
        Ok(_) => true,
        Err(err) => {
            say(&format!("{} can't be started: {err}", watcher.display()));
            false
        }
    }
}

/// How much of `watch.log` is kept.
const LOG_BYTES: u64 = 256 * 1024;

/// Notes a line in the watcher's log, and on the console of whoever has one.
pub(crate) fn say(text: &str) {
    eprintln!("{text}");
    let _ = std::fs::create_dir_all(safe::dir());
    let path = safe::dir().join("watch.log");
    let small = std::fs::metadata(&path).map(|meta| meta.len() < LOG_BYTES).unwrap_or(true);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .append(small)
        .truncate(!small)
        .create(true)
        .open(&path)
        .and_then(|mut file| writeln!(file, "[{}] {text}", now()));
    let _ = written;
}

/// Brings the mod into explorer, retrying while it is still starting up: the
/// XAML core the mod needs doesn't exist in its first moments, and a start
/// that finds nothing gives way to the next.
fn inject_with_retry(dll: &Path, pid: u32) {
    for attempt in 0..RETRIES {
        match inject::inject(dll, pid, false) {
            Ok(hr) if hr >= 0 => {
                say(&format!("injected into explorer.exe pid {pid}: 0x{hr:08X}"));
                return;
            }
            Ok(hr) if attempt + 1 == RETRIES => {
                say(&format!("TaskbaarStart keeps failing in pid {pid}: 0x{hr:08X}"));
            }
            Ok(_) => {}
            Err(err) if attempt + 1 == RETRIES => {
                say(&format!("error: {err}"));
            }
            Err(_) => {}
        }
        std::thread::sleep(RETRY_EVERY);
    }
}

fn alive_shell() -> Option<u32> {
    match inject::shell_pid() {
        Ok(pid) if open_for_wait(pid).is_ok() => Some(pid),
        _ => None,
    }
}

fn open_for_wait(pid: u32) -> Result<HANDLE, String> {
    unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .map_err(|err| format!("can't open explorer.exe (pid {pid}): {err:?}"))
}

fn now() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (h, m, s) = ((seconds / 3600) % 24, (seconds / 60) % 60, seconds % 60);
    format!("{h:02}:{m:02}:{s:02}")
}
