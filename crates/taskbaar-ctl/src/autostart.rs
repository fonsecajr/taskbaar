//! Whether Taskbaar comes up by itself at sign-in.
//!
//! Windows starts the silent watcher (`watch`) from the user's Run key, value
//! `Taskbaar`. The option is that value: with it there, Taskbaar starts with
//! Windows; without it, it doesn't, and nothing is loaded into explorer.exe
//! until `taskbaar-ctl inject`. Windows' own Settings > Apps > Startup lists
//! the same entry and can switch it off from there: that is read as well, and
//! cleared when the option is turned on from here. The tray menu and
//! `taskbaar-ctl autostart` both come to this.
//!
//! `install` follows the option instead of setting it. A Run value that is
//! there is pointed at the new build, so a no from Windows' Settings stands.
//! Off, as turned off from here, it stays off: the no is left where Windows'
//! Settings keeps its own, and nothing is written over it. Only a Taskbaar
//! that never started with Windows is turned on, as `install` always did.
//!
//! (André, 20/12/2026: "o Taskbaar precisa de uma opção para autostart com a
//! inicialização".)

use std::path::{Path, PathBuf};

use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_BINARY, REG_ROUTINE_FLAGS, REG_SZ,
    RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
};

use crate::install::{self, WATCHER};

/// Where Windows starts the programs of the user at sign-in.
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Where Windows notes, for each program of the Run key, whether the user
/// switched it off in its Settings.
const APPROVED_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
/// The value of both keys: the silent watcher.
const VALUE: &str = "Taskbaar";

/// The first byte of Windows' note for a program the user switched off there.
const NO: u8 = 3;

/// What `install` says of an option that is on.
const STARTS: &str = "Windows starts the watcher at sign-in (\"Taskbaar\" in the Run key)";
/// What `install` says of an option turned off from here.
const OFF_HERE: &str = "Windows doesn't start the watcher at sign-in: the option is off, and is left off (\"Start with Windows\" in the tray menu, or `taskbaar-ctl autostart on`)";
/// What `install` says of an option switched off in Windows' Settings.
const OFF_IN_SETTINGS: &str = "Windows doesn't start the watcher at sign-in: switched off in Windows' Settings (Settings > Apps > Startup), and left so";

/// Whether Windows starts Taskbaar at sign-in.
pub fn on() -> bool {
    on_in(RUN_KEY, APPROVED_KEY, VALUE)
}

/// The option as words for the console: `on`, with what Windows runs, or
/// `off`, with where it was switched off.
pub fn shown() -> String {
    shown_in(RUN_KEY, APPROVED_KEY, VALUE)
}

/// What Windows runs at sign-in to start `watcher`: the program in quotes,
/// told to watch.
pub fn command(watcher: &Path) -> String {
    format!("\"{}\" watch", watcher.display())
}

/// The installed watcher this program stands for (see `installed_watcher`).
pub fn installed() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    installed_watcher(&me, &install::app())
}

/// Turns the option on: Windows runs `command` at sign-in, and a no from
/// Windows' Settings is cleared. Says what it did.
pub fn turn_on(command: &str) -> Result<String, String> {
    set_in(RUN_KEY, APPROVED_KEY, VALUE, true, command)
}

/// Turns the option off: Windows runs nothing of Taskbaar's at sign-in, and a
/// new build doesn't turn it back on. Says what it did.
pub fn turn_off() -> Result<String, String> {
    set_in(RUN_KEY, APPROVED_KEY, VALUE, false, "")
}

/// What `install` does about the option for a new build, whose watcher Windows
/// would start as `command`: says what it found and did.
pub(crate) fn follow(command: &str) -> Result<String, String> {
    follow_in(RUN_KEY, APPROVED_KEY, VALUE, command)
}

/// What `uninstall` does: Windows starts nothing of Taskbaar's, and nothing
/// is left of the option, so that the next install is a first one. Says what
/// it did.
pub(crate) fn forget() -> Result<String, String> {
    forget_in(RUN_KEY, APPROVED_KEY, VALUE)
}

