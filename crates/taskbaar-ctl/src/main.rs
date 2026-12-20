//! `taskbaar-ctl`, the console program: what the user types to load the mod,
//! watch it and have Windows load it for them. The commands are listed by
//! `taskbaar-ctl --help`; what they share is in the library (`install`,
//! `inject`, `safe`, `watch`).

use std::path::PathBuf;
use std::process::ExitCode;

use taskbaar_ctl::{autostart, inject, install, opt, resolve_dll, safe, selftest, watch};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, rest) = match args.split_first() {
        Some((first, rest)) => (Some(first.as_str()), rest),
        None => (None, &args[..]),
    };
    // Asked for help, as a command of its own: the usage, and nothing done.
    if matches!(command, Some("--help" | "-h" | "-?" | "help")) {
        print_usage();
        return ExitCode::SUCCESS;
    }
    // What each command takes. Anything else, a call for help included, stops
    // it before it acts: an argument a command doesn't know must never fall
    // through to an injection.
    let takes: Option<(&[&str], &[&str])> = match command {
        Some("inject") => Some((&["--force", "--probe"], &["--dll", "--pid"])),
        Some("eject") | Some("status") => Some((&[], &["--dll", "--pid"])),
        Some("log") => Some((&["-f"], &["-n", "--pid"])),
        Some("install") => Some((&[], &["--dll"])),
        Some("watch") | Some("uninstall") | None => Some((&[], &[])),
        _ => None,
    };
    let checked = match takes {
        Some((flags, options)) => check(rest, flags, options),
        None => Ok(()),
    };
    let code = match checked {
        Err(reason) => {
            print_usage();
            match reason {
                None => 0,
                Some(reason) => {
                    println!("error: {reason}");
                    2
                }
            }
        }
        Ok(()) => match command {
            Some("inject") => cmd_inject(rest),
            Some("eject") => cmd_eject(rest),
            Some("status") => cmd_status(rest),
            Some("log") => cmd_log(rest),
            Some("watch") => watch::run(),
            Some("install") => cmd_install(rest),
            Some("uninstall") => cmd_uninstall(),
            Some("autostart") => cmd_autostart(rest),
            Some("safe-mode") => cmd_safe_mode(rest),
            Some("selftest") => cmd_selftest(),
            Some(other) => {
                println!("unknown command: {other}
");
                print_usage();
                2
            }
            None => {
                print_usage();
                0
            }
        },
    };
    ExitCode::from(code as u8)
}

/// Whether `args` hold nothing but `flags` and `options` (each followed by a
/// value). `Err(None)` for a call for help, `Err(Some(..))` for an argument
/// the command doesn't take.
fn check(args: &[String], flags: &[&str], options: &[&str]) -> Result<(), Option<String>> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if matches!(arg.as_str(), "--help" | "-h" | "-?") {
            return Err(None);
        }
        if options.contains(&arg.as_str()) {
            if args.next().is_none() {
                return Err(Some(format!("{arg} needs a value")));
            }
        } else if !flags.contains(&arg.as_str()) {
            return Err(Some(format!("unknown argument: {arg}")));
        }
    }
    Ok(())
}

fn print_usage() {
    println!(
        "taskbaar-ctl: controls the Taskbaar taskbar mod\n\n\
         taskbaar-ctl install [--dll <path>]            have Windows load the mod at every sign-in\n\
         taskbaar-ctl uninstall                         stop that, deactivate the mod, remove the copies\n\
         taskbaar-ctl autostart on|off|status           whether Taskbaar comes up at sign-in\n\
         taskbaar-ctl inject [--force] [--probe] [--dll <path>]   load the mod into explorer.exe\n\
         taskbaar-ctl eject                             deactivate the mod\n\
         taskbaar-ctl status                            what the mod is up to\n\
         taskbaar-ctl log [-n <lines>] [-f]             show or follow the mod's log\n\
         taskbaar-ctl watch                             inject at every explorer start, with the crash guard\n\
         taskbaar-ctl safe-mode on|off|status           the kill switch\n         taskbaar-ctl selftest                          exercise the DLL's COM object here\n\n\
         --probe loads the mod to observe and log only, hooking nothing.\n\
         inject, eject, status and log also take --pid <pid> to act on another program.\n\
         Settings are in %APPDATA%\\taskbaar\\config.toml; logs in %LOCALAPPDATA%\\Taskbaar."
    );
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|arg| arg == flag)
}

