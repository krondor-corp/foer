//! The delivery layer: HTTP in, subjects out. Subject modules never import
//! from here.

pub mod auth;
pub mod procedures;
mod public;
pub mod rpc;

use std::net::SocketAddr;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Router;
use tower_http::trace::TraceLayer;

use crate::state::AppState;

/// `GET /healthz`: 200 when the database answers.
async fn health(State(state): State<AppState>) -> StatusCode {
    match sqlx::query("SELECT 1").execute(&state.db).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route(
            "/rpc",
            // A whole file travels in one write_file call.
            post(rpc::handler).layer(DefaultBodyLimit::max(crate::content::MAX_SOURCE_BYTES * 2)),
        )
        .merge(public::router())
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Serves HTTP until `shutdown` resolves, then drains open requests.
pub async fn serve(
    state: AppState,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let address = state.config.listen_address;
    let listener = tokio::net::TcpListener::bind(address).await?;
    tracing::info!("listening on http://{address}");
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await?;
    Ok(())
}
