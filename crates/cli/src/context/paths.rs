//! Where foer keeps what this machine knows: one directory, the home.
//!
//! Resolved, first match wins:
//!
//! 1. `$FOER_HOME`
//! 2. `$XDG_CONFIG_HOME/foer`
//! 3. `~/.config/foer`
//!
//! A debug build (anything but `--release`) puts the default under
//! `debug/`, so a binary built from a checkout and pointed at a local
//! server never shares a login with the installed one. `$FOER_HOME` is
//! used as given.
//!
//! ```text
//! $FOER_HOME/
//! └── config.toml      the server and the API key (`foer auth login`)
//! ```
//!
//! A workspace folder keeps its own `.foer/state.json` (what was last
//! synced), and nothing about the server but its address.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

fn with_profile(base: PathBuf) -> PathBuf {
    if cfg!(debug_assertions) {
        base.join("debug")
    } else {
        base
    }
}

pub fn home_dir() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("FOER_HOME") {
        return Ok(PathBuf::from(home));
    }
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(xdg) => PathBuf::from(xdg).join("foer"),
        None => dirs::home_dir()
            .context("could not find your home directory: set FOER_HOME")?
            .join(".config")
            .join("foer"),
    };
    Ok(with_profile(base))
}

pub fn config_file(home: &Path) -> PathBuf {
    home.join("config.toml")
}
