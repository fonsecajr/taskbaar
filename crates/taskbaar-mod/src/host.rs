//! Which program the mod was loaded into, and in which mode.
//!
//! Explorer is the one that matters: it hosts the taskbar. Any other process
//! is a dry run of the probe, where a crash costs nothing: there every tree is
//! looked at, repeaters are hooked to observe them, and the log goes to a
//! file of its own. A second explorer.exe (an Explorer window in its own
//! process) is a dry run too, and the most faithful one.
//!
//! In explorer the mod can also be loaded as a probe (`taskbaar-ctl inject
//! --probe`): it observes and logs everything, the taskbar's layout included,
//! but hooks nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Threading::CreateMutexW;

static HOST: OnceLock<String> = OnceLock::new();
/// Until `TaskbaarStart` says otherwise: a dry run, so nothing writes to the real log by accident.
static DRY_RUN: AtomicBool = AtomicBool::new(true);
static PROBE: AtomicBool = AtomicBool::new(false);

/// The lower-case file name of the program, e.g. `explorer.exe`.
pub fn exe() -> &'static str {
    HOST.get_or_init(|| {
        let mut buffer = [0u16; 1024];
        let len = unsafe { GetModuleFileNameW(None, &mut buffer) } as usize;
        let path = String::from_utf16_lossy(&buffer[..len.min(buffer.len())]);
        path.rsplit('\\').next().unwrap_or("").to_lowercase()
    })
}

/// Whether this is a dry run. `hint` comes from the controller; a program
/// other than explorer is always a dry run.
pub fn set_dry_run(hint: bool) {
    let dry_run = hint || exe() != "explorer.exe";
    DRY_RUN.store(dry_run, Ordering::SeqCst);
}

pub fn is_dry_run() -> bool {
    DRY_RUN.load(Ordering::SeqCst)
}

/// Whether the mod only observes; `hint` comes from the controller.
pub fn set_probe(hint: bool) {
    PROBE.store(hint, Ordering::SeqCst);
}

pub fn is_probe() -> bool {
    PROBE.load(Ordering::SeqCst)
}

/// A claim to be the copy that launches diagnostics in this process. Kept for
/// as long as the process runs by the copy that launched; given up by one
/// that couldn't, so that a later attempt can.
pub struct Claim(windows::Win32::Foundation::HANDLE);

/// Claims the launch of diagnostics in this process: `None` when another copy
/// has the claim. Explorer gets one launch: each XAML core signals its tree
/// changes to the diagnostics launched in it last, and that one has no record
/// of what entered the tree before it, so whatever leaves the tree from then
/// on is never let go of. A kernel object, so that it holds whatever copy of
/// the module asks.
pub fn claim_launch() -> Option<Claim> {
    let name: Vec<u16> = format!(r"Local\Taskbaar.Launched.{}", std::process::id())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    match unsafe { CreateMutexW(None, true, PCWSTR(name.as_ptr())) } {
        // Made, or found: Windows says which through its last error, read
        // before anything else.
        Ok(handle) => ((unsafe { GetLastError() }) != ERROR_ALREADY_EXISTS).then_some(Claim(handle)),
        // Can't tell: as if it were taken, so that nothing is launched twice.
        Err(_) => None,
    }
}

impl Claim {
    /// Gives the claim up: nothing came of it.
    pub fn give_up(self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// `mod.log` for real; one `probe.<program>.log` per other host.
pub fn log_file() -> String {
    if is_dry_run() {
        format!("probe.{}.log", exe())
    } else {
        "mod.log".to_string()
    }
}

/// `crash.log` for real; one `probe.<program>.crash.log` per other host.
pub fn crash_file() -> String {
    if is_dry_run() {
        format!("probe.{}.crash.log", exe())
    } else {
        "crash.log".to_string()
    }
}
