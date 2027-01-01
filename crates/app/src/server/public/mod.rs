//! Everything foer serves without an API key: the hosted blog, assets and
//! the JSON blog API. What says whose data a request gets is one of:
//!   - the Host header (which workspace's site this is),
//!   - a publishable key (the blog JSON API).

mod site;

use axum::extract::DefaultBodyLimit;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, put};
use axum::Router;
use tower_http::cors::CorsLayer;

use crate::content::layout;
use crate::error::Error;
use crate::state::AppState;
use crate::workspace::Workspace;

pub fn router() -> Router<AppState> {
    // Called from other sites' pages, so open to any origin. These routes
    // carry no cookies and accept only a publishable key.
    let browser_api = Router::new()
        .route("/api/v1/blog/posts", get(site::api_posts))
        .route("/api/v1/blog/posts/:slug", get(site::api_post))
        .layer(CorsLayer::permissive());

    Router::new()
        .merge(browser_api)
        .route(
            "/api/v1/assets/*path",
            put(site::upload_asset)
                .get(site::download_asset)
                .layer(DefaultBodyLimit::max(
                    crate::assets::MAX_BYTES as usize + 1024,
                )),
        )
        .route("/a/*path", get(site::asset))
        .route("/blog", get(site::blog_index))
        .route("/blog/feed.xml", get(site::blog_feed))
        .route("/blog/:slug", get(site::blog_post))
        .fallback(get(site::missing))
}

/// An error on a public route, as a response. Public pages never show
/// internals: a database error is logged and reads as a plain 500.
pub struct PublicError(Error);

impl From<Error> for PublicError {
    fn from(e: Error) -> Self {
        Self(e)
    }
}

impl From<sqlx::Error> for PublicError {
    fn from(e: sqlx::Error) -> Self {
        Self(Error::Db(e))
    }
}

impl IntoResponse for PublicError {
    fn into_response(self) -> Response {
        let (status, message) = match &self.0 {
            Error::NotFound(_) => (StatusCode::NOT_FOUND, "Not found".to_string()),
            Error::Invalid(m) => (StatusCode::BAD_REQUEST, m.clone()),
            Error::Conflict(m) => (StatusCode::CONFLICT, m.clone()),
            Error::Upstream(_) | Error::Db(_) => {
                tracing::error!(error = %self.0, "public route failed");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Something went wrong".to_string(),
                )
            }
        };
        (status, Html(layout::message(&message, ""))).into_response()
    }
}

pub type PublicResult<T> = Result<T, PublicError>;

fn not_found() -> PublicError {
    PublicError(Error::not_found("page"))
}

/// The workspace whose site this request is for: the one that claims the
/// Host header, else the default workspace.
async fn site_workspace(state: &AppState, headers: &HeaderMap) -> PublicResult<Workspace> {
    if let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) {
        if let Some(ws) = Workspace::by_host(&state.db, host).await? {
            return Ok(ws);
        }
    }
    Workspace::by_slug(&state.db, &state.config.default_workspace)
        .await?
        .ok_or_else(not_found)
}

/// The workspace a publishable key belongs to.
async fn key_workspace(state: &AppState, key: Option<&str>) -> PublicResult<Workspace> {
    let key = key
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| PublicError(Error::invalid("missing publishable key (`key`)")))?;
    Workspace::by_publishable_key(&state.db, key)
        .await?
        .ok_or_else(|| PublicError(Error::invalid("unknown publishable key")))
}
