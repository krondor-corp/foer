use foer_app::config::{Config, Role};
use foer_app::state::AppState;
use foer_app::workspace::{ApiKey, Workspace};
use foer_app::{jobs, server};
use tracing_subscriber::EnvFilter;

const DEFAULT_FILTER: &str =
    "info,sqlx=warn,hyper=warn,reqwest=warn,tower_http=warn,apalis=warn,object_store=warn";

/// Resolves on SIGINT or SIGTERM.
async fn shutdown_signal() {
    let mut terminate =
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(signal) => signal,
            Err(_) => return std::future::pending().await,
        };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
    tracing::info!("shutting down");
}

/// Makes sure there is a workspace to serve and a key to reach it with.
async fn bootstrap(state: &AppState) -> anyhow::Result<()> {
    let ws = Workspace::ensure(&state.db, &state.config.default_workspace, "My workspace").await?;
    let admin = ["write".to_string(), "admin".to_string()];
    if let Some(key) = &state.config.bootstrap_api_key {
        ApiKey::insert(&state.db, ws.id, "bootstrap", &admin, key).await?;
    } else if ApiKey::count(&state.db).await? == 0 {
        // First start with nothing configured: mint an admin key and show
        // it once. Only its hash is stored.
        let (_, plaintext) = ApiKey::create(&state.db, ws.id, "first admin key", &admin).await?;
        tracing::warn!("no API keys existed, created an admin key (shown once): {plaintext}");
    }
    tracing::info!(workspace = %ws.slug, publishable_key = %ws.publishable_key, "workspace ready");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_FILTER));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .init();

    let config = Config::from_env().map_err(|e| anyhow::anyhow!("configuration: {e}"))?;
    let role = config.role;
    tracing::info!(version = env!("CARGO_PKG_VERSION"), ?role, public_url = %config.public_url, "starting foer");

    let state = AppState::from_config(config).await?;
    bootstrap(&state).await?;

    // One signal, fanned out to both halves.
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        shutdown_signal().await;
        stop_tx.send(true).ok();
    });
    let stopped = |mut rx: tokio::sync::watch::Receiver<bool>| async move {
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    };

    let http = matches!(role, Role::All | Role::Server)
        .then(|| tokio::spawn(server::serve(state.clone(), stopped(stop_rx.clone()))));
    let worker = matches!(role, Role::All | Role::Worker)
        .then(|| tokio::spawn(jobs::work(state.clone(), stopped(stop_rx.clone()))));

    for task in [http, worker].into_iter().flatten() {
        task.await??;
    }
    Ok(())
}
