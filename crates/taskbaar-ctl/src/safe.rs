//! The safe-mode flag file, shared with the mod.

use std::path::PathBuf;

pub fn dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Taskbaar")
}

pub fn flag_path() -> PathBuf {
    dir().join("safe-mode")
}

pub fn is_on() -> bool {
    flag_path().exists()
}

pub fn reason() -> String {
    std::fs::read_to_string(flag_path())
        .map(|text| text.trim().to_string())
        .unwrap_or_else(|_| String::from("no reason recorded"))
}

pub fn enter(reason: &str) {
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(flag_path(), format!("{reason}\r\n"));
}

pub fn clear() -> std::io::Result<()> {
    match std::fs::remove_file(flag_path()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}