fn cmd_install(args: &[String]) -> u32 {
    match resolve_dll(args).and_then(|dll| install::install(&dll)) {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(err) => {
            println!("error: {err}");
            1
        }
    }
}

fn cmd_uninstall() -> u32 {
    match install::uninstall() {
        Ok(report) => {
            println!("{report}");
            0
        }
        Err(err) => {
            println!("error: {err}");
            1
        }
    }
}

/// The process to act on: explorer.exe, which hosts the taskbar, or `--pid`.
fn target(args: &[String]) -> Result<u32, String> {
    match opt(args, "--pid")? {
        Some(value) => value
            .parse::<u32>()
            .map_err(|_| format!("--pid needs a number, not {value}")),
        None => inject::shell_pid(),
    }
}

/// The mod's log file for `pid`'s program: `mod.log` for the explorer.exe that
/// owns the taskbar, a separate `probe` file for any dry run (same rule as
/// the mod's).
fn log_path(pid: u32) -> Result<PathBuf, String> {
    let is_shell = inject::shell_pid().map(|shell| shell == pid).unwrap_or(false);
    let file = if is_shell {
        "mod.log".to_string()
    } else {
        format!("probe.{}.log", inject::process_name(pid)?.to_lowercase())
    };
    Ok(safe::dir().join(file))
}

fn cmd_inject(args: &[String]) -> u32 {
    if safe::is_on() && !has_flag(args, "--force") {
        println!(
            "safe-mode is on ({}); not injecting. Run `taskbaar-ctl safe-mode off` first, or use --force.",
            safe::reason()
        );
        return 2;
    }
    let probe = has_flag(args, "--probe");
    let result = target(args).and_then(|pid| {
        resolve_dll(args).and_then(|dll| {
            let host = inject::process_name(pid).unwrap_or_default();
            if probe {
                println!("Loading {} into {host} (pid {pid}) as a probe ...", dll.display());
            } else {
                println!("Loading {} into {host} (pid {pid}) ...", dll.display());
            }
            inject::inject(&dll, pid, probe)
        })
    });
    match result {
        Ok(hr) => {
            println!("TaskbaarStart -> 0x{:08X}", hr as u32);
            if hr < 0 {
                1
            } else {
                0
            }
        }
        Err(err) => {
            println!("error: {err}");
            1
        }
    }
}

/// Loads the DLL in this process and exercises its COM object. Never touches
/// explorer.exe or XAML.
fn cmd_selftest() -> u32 {
    match resolve_dll(&[]) {
        Ok(dll) => selftest::run(&dll),
        Err(err) => {
            println!("error: {err}");
            1
        }
    }
}

fn cmd_eject(args: &[String]) -> u32 {
    match target(args).and_then(|pid| resolve_dll(args).and_then(|dll| inject::call_in(pid, "TaskbaarStop", &dll))) {
        Ok(hr) => {
            println!("TaskbaarStop -> 0x{hr:08X}");
            0
        }
        Err(err) => {
            println!("error: {err}");
            1
        }
    }
}

