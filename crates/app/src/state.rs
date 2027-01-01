//! Shared application state: one clone per request and per job.

use std::sync::Arc;

use crate::config::Config;
use crate::db::Db;
use crate::jobs::Jobs;
use crate::server::procedures::{self, ProcedureRegistry};
use crate::storage::Storage;

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub config: Arc<Config>,
    pub storage: Storage,
    pub jobs: Jobs,
    pub http: reqwest::Client,
    pub procedures: ProcedureRegistry,
}

impl AppState {
    pub async fn from_config(config: Config) -> anyhow::Result<Self> {
        let db = crate::db::connect(&config.database_url).await?;
        crate::db::migrate(&db).await?;
        let storage = Storage::from_config(&config)?;
        let jobs = Jobs::queue(&db);
        Ok(Self::assemble(config, db, storage, jobs))
    }

    /// Builds the state from parts. Tests pass in-memory storage and a
    /// manual job queue.
    pub fn assemble(config: Config, db: Db, storage: Storage, jobs: Jobs) -> Self {
        let procedures = procedures::registry();
        Self {
            http: reqwest::Client::builder()
                .user_agent(concat!("foer/", env!("CARGO_PKG_VERSION")))
                .timeout(std::time::Duration::from_secs(30))
                // The only outbound calls go to URLs callers hand us
                // (create_asset_from_url). Following redirects would let such
                // a URL bounce to an address the up-front check refused.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_default(),
            procedures,
            db,
            config: Arc::new(config),
            storage,
            jobs,
        }
    }
}
