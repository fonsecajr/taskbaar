//! `taskbaar-ctl install` and `uninstall`.
//!
//! The mod has to be loaded into every explorer.exe that starts, so a watcher
//! has to be running from sign-in on (`watch`). And the build's own DLL must
//! not be where it is loaded from: a loaded DLL is a locked file, and the next
//! build would fail writing it. So `install` copies the mod and the two
//! programs of the ctl to `%LOCALAPPDATA%\Taskbaar\app\<build>\`, a folder per
//! build (named by what is in the DLL), has Windows start the silent watcher
//! at sign-in, and starts it now. `uninstall` undoes all of it.

use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ,
};

use crate::{inject, safe, watch};

/// Where Windows starts the programs of the user at sign-in.
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// What it starts there: the silent watcher.
const RUN_VALUE: &str = "Taskbaar";

/// The silent watcher program, next to this one.
const WATCHER: &str = "taskbaar-watch.exe";

/// How long to wait for the watcher to be gone once told to end.
const GONE: std::time::Duration = std::time::Duration::from_secs(5);

/// Has Windows load the mod at every sign-in, and starts the watcher now.
/// Says what it did.
pub fn install(dll: &Path) -> Result<String, String> {
    let me = std::env::current_exe().map_err(|err| format!("can't find my own path: {err}"))?;
    let watcher = me.with_file_name(WATCHER);
    if !watcher.exists() {
        return Err(format!("{} not found next to taskbaar-ctl; build the workspace", watcher.display()));
    }
    let files = [
        (dll.to_path_buf(), "taskbaar_mod.dll"),
        (me.clone(), "taskbaar-ctl.exe"),
        (watcher.clone(), WATCHER),
    ];
    // One folder per build, named by what is in all three files: whatever is
    // still loaded or running from an older one is locked there, and in the
    // way of nothing.
    let mut hash = 0xcbf2_9ce4_8422_2325;
    let mut contents = Vec::new();
    for (from, _) in &files {
        let bytes = std::fs::read(from).map_err(|err| format!("{} can't be read: {err}", from.display()))?;
        hash = fingerprint(hash, &bytes);
        contents.push(bytes);
    }
    let folder = safe::dir().join("app").join(format!("{hash:016x}"));
    std::fs::create_dir_all(&folder).map_err(|err| format!("{} can't be made: {err}", folder.display()))?;
    let mut copied = Vec::new();
    for ((from, name), bytes) in files.iter().zip(&contents) {
        if write_unless_there(from, &folder.join(name), bytes)? {
            copied.push((*name).to_string());
        }
    }
    let installed_watcher = folder.join(WATCHER);

    // Windows starts the watcher at sign-in.
    set_run(&installed_watcher)?;
    // A watcher already running follows another build's DLL: it starts over.
    watch::stop();
    let started = watch::start(&installed_watcher);
    // The folders of other builds: removed, unless something is still loaded from one.
    let left = sweep(Some(&folder));

    Ok(format!(
        "installed in {}\n  {}\n  Windows starts the watcher at sign-in (\"{RUN_VALUE}\" in the Run key); the watcher is {}.{}",
        folder.display(),
        if copied.is_empty() {
            "the files were already there".to_string()
        } else {
            format!("copied {}", copied.join(", "))
        },
        if started { "running" } else { "NOT running" },
        leftovers(&left),
    ))
}

/// Undoes `install`: Windows no longer starts the watcher, the watcher ends,
/// the mod is deactivated in the running explorer.exe, and the copies are
/// removed. Says what it did.
pub fn uninstall() -> Result<String, String> {
    let run = deleted_run()?;
    let watching = watch::stop();
    let ended = watch::gone(GONE);
    // The mod as it is loaded: told to stop, from whichever build's folder it
    // was loaded.
    let deactivated = inject::shell_pid().is_ok_and(|pid| {
        builds().into_iter().any(|dll| inject::call_in(pid, "TaskbaarStop", &dll).is_ok())
    });
    let left = sweep(None);
    Ok(format!(
        "{run}\n  {}\n  {}{}",
        match (watching, ended) {
            (false, _) => "no watcher was running".to_string(),
            (true, true) => "the watcher ended".to_string(),
            (true, false) => "the watcher was told to end (it may take a moment)".to_string(),
        },
        if deactivated {
            "the mod was deactivated in explorer.exe: the native bar is back at its next arrangement".to_string()
        } else {
            "the mod wasn't loaded in explorer.exe".to_string()
        },
        leftovers(&left),
    ))
}