fn cmd_status(args: &[String]) -> u32 {
    if safe::is_on() {
        println!("safe-mode: ON ({})", safe::reason());
    } else {
        println!("safe-mode: off");
    }
    println!("start with Windows: {}", autostart::shown());
    let pid = match target(args) {
        Ok(pid) => pid,
        Err(err) => {
            println!("error: {err}");
            return 1;
        }
    };
    let host = inject::process_name(pid).unwrap_or_default();
    let dll = match resolve_dll(args) {
        Ok(dll) => dll,
        Err(err) => {
            println!("error: {err}");
            return 1;
        }
    };
    match inject::call_export(pid, "TaskbaarStatus", None, &dll) {
        Ok(Some(flags)) => {
            let names = [
                (1 << 0, "started"),
                (1 << 1, "diagnostics site set"),
                (1 << 2, "tree changes advised"),
                (1 << 3, "taskbar repeater found"),
                (1 << 4, "layout hooked"),
                (1 << 5, "wheel hook installed"),
                (1 << 6, "buttons rearranged"),
            ];
            println!("mod status in {host} (pid {pid}): 0x{flags:02X}");
            for (bit, name) in names {
                println!("  [{}] {name}", if flags & bit != 0 { 'x' } else { ' ' });
            }
            0
        }
        Ok(None) => {
            println!("mod status: not loaded in {host} (pid {pid})");
            1
        }
        Err(err) => {
            println!("mod status: not loaded in {host} (pid {pid}) ({err})");
            1
        }
    }
}

fn cmd_log(args: &[String]) -> u32 {
    let mut count: usize = 60;
    let lines_option = match opt(args, "-n") {
        Ok(value) => value,
        Err(err) => {
            println!("error: {err}");
            return 1;
        }
    };
    if let Some(value) = lines_option {
        match value.parse() {
            Ok(value) => count = value,
            Err(_) => {
                println!("-n needs a number");
                return 1;
            }
        }
    }
    let pid = match target(args) {
        Ok(pid) => pid,
        Err(err) => {
            println!("error: {err}");
            return 1;
        }
    };
    let path = match log_path(pid) {
        Ok(path) => path,
        Err(err) => {
            println!("error: {err}");
            return 1;
        }
    };
    let follow = has_flag(args, "-f");
    if !follow {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let lines: Vec<&str> = text.lines().collect();
                let start = lines.len().saturating_sub(count);
                for line in &lines[start..] {
                    println!("{line}");
                }
                0
            }
            Err(err) => {
                println!("error: can't read {}: {err}", path.display());
                1
            }
        }
    } else {
        let mut printed = 0usize;
        loop {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let lines: Vec<&str> = text.lines().collect();
                for line in &lines[printed.min(lines.len())..] {
                    println!("{line}");
                }
                printed = lines.len();
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
    }
}

/// The start-with-Windows option: turned on (for this build's installed
/// watcher), turned off, or told as it is.
fn cmd_autostart(args: &[String]) -> u32 {
    let told = match args.first().map(String::as_str) {
        Some("on") => autostart::installed()
            .ok_or_else(|| String::from("this build isn't installed, so there is no watcher of it for Windows to start: run `taskbaar-ctl install` first"))
            .and_then(|watcher| autostart::turn_on(&autostart::command(&watcher))),
        Some("off") => autostart::turn_off(),
        Some("status") | None => Ok(format!("start with Windows: {}", autostart::shown())),
        Some(other) => {
            println!("unknown autostart command: {other}");
            return 1;
        }
    };
    match told {
        Ok(told) => {
            println!("{told}");
            0
        }
        Err(err) => {
            println!("error: {err}");
            1
        }
    }
}

fn cmd_safe_mode(args: &[String]) -> u32 {
    match args.first().map(String::as_str) {
        Some("on") => {
            safe::enter("turned on by hand");
            println!("safe-mode is on: the mod stays inert until `taskbaar-ctl safe-mode off`.");
            0
        }
        Some("off") => match safe::clear() {
            Ok(()) => {
                println!("safe-mode is off.");
                0
            }
            Err(err) => {
                println!("error: {err}");
                1
            }
        },
        Some("status") | None => {
            if safe::is_on() {
                println!("safe-mode: ON ({})", safe::reason());
            } else {
                println!("safe-mode: off");
            }
            0
        }
        Some(other) => {
            println!("unknown safe-mode command: {other}");
            1
        }
    }
}
