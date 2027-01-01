//! What a command is handed: where this machine's state is, and a client
//! for the server it is logged in to.
//!
//! There is one login per machine (`foer auth login`), kept in the home
//! (`paths`). Every folder on the machine syncs with that server; a
//! folder holds no address and no key.

use std::path::PathBuf;

use anyhow::{Context as _, Result};

use crate::client::Client;

pub mod login;
pub mod paths;

pub use login::Login;

/// Built once, for any command that talks to the server.
pub struct Context {
    pub home: PathBuf,
    pub url: String,
    pub client: Client,
}

impl Context {
    pub fn build() -> Result<Self> {
        let home = paths::home_dir()?;
        let login = Login::load(&home)?
            .context("not logged in: run `foer auth login --url <server> --key <api key>`")?;
        let client = Client::new(&login.url, &login.key)?;
        Ok(Self {
            home,
            url: login.url,
            client,
        })
    }
}