/// The installed watcher that a program of Taskbaar at `me` stands for: the
/// one next to it when `me` is itself an installed copy (a build's folder
/// under `app`); else the one in the build folder whose same-named file is
/// this very file; none when the build of `me` isn't installed. Windows must
/// start an installed copy: it is still there after the next build.
fn installed_watcher(me: &Path, app: &Path) -> Option<PathBuf> {
    let mine = me.with_file_name(WATCHER);
    if mine.exists() && me.parent().and_then(Path::parent).is_some_and(|folder| install::same_path(folder, app)) {
        return Some(mine);
    }
    let name = me.file_name()?;
    let bytes = std::fs::read(me).ok()?;
    std::fs::read_dir(app)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|folder| folder.is_dir())
        .find(|folder| std::fs::read(folder.join(name)).is_ok_and(|there| there == bytes))
        .map(|folder| folder.join(WATCHER))
        .filter(|watcher| watcher.exists())
}

fn on_in(run_key: &str, approved_key: &str, value: &str) -> bool {
    run_value(run_key, value).is_some() && !refused_in(approved_key, value)
}

fn registered_in(run_key: &str, value: &str) -> bool {
    run_value(run_key, value).is_some()
}

fn run_value(run_key: &str, value: &str) -> Option<String> {
    let data = kept(run_key, value, RRF_RT_REG_SZ)?;
    let units: Vec<u16> = data.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
    let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
    Some(String::from_utf16_lossy(&units[..end]))
}

/// What Windows' Settings noted of the program, when it noted anything.
fn approved(approved_key: &str, value: &str) -> Option<Vec<u8>> {
    kept(approved_key, value, RRF_RT_REG_BINARY)
}

/// Whether the user switched the program off in Windows' Settings: the first
/// byte of the note there says so (odd for no, even for yes).
fn refused_in(approved_key: &str, value: &str) -> bool {
    approved(approved_key, value).is_some_and(|note| note.first().is_some_and(|first| first % 2 == 1))
}

/// What a value of the user's holds, as Windows keeps it: nothing when there
/// is none.
fn kept(key: &str, value: &str, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(value));
    let mut size = 0u32;
    let found = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), kind, None, None, Some(&mut size))
    };
    if found != ERROR_SUCCESS || size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            kind,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if found != ERROR_SUCCESS {
        return None;
    }
    data.truncate(size as usize);
    Some(data)
}

fn set_in(run_key: &str, approved_key: &str, value: &str, on: bool, command: &str) -> Result<String, String> {
    let (key, notes, name) = (wide(run_key), wide(approved_key), wide(value));
    let was = run_value(run_key, value).is_some();
    unsafe {
        if on {
            write_run(run_key, value, command)?;
            // What Windows' Settings had against it is gone.
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(notes.as_ptr()), PCWSTR(name.as_ptr()));
            return Ok(format!("Windows starts Taskbaar at sign-in (\"{value}\" in the Run key: {command})"));
        }
        let deleted = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
        if deleted != ERROR_SUCCESS && deleted != ERROR_FILE_NOT_FOUND {
            return Err(format!("can't remove the Run value {value}: {}", why(deleted)));
        }
        // The no stays where Windows' Settings keeps its own, for `install` to
        // read: nothing else would tell it from a Taskbaar that never had the
        // option.
        let note = [NO, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let noted = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(notes.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_BINARY.0,
            Some(note.as_ptr().cast()),
            note.len() as u32,
        );
        if noted != ERROR_SUCCESS {
            return Err(format!("can't note a no for {value} where Windows' Settings does: {}", why(noted)));
        }
    }
    Ok(if was {
        format!("Windows no longer starts Taskbaar at sign-in (\"{value}\" removed from the Run key)")
    } else {
        format!("Windows wasn't starting Taskbaar at sign-in (no \"{value}\" in the Run key)")
    })
}

/// Puts `command` in the Run value.
fn write_run(run_key: &str, value: &str, command: &str) -> Result<(), String> {
    let (key, name, text) = (wide(run_key), wide(value), wide(command));
    let written = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(text.as_ptr().cast()),
            (text.len() * 2) as u32,
        )
    };
    if written == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("can't write the Run value {value}: {}", why(written)))
    }
}

