//! `taskbaar-watch`: the watcher of `taskbaar-ctl watch` without a console.
//!
//! This is what Windows starts at sign-in (`taskbaar-ctl install`) and what
//! `install` starts at once: it has nothing to say to anyone, and says what it
//! has to in `%LOCALAPPDATA%\Taskbaar\watch.log`.

#![windows_subsystem = "windows"]

fn main() {
    std::process::exit(taskbaar_ctl::watch::run() as i32);
}
