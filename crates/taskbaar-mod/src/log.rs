//! Minimal file logger for the code that runs inside explorer.exe.
//!
//! Nothing here may panic: the logger is used from hooks and callbacks where a
//! panic would take the shell down.
//!
//! Off unless `[log] enabled = true` in the settings (see `config`): then
//! nothing is formatted and nothing written. A dry run or a probe, which are
//! there to be looked into, always write.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::GetCurrentThreadId;

const MAX_BYTES: u64 = 4 * 1024 * 1024;

struct Sink {
    path: PathBuf,
    file: Option<std::fs::File>,
    bytes: u64,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);

/// Whether lines are written (see the module's note).
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Whether the log is on.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Turns the log on or off: the settings, each time they are read.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// `%LOCALAPPDATA%\Taskbaar`, the one folder the mod and the controller share.
pub fn dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Taskbaar")
}

/// Starts a fresh log, keeping the previous one next to it (`mod.prev.log`,
/// `probe.<program>.prev.log`). Not for `again`: a copy of the mod that
/// arrives in a process where another is at work appends to the same log, or
/// it would take it from under the one at work.
pub fn init(again: bool) {
    set_enabled(crate::host::is_dry_run() || crate::host::is_probe() || crate::config::log_wanted());
    if !enabled() {
        return;
    }
    let mut guard = lock();
    open(&mut guard, !again);
}

fn open(guard: &mut Option<Sink>, keep_previous: bool) {
    let dir = dir();
    let _ = std::fs::create_dir_all(&dir);
    // `mod.log` in explorer, `probe.<program>.log` in a dry run's host.
    let path = dir.join(crate::host::log_file());
    if keep_previous && path.exists() {
        let previous = path.with_file_name(format!(
            "{}.prev{}",
            path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("mod"),
            path.extension().and_then(|extension| extension.to_str()).map(|extension| format!(".{extension}")).unwrap_or_default()
        ));
        let _ = std::fs::rename(&path, previous);
    }
    let file = OpenOptions::new().create(true).append(true).open(&path).ok();
    *guard = Some(Sink { path, file, bytes: 0 });
}

fn lock() -> std::sync::MutexGuard<'static, Option<Sink>> {
    match SINK.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn write(level: &str, msg: &str) {
    if !enabled() {
        return;
    }
    let tid = unsafe { GetCurrentThreadId() };
    let mut guard = lock();
    if guard.is_none() {
        open(&mut guard, false);
    }
    let Some(sink) = guard.as_mut() else {
        return;
    };
    if sink.bytes > MAX_BYTES {
        let path = sink.path.clone();
        let rotated = path.with_file_name("mod.1.log");
        drop(sink.file.take());
        let _ = std::fs::rename(&path, rotated);
        sink.file = OpenOptions::new().create(true).append(true).open(&path).ok();
        sink.bytes = 0;
    }
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "[{:02}:{:02}:{:02}.{:03}][tid {:6}] {} {}\n",
        t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, tid, level, msg
    );
    if let Some(file) = sink.file.as_mut() {
        if file.write_all(line.as_bytes()).is_ok() {
            sink.bytes += line.len() as u64;
        }
    }
}

pub fn info(msg: &str) {
    write("I", msg);
}

pub fn warn(msg: &str) {
    write("W", msg);
}

pub fn error(msg: &str) {
    write("E", msg);
}

#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { if $crate::log::enabled() { $crate::log::info(&format!($($arg)*)) } };
}

#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { if $crate::log::enabled() { $crate::log::warn(&format!($($arg)*)) } };
}

#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { if $crate::log::enabled() { $crate::log::error(&format!($($arg)*)) } };
}