/// Rewrites what Windows runs at sign-in, only if it already ran Taskbaar:
/// a no of the user's is none of a new build's business.
fn repoint_in(run_key: &str, value: &str, command: &str) -> Result<(), String> {
    if registered_in(run_key, value) {
        write_run(run_key, value, command)?;
    }
    Ok(())
}

fn follow_in(run_key: &str, approved_key: &str, value: &str, command: &str) -> Result<String, String> {
    if registered_in(run_key, value) {
        repoint_in(run_key, value, command)?;
        return Ok(if refused_in(approved_key, value) { OFF_IN_SETTINGS } else { STARTS }.to_string());
    }
    if refused_in(approved_key, value) {
        return Ok(OFF_HERE.to_string());
    }
    set_in(run_key, approved_key, value, true, command).map(|_| STARTS.to_string())
}

fn forget_in(run_key: &str, approved_key: &str, value: &str) -> Result<String, String> {
    let (key, notes, name) = (wide(run_key), wide(approved_key), wide(value));
    let deleted = unsafe {
        let deleted = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(notes.as_ptr()), PCWSTR(name.as_ptr()));
        deleted
    };
    if deleted != ERROR_SUCCESS && deleted != ERROR_FILE_NOT_FOUND {
        return Err(format!("can't remove the Run value {value}: {}", why(deleted)));
    }
    Ok(if deleted == ERROR_SUCCESS {
        format!("Windows no longer starts the watcher at sign-in (\"{value}\" removed from the Run key)")
    } else {
        format!("Windows wasn't starting the watcher (no \"{value}\" in the Run key)")
    })
}

fn shown_in(run_key: &str, approved_key: &str, value: &str) -> String {
    let Some(command) = run_value(run_key, value) else {
        return String::from("off");
    };
    if refused_in(approved_key, value) {
        return format!(
            "off: switched off in Windows' Settings (\"{value}\" is in the Run key, but Settings > Apps > Startup says no); turning it on from here clears that"
        );
    }
    format!("on (\"{value}\" in the Run key: {command})")
}