/// The DLL of every build installed: `%LOCALAPPDATA%\Taskbaar\app\*\taskbaar_mod.dll`.
fn builds() -> Vec<PathBuf> {
    folders().into_iter().map(|folder| folder.join("taskbaar_mod.dll")).filter(|dll| dll.exists()).collect()
}

/// The build folders there are.
fn folders() -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(safe::dir().join("app")) else {
        return Vec::new();
    };
    entries.filter_map(|entry| entry.ok()).map(|entry| entry.path()).filter(|path| path.is_dir()).collect()
}

/// Removes the build folders other than `keep`: those that couldn't be,
/// because something is still loaded from them (they go with the next
/// explorer restart, or the next look).
pub fn sweep(keep: Option<&Path>) -> Vec<PathBuf> {
    folders()
        .into_iter()
        .filter(|folder| keep.is_none_or(|keep| !same_path(keep, folder)))
        .filter(|folder| std::fs::remove_dir_all(folder).is_err())
        .collect()
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Writes `bytes` (what `from` holds) to `to`, unless `to` is already that
/// very file: whether it wrote.
fn write_unless_there(from: &Path, to: &Path, bytes: &[u8]) -> Result<bool, String> {
    if std::fs::read(to).is_ok_and(|there| there == bytes) {
        return Ok(false);
    }
    std::fs::write(to, bytes)
        .map(|_| true)
        .map_err(|err| format!("{} can't be copied to {}: {err}", from.display(), to.display()))
}

/// FNV-1a of the bytes, from `hash`: enough to tell one build's folder from
/// another's. One file after the other hashes as their concatenation.
fn fingerprint(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Has Windows start `watcher` at sign-in, in this user's Run key.
fn set_run(watcher: &Path) -> Result<(), String> {
    let key = open_run()?;
    let command = bytes(&format!("\"{}\" watch", watcher.display()));
    let written = unsafe {
        let result = RegSetValueExW(key, PCWSTR(wide(RUN_VALUE).as_ptr()), Some(0), REG_SZ, Some(&command));
        let _ = RegCloseKey(key);
        result
    };
    written.ok().map_err(|err| format!("can't write the Run value {RUN_VALUE}: {err:?}"))
}

/// Removes the Run value: what became of it.
fn deleted_run() -> Result<String, String> {
    let key = open_run()?;
    let deleted = unsafe {
        let result = RegDeleteValueW(key, PCWSTR(wide(RUN_VALUE).as_ptr()));
        let _ = RegCloseKey(key);
        result
    };
    match deleted {
        ERROR_FILE_NOT_FOUND => Ok(format!("Windows wasn't starting the watcher (no {RUN_VALUE} in the Run key)")),
        _ => deleted
            .ok()
            .map(|_| format!("Windows no longer starts the watcher at sign-in ({RUN_VALUE} removed from the Run key)"))
            .map_err(|err| format!("can't remove the Run value {RUN_VALUE}: {err:?}")),
    }
}

fn open_run() -> Result<HKEY, String> {
    let mut key = HKEY::default();
    let subkey = wide(RUN_KEY);
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), Some(0), KEY_SET_VALUE, &mut key) }
        .ok()
        .map_err(|err| format!("can't open the Run key of this user: {err:?}"))?;
    Ok(key)
}

/// A string as the registry keeps one: UTF-16, ended by a zero, as bytes.
fn bytes(text: &str) -> Vec<u8> {
    wide(text).iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

fn leftovers(left: &[PathBuf]) -> String {
    if left.is_empty() {
        String::new()
    } else {
        format!(
            "\n  Still there until explorer.exe restarts (something is loaded from them): {}",
            left.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where FNV-1a starts.
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;

    #[test]
    fn a_fingerprint_tells_builds_apart() {
        assert_eq!(fingerprint(BASIS, b""), BASIS, "nothing: the basis");
        assert_ne!(fingerprint(BASIS, b"one"), fingerprint(BASIS, b"two"));
        assert_eq!(fingerprint(BASIS, b"same"), fingerprint(BASIS, b"same"));
        // One file after the other is the same as all at once: how `install` names its folder.
        assert_eq!(fingerprint(fingerprint(BASIS, b"one"), b"two"), fingerprint(BASIS, b"onetwo"));
    }

    #[test]
    fn a_wide_string_ends_in_a_zero() {
        assert_eq!(wide("ab"), vec![0x61, 0x62, 0]);
    }
}
