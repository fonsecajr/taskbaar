//! `taskbaar-ctl`: the part of Taskbaar that runs outside explorer.exe.
//!
//! Two programs come of this library: `taskbaar-ctl`, the console one, and
//! `taskbaar-watch`, the silent one that Windows starts at sign-in (see
//! `install`, and `autostart` for the option of it).
//!
//! ```text
//! taskbaar-ctl inject [--force] [--probe] [--dll <path>]   load the mod into explorer.exe
//! taskbaar-ctl eject                             deactivate the mod
//! taskbaar-ctl status                            what the mod is up to
//! taskbaar-ctl log [-n <lines>] [-f]             show or follow the mod's log
//! taskbaar-ctl watch                             inject on every explorer start, with the crash guard
//! taskbaar-ctl install [--dll <path>]            have Windows load the mod at every sign-in
//! taskbaar-ctl autostart on|off|status           whether Taskbaar comes up at sign-in
//! taskbaar-ctl uninstall                         stop that, deactivate the mod, remove the copies
//! taskbaar-ctl safe-mode on|off|status           the kill switch
//! taskbaar-ctl selftest                          exercise the DLL's COM object here
//! ```
//!
//! `inject`, `eject`, `status` and `log` also take `--pid <pid>`, to load the
//! probe into another program that hosts XAML (a dry run where a crash costs
//! nothing).

#![allow(non_snake_case)]

pub mod autostart;
pub mod glyph;
pub mod inject;
pub mod install;
pub mod safe;
pub mod selftest;
pub mod settings;
pub mod tray;
pub mod watch;

use std::path::PathBuf;

/// The mod DLL next to this executable, unless `--dll` says otherwise.
pub fn resolve_dll(args: &[String]) -> Result<PathBuf, String> {
    if let Some(path) = opt(args, "--dll")? {
        return Ok(PathBuf::from(path));
    }
    let exe = std::env::current_exe().map_err(|err| format!("can't find my own path: {err}"))?;
    let path = exe.with_file_name("taskbaar_mod.dll");
    if !path.exists() {
        return Err(format!(
            "{} not found; build the workspace or pass --dll <path>",
            path.display()
        ));
    }
    Ok(path)
}

/// The value given after `option`, if any.
pub fn opt<'a>(args: &'a [String], option: &str) -> Result<Option<&'a str>, String> {
    match args.iter().position(|arg| arg == option) {
        Some(index) => Ok(Some(
            args.get(index + 1).map(String::as_str).ok_or(format!("{option} needs a value"))?,
        )),
        None => Ok(None),
    }
}
