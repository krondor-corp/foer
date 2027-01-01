//! Configuration, read once from the environment.

use std::net::SocketAddr;

/// Which halves of the app this process runs.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Role {
    /// HTTP server and job worker in one process.
    All,
    Server,
    Worker,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub database_url: String,
    pub listen_address: SocketAddr,
    /// Where the default workspace's blog and assets are reachable from
    /// outside, with no trailing slash.
    pub public_url: String,
    pub role: Role,
    /// Slug of the workspace that serves hosts no workspace claims.
    pub default_workspace: String,
    /// If set, an admin key with exactly this value exists after startup.
    pub bootstrap_api_key: Option<String>,

    /// `s3://bucket`, `file:///abs/dir` or `memory://`.
    pub storage_url: String,
    pub s3_endpoint: Option<String>,
    pub s3_region: String,
    pub s3_access_key_id: Option<String>,
    pub s3_secret_access_key: Option<String>,

    /// How many jobs the worker runs at once.
    pub worker_concurrency: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is required")]
    Missing(&'static str),
    #[error("{0} is invalid: {1}")]
    Invalid(&'static str, String),
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let listen = var("LISTEN_ADDRESS").unwrap_or_else(|| "127.0.0.1:45050".into());
        let listen_address: SocketAddr = listen
            .parse()
            .map_err(|e| ConfigError::Invalid("LISTEN_ADDRESS", format!("{e}")))?;
        let role = match var("ROLE").as_deref() {
            None | Some("all") => Role::All,
            Some("server") => Role::Server,
            Some("worker") => Role::Worker,
            Some(other) => return Err(ConfigError::Invalid("ROLE", other.into())),
        };
        Ok(Self {
            database_url: var("DATABASE_URL").ok_or(ConfigError::Missing("DATABASE_URL"))?,
            listen_address,
            public_url: var("PUBLIC_URL")
                .unwrap_or_else(|| format!("http://{listen}"))
                .trim_end_matches('/')
                .to_string(),
            role,
            default_workspace: var("DEFAULT_WORKSPACE").unwrap_or_else(|| "default".into()),
            bootstrap_api_key: var("BOOTSTRAP_API_KEY"),
            storage_url: var("STORAGE_URL").unwrap_or_else(|| "memory://".into()),
            s3_endpoint: var("S3_ENDPOINT"),
            s3_region: var("S3_REGION").unwrap_or_else(|| "us-east-1".into()),
            s3_access_key_id: var("S3_ACCESS_KEY_ID"),
            s3_secret_access_key: var("S3_SECRET_ACCESS_KEY"),
            worker_concurrency: var("WORKER_CONCURRENCY")
                .and_then(|v| v.parse().ok())
                .unwrap_or(4),
        })
    }
}
