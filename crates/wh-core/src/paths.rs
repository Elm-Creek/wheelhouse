//! Where Wheelhouse keeps its files. `WHEELHOUSE_HOME` overrides the default,
//! which lets several daemons run side by side on one machine.

use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 47600;

pub fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("WHEELHOUSE_HOME") {
        return PathBuf::from(h);
    }
    let user = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        user.join("Library/Application Support/wheelhouse")
    } else {
        match std::env::var_os("XDG_DATA_HOME") {
            Some(x) => PathBuf::from(x).join("wheelhouse"),
            None => user.join(".local/share/wheelhouse"),
        }
    }
}

pub fn socket(home: &Path) -> PathBuf {
    home.join("wheelhoused.sock")
}

pub fn database(home: &Path) -> PathBuf {
    home.join("wheelhouse.db")
}

pub fn config(home: &Path) -> PathBuf {
    home.join("config.toml")
}

pub fn log(home: &Path) -> PathBuf {
    home.join("wheelhoused.log")
}
