//! The safe-mode flag: a file whose presence makes the mod stay inert.
//!
//! It is written when the mod panics inside explorer.exe, or by the controller
//! when explorer crashes repeatedly right after being injected. Removed with
//! `taskbaar-ctl safe-mode off`.

use std::path::PathBuf;

pub fn flag_path() -> PathBuf {
    crate::log::dir().join("safe-mode")
}

pub fn is_on() -> bool {
    flag_path().exists()
}

pub fn enter(reason: &str) {
    let _ = std::fs::write(flag_path(), format!("{}\r\n", reason));
}

/// Text of a panic payload, for the log.
pub fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    }
}
