//! Who is calling: an API key in `Authorization: Bearer`, and the
//! workspace it belongs to. There are no user accounts or sessions; a key
//! is the identity.

use axum::async_trait;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::state::AppState;
use crate::workspace::{ApiKey, Workspace};

pub struct Caller {
    pub workspace: Workspace,
    pub key: ApiKey,
}

fn bearer(parts: &Parts) -> Option<&str> {
    let header = parts.headers.get("authorization")?.to_str().ok()?;
    let token = header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))?
        .trim();
    (!token.is_empty()).then_some(token)
}

fn unauthorized(message: &'static str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [("WWW-Authenticate", r#"Bearer realm="foer""#)],
        message,
    )
        .into_response()
}

#[async_trait]
impl FromRequestParts<AppState> for Caller {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer(parts)
            .ok_or_else(|| unauthorized("send an API key as `Authorization: Bearer <key>`"))?;
        let internal = |e: crate::error::Error| {
            tracing::error!(error = %e, "auth lookup failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        };
        let key = ApiKey::verify(&state.db, token)
            .await
            .map_err(internal)?
            .ok_or_else(|| unauthorized("unknown or revoked API key"))?;
        let workspace = Workspace::by_id(&state.db, key.workspace_id)
            .await
            .map_err(internal)?;
        Ok(Caller { workspace, key })
    }
}