/// Why Windows didn't take a write, in words.
fn why(code: WIN32_ERROR) -> String {
    format!("{:?}", windows::core::Error::from_hresult(HRESULT::from_win32(code.0)))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{RegDeleteKeyW, RegDeleteTreeW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_BINARY};

    const WATCHER: &str = "\"C:\\Users\\Someone\\AppData\\Local\\Taskbaar\\app\\0123456789abcdef\\taskbaar-watch.exe\" watch";

    /// Keys of the test's own under `HKCU\Software\TaskbaarTests`, gone when it ends.
    struct Scratch(String);

    impl Scratch {
        fn new(name: &str) -> Self {
            Scratch(format!("Software\\TaskbaarTests\\{}-{name}", std::process::id()))
        }

        fn run(&self) -> String {
            format!("{}\\Run", self.0)
        }

        fn approved(&self) -> String {
            format!("{}\\StartupApproved\\Run", self.0)
        }

        /// What Windows' Settings writes for a program it was told not to start: the first byte says.
        fn approve(&self, first: u8) {
            let mut bytes = [0u8; 12];
            bytes[0] = first;
            unsafe {
                let written = RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    PCWSTR(wide(&self.approved()).as_ptr()),
                    PCWSTR(wide(VALUE).as_ptr()),
                    REG_BINARY.0,
                    Some(bytes.as_ptr().cast()),
                    bytes.len() as u32,
                );
                assert_eq!(written, ERROR_SUCCESS, "Settings' note couldn't be written");
            }
        }

        fn approved_first_byte(&self) -> Option<u8> {
            approved(&self.approved(), VALUE).and_then(|bytes| bytes.first().copied())
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            unsafe {
                let root = wide(&self.0);
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(root.as_ptr()));
                let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(root.as_ptr()));
            }
        }
    }

    #[test]
    fn without_the_run_value_taskbaar_does_not_start_with_windows() {
        let s = Scratch::new("none");
        assert!(!on_in(&s.run(), &s.approved(), VALUE));
        assert!(!registered_in(&s.run(), VALUE));
    }

    #[test]
    fn turned_on_windows_runs_the_watcher_at_sign_in_and_it_reads_back_on() {
        let s = Scratch::new("on");
        assert!(set_in(&s.run(), &s.approved(), VALUE, true, WATCHER).is_ok());
        assert_eq!(run_value(&s.run(), VALUE).as_deref(), Some(WATCHER));
        assert!(registered_in(&s.run(), VALUE));
        assert!(on_in(&s.run(), &s.approved(), VALUE));
    }

    #[test]
    fn turned_off_the_run_value_is_gone_and_turning_it_off_again_harms_nothing() {
        let s = Scratch::new("off");
        let _ = set_in(&s.run(), &s.approved(), VALUE, true, WATCHER);
        assert!(set_in(&s.run(), &s.approved(), VALUE, false, "").is_ok());
        assert_eq!(run_value(&s.run(), VALUE), None);
        assert!(!on_in(&s.run(), &s.approved(), VALUE));
        assert!(set_in(&s.run(), &s.approved(), VALUE, false, "").is_ok(), "already off");
    }

    #[test]
    fn switched_off_in_windows_settings_it_is_off_until_turned_on_from_here() {
        let s = Scratch::new("settings");
        let _ = set_in(&s.run(), &s.approved(), VALUE, true, WATCHER);
        s.approve(3);
        assert!(registered_in(&s.run(), VALUE), "the Run value is still there: install goes by it");
        assert!(!on_in(&s.run(), &s.approved(), VALUE), "but Windows' Settings said no");
        assert!(set_in(&s.run(), &s.approved(), VALUE, true, WATCHER).is_ok(), "turned on from here");
        assert!(on_in(&s.run(), &s.approved(), VALUE));
        assert_eq!(s.approved_first_byte(), None, "and Windows' Settings has nothing against it any more");
        // A note that says yes is no obstacle.
        s.approve(2);
        assert!(on_in(&s.run(), &s.approved(), VALUE));
    }

    #[test]
    fn repointing_keeps_a_no_from_windows_settings() {
        let s = Scratch::new("repoint");
        let _ = set_in(&s.run(), &s.approved(), VALUE, true, WATCHER);
        s.approve(3);
        assert!(repoint_in(&s.run(), VALUE, "other").is_ok());
        assert_eq!(run_value(&s.run(), VALUE).as_deref(), Some("other"));
        assert_eq!(s.approved_first_byte(), Some(3), "the user's no in Windows' Settings stands");
        // Nothing registered: nothing to repoint is no error, and writes nothing.
        let none = Scratch::new("repoint-none");
        assert!(repoint_in(&none.run(), VALUE, "third").is_ok());
        assert_eq!(run_value(&none.run(), VALUE), None);
    }

    #[test]
    fn turned_off_the_no_is_left_where_windows_settings_keeps_its_own() {
        let s = Scratch::new("no");
        let _ = set_in(&s.run(), &s.approved(), VALUE, true, WATCHER);
        let _ = set_in(&s.run(), &s.approved(), VALUE, false, "");
        assert_eq!(s.approved_first_byte(), Some(3), "so that install knows it for the user's no");
    }

    #[test]
    fn installing_follows_the_option() {
        let s = Scratch::new("follow");
        // A Taskbaar that never started with Windows: the first install turns it on.
        assert!(follow_in(&s.run(), &s.approved(), VALUE, WATCHER).is_ok());
        assert_eq!(run_value(&s.run(), VALUE).as_deref(), Some(WATCHER));
        assert!(on_in(&s.run(), &s.approved(), VALUE));
        // On: the Run value follows the new build.
        assert!(follow_in(&s.run(), &s.approved(), VALUE, "new build").is_ok());
        assert_eq!(run_value(&s.run(), VALUE).as_deref(), Some("new build"));
        assert!(on_in(&s.run(), &s.approved(), VALUE));
        // Off, turned off from here: a new build leaves it off.
        let _ = set_in(&s.run(), &s.approved(), VALUE, false, "");
        assert!(follow_in(&s.run(), &s.approved(), VALUE, "newer build").is_ok());
        assert_eq!(run_value(&s.run(), VALUE), None, "nothing was written over the user's no");
        assert!(!on_in(&s.run(), &s.approved(), VALUE));
        // Off, switched off in Windows' Settings: the Run value follows the build, the no stands.
        let _ = set_in(&s.run(), &s.approved(), VALUE, true, WATCHER);
        s.approve(3);
        assert!(follow_in(&s.run(), &s.approved(), VALUE, "newest build").is_ok());
        assert_eq!(run_value(&s.run(), VALUE).as_deref(), Some("newest build"));
        assert_eq!(s.approved_first_byte(), Some(3));
        assert!(!on_in(&s.run(), &s.approved(), VALUE));
    }

    #[test]
    fn uninstalling_forgets_the_option_so_that_the_next_install_is_a_first_one() {
        let s = Scratch::new("forget");
        let _ = set_in(&s.run(), &s.approved(), VALUE, true, WATCHER);
        assert_eq!(
            forget_in(&s.run(), &s.approved(), VALUE).as_deref(),
            Ok("Windows no longer starts the watcher at sign-in (\"Taskbaar\" removed from the Run key)")
        );
        assert_eq!(run_value(&s.run(), VALUE), None);
        // Off, turned off from here: nothing left of the no either.
        let _ = set_in(&s.run(), &s.approved(), VALUE, false, "");
        assert!(forget_in(&s.run(), &s.approved(), VALUE).is_ok());
        assert_eq!(s.approved_first_byte(), None);
        assert!(forget_in(&s.run(), &s.approved(), VALUE).is_ok(), "again harms nothing");
        // So the next install turns it on.
        assert!(follow_in(&s.run(), &s.approved(), VALUE, WATCHER).is_ok());
        assert!(on_in(&s.run(), &s.approved(), VALUE));
    }

    #[test]
    fn the_option_is_told_as_it_is() {
        let s = Scratch::new("told");
        assert_eq!(shown_in(&s.run(), &s.approved(), VALUE), "off");
        let _ = set_in(&s.run(), &s.approved(), VALUE, true, WATCHER);
        assert_eq!(shown_in(&s.run(), &s.approved(), VALUE), format!("on (\"{VALUE}\" in the Run key: {WATCHER})"));
        s.approve(3);
        assert!(shown_in(&s.run(), &s.approved(), VALUE).starts_with("off: switched off in Windows' Settings"));
    }

    #[test]
    fn the_watcher_is_started_told_to_watch() {
        assert_eq!(
            command(Path::new(r"C:\Users\Someone\AppData\Local\Taskbaar\app\0123456789abcdef\taskbaar-watch.exe")),
            WATCHER
        );
    }

    #[test]
    fn the_watcher_windows_must_start_is_an_installed_copy_of_this_build() {
        let app = std::env::temp_dir().join(format!("taskbaar-ctl-test-{}", std::process::id()));
        let build = app.join("0123456789abcdef");
        let _ = std::fs::remove_dir_all(&app);
        std::fs::create_dir_all(&build).unwrap();
        std::fs::write(build.join("taskbaar-watch.exe"), b"watcher").unwrap();
        std::fs::write(build.join("taskbaar-ctl.exe"), b"this build").unwrap();
        // A build of another day, still installed.
        let old = app.join("fedcba9876543210");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("taskbaar-watch.exe"), b"old watcher").unwrap();
        std::fs::write(old.join("taskbaar-ctl.exe"), b"another build").unwrap();

        // The installed control program: the watcher next to it.
        assert_eq!(installed_watcher(&build.join("taskbaar-ctl.exe"), &app), Some(build.join("taskbaar-watch.exe")));
        // This build's control program, run from where it was built: the watcher of its installed copy.
        let built = app.join("taskbaar-ctl.exe");
        std::fs::write(&built, b"this build").unwrap();
        assert_eq!(installed_watcher(&built, &app), Some(build.join("taskbaar-watch.exe")));
        // A build that was never installed: nothing to start.
        std::fs::write(&built, b"a newer build").unwrap();
        assert_eq!(installed_watcher(&built, &app), None);
        // Its installed copy without the watcher: nothing there to start.
        std::fs::write(&built, b"another build").unwrap();
        std::fs::remove_file(old.join("taskbaar-watch.exe")).unwrap();
        assert_eq!(installed_watcher(&built, &app), None);

        std::fs::remove_dir_all(&app).unwrap();
    }
}
