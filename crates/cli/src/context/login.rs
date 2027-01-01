//! `$FOER_HOME/config.toml`: the one server this machine is logged in to.

use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::paths;

#[derive(Clone, Serialize, Deserialize)]
pub struct Login {
    /// The server, without a trailing slash.
    pub url: String,
    pub key: String,
}

impl Login {
    /// `None` when nobody has logged in.
    pub fn load(home: &Path) -> Result<Option<Self>> {
        let path = paths::config_file(home);
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .map(Some)
                .with_context(|| format!("`{}` is not valid", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("could not read `{}`", path.display())),
        }
    }

    /// Saved readable by the owner only: it holds an API key.
    pub fn save(&self, home: &Path) -> Result<()> {
        fs::create_dir_all(home)?;
        let path = paths::config_file(home);
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&path)
            .with_context(|| format!("could not write `{}`", path.display()))?
            .write_all(toml::to_string(self)?.as_bytes())?;
        Ok(())
    }

    /// True when there was a login to forget.
    pub fn forget(home: &Path) -> Result<bool> {
        match fs::remove_file(paths::config_file(home)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}
