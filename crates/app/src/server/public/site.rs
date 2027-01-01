//! The hosted blog and assets, plus the JSON blog API for sites that
//! render posts themselves.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{key_workspace, not_found, site_workspace, PublicError, PublicResult};
use crate::assets::{self, Asset, Blob, Transform};
use crate::content::{layout, markdown};
use crate::error::Error;
use crate::server::auth::Caller;
use crate::state::AppState;
use crate::workspace::Workspace;

/// A published file, as the public site sees it: the frozen copy only.
#[derive(sqlx::FromRow)]
struct Published {
    content_id: Option<String>,
    path: String,
    slug: String,
    title: String,
    html: String,
    meta: Value,
    published_at: DateTime<Utc>,
}

const PUBLISHED: &str = "SELECT content_id, path,
        COALESCE(slug, '') AS slug, COALESCE(published_title, title, path) AS title,
        published_html AS html, COALESCE(published_meta, '{}'::jsonb) AS meta,
        COALESCE(published_at, updated_at) AS published_at
     FROM file
     WHERE workspace_id = $1 AND kind = $2 AND archived_at IS NULL
       AND published_version IS NOT NULL AND published_html IS NOT NULL";

impl Published {
    fn description(&self) -> Option<&str> {
        self.meta
            .as_object()
            .and_then(|m| markdown::str_field(m, "description"))
    }

    fn date(&self) -> String {
        self.published_at.format("%B %-d, %Y").to_string()
    }

    fn summary(&self, base: &str) -> Value {
        json!({
            "id": self.content_id,
            "path": self.path,
            "slug": self.slug,
            "title": self.title,
            "description": self.description(),
            "published_at": self.published_at,
            "tags": self.meta.get("tags").cloned().unwrap_or_else(|| json!([])),
            "author": self.meta.get("author"),
            // Already a full URL: `image:` is resolved when the post is published.
            "image": self.meta.get("image"),
            "url": format!("{base}/blog/{}", self.slug),
            "meta": self.meta,
        })
    }
}

/// Which posts a caller wants: a folder, a tag.
#[derive(Default)]
struct Filter {
    /// A folder path ending in `/`.
    prefix: Option<String>,
    tag: Option<String>,
}

fn folder(raw: Option<&str>) -> Option<String> {
    raw.map(|p| p.trim().trim_matches('/'))
        .filter(|p| !p.is_empty())
        .map(|p| format!("{p}/"))
}

async fn posts(
    state: &AppState,
    ws: &Workspace,
    limit: i64,
    filter: &Filter,
) -> PublicResult<Vec<Published>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{PUBLISHED}
           AND ($4::text IS NULL OR starts_with(path, $4))
           AND ($5::text IS NULL OR COALESCE(published_meta, '{{}}'::jsonb) -> 'tags' ? $5)
         ORDER BY published_at DESC, slug LIMIT $3"
    )))
    .bind(ws.id)
    .bind("post")
    .bind(limit)
    .bind(&filter.prefix)
    .bind(&filter.tag)
    .fetch_all(&state.db)
    .await?)
}

async fn find(state: &AppState, ws: &Workspace, kind: &str, slug: &str) -> PublicResult<Published> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{PUBLISHED} AND slug = $3")))
        .bind(ws.id)
        .bind(kind)
        .bind(slug)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(not_found)
}

fn html_page(html: String) -> Response {
    ([(header::CACHE_CONTROL, "public, max-age=60")], Html(html)).into_response()
}

pub async fn blog_index(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> PublicResult<Response> {
    let ws = site_workspace(&state, &headers).await?;
    let posts = posts(&state, &ws, 200, &Filter::default()).await?;
    let summaries: Vec<layout::PostSummary<'_>> = posts
        .iter()
        .map(|p| layout::PostSummary {
            title: &p.title,
            slug: &p.slug,
            description: p.description(),
            date: p.date(),
        })
        .collect();
    Ok(html_page(layout::blog_index(&ws.name, &summaries)))
}

pub async fn blog_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(slug): Path<String>,
) -> PublicResult<Response> {
    let ws = site_workspace(&state, &headers).await?;
    let post = find(&state, &ws, "post", &slug).await?;
    Ok(html_page(layout::post(
        &post.title,
        post.description(),
        &post.date(),
        &post.html,
    )))
}

pub async fn blog_feed(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> PublicResult<Response> {
    let ws = site_workspace(&state, &headers).await?;
    let base = ws.public_url(&state.config.public_url);
    let items: Vec<(String, String, String, String)> = posts(&state, &ws, 50, &Filter::default())
        .await?
        .iter()
        .map(|p| {
            (
                p.title.clone(),
                p.slug.clone(),
                p.published_at.to_rfc2822(),
                p.description().unwrap_or("").to_string(),
            )
        })
        .collect();
    Ok((
        [(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")],
        layout::rss(&ws.name, &base, &items),
    )
        .into_response())
}

/// Any other GET.
pub async fn missing() -> PublicError {
    not_found()
}

#[derive(Deserialize)]
pub struct KeyQuery {
    key: Option<String>,
    limit: Option<i64>,
    /// Only posts under this folder, e.g. `krondor-org`.
    prefix: Option<String>,
    tag: Option<String>,
}

/// `GET /api/v1/blog/posts?key=&prefix=&tag=`: published posts,
/// newest first, without their HTML. A site passes its own folder as
/// `prefix` to get its posts and no other site's.
pub async fn api_posts(
    State(state): State<AppState>,
    Query(query): Query<KeyQuery>,
) -> PublicResult<Json<Value>> {
    let ws = key_workspace(&state, query.key.as_deref()).await?;
    let base = ws.public_url(&state.config.public_url);
    let filter = Filter {
        prefix: folder(query.prefix.as_deref()),
        tag: query.tag.filter(|t| !t.is_empty()),
    };
    let posts = posts(
        &state,
        &ws,
        query.limit.unwrap_or(50).clamp(1, 200),
        &filter,
    )
    .await?;
    Ok(Json(
        json!({ "posts": posts.iter().map(|p| p.summary(&base)).collect::<Vec<_>>() }),
    ))
}

/// `GET /api/v1/blog/posts/:slug?key=&prefix=`: one published post, with
/// its HTML. A slug the post used to have still finds it, and the answer
/// then says `redirected_from`, so the site can redirect.
pub async fn api_post(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(query): Query<KeyQuery>,
) -> PublicResult<Response> {
    let ws = key_workspace(&state, query.key.as_deref()).await?;
    let base = ws.public_url(&state.config.public_url);
    let prefix = folder(query.prefix.as_deref());
    let by_slug = sqlx::query_as::<_, Published>(sqlx::AssertSqlSafe(format!(
        "{PUBLISHED} AND slug = $3 AND ($4::text IS NULL OR starts_with(path, $4))
         ORDER BY published_at DESC LIMIT 1"
    )))
    .bind(ws.id)
    .bind("post")
    .bind(&slug)
    .bind(&prefix)
    .fetch_optional(&state.db)
    .await?;
    let (post, renamed) = match by_slug {
        Some(post) => (Some(post), false),
        None => {
            // Slugs are remembered per top-level folder.
            let scope = prefix
                .as_deref()
                .map(|p| p.split('/').next().unwrap_or("").to_string());
            let moved = sqlx::query_as::<_, Published>(sqlx::AssertSqlSafe(format!(
                "{PUBLISHED} AND id IN (
                    SELECT a.file_id FROM slug_alias a
                     WHERE a.workspace_id = $1 AND a.kind = 'post' AND a.slug = $3
                       AND ($4::text IS NULL OR a.scope = $4))
                 ORDER BY published_at DESC LIMIT 1"
            )))
            .bind(ws.id)
            .bind("post")
            .bind(&slug)
            .bind(scope)
            .fetch_optional(&state.db)
            .await?;
            (moved, true)
        }
    };
    // JSON callers get a JSON 404, not the HTML error page.
    let Some(post) = post else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "not_found" }))).into_response());
    };
    let mut body = post.summary(&base);
    if renamed {
        body["redirected_from"] = Value::String(slug);
    }
    body["html"] = Value::String(post.html);
    Ok(Json(body).into_response())
}

#[derive(Deserialize)]
pub struct TransformQuery {
    w: Option<String>,
    h: Option<String>,
    fm: Option<String>,
}

fn asset_response(
    sha256: &str,
    bytes: Bytes,
    content_type: String,
    headers: &HeaderMap,
    variant: bool,
    permanent: bool,
) -> Response {
    // The original's hash names its content; a variant is named by the
    // hash plus what was asked of it.
    let etag = format!("\"{sha256}{}\"", if variant { "-v" } else { "" });
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    let cache = if permanent {
        // A hash URL never changes what it serves.
        "public, max-age=31536000, immutable"
    } else {
        // A path can be re-uploaded, so caches revalidate after a while.
        "public, max-age=300, stale-while-revalidate=86400"
    };
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CACHE_CONTROL, cache.to_string()),
            (header::ETAG, etag),
            // Uploaded HTML or SVG must not run as a page of this origin.
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; sandbox".to_string(),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        bytes,
    )
        .into_response()
}

/// `GET /a/<hash>/<name>`: stored bytes by their hash, forever. This is
/// the URL published posts carry.
/// `GET /a/<path>`: whatever asset is at that path now.
/// `?w=`, `?h=` and `?fm=` resize and convert images on either.
pub async fn asset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(path): Path<String>,
    Query(query): Query<TransformQuery>,
) -> PublicResult<Response> {
    let ws = site_workspace(&state, &headers).await?;
    let wanted = Transform::parse(query.w.as_deref(), query.h.as_deref(), query.fm.as_deref())?;

    if let Some((hash, name)) = path.split_once('/') {
        if !name.contains('/') {
            if let Some(blob) = Blob::by_prefix(&state, ws.id, hash).await? {
                let (bytes, content_type) =
                    assets::serve(&state, &blob.storage_key, &blob.content_type, wanted).await?;
                return Ok(asset_response(
                    &blob.sha256,
                    bytes,
                    content_type,
                    &headers,
                    !wanted.is_identity(),
                    true,
                ));
            }
        }
    }

    if let Some(asset) = Asset::find(&state, ws.id, &path)
        .await?
        .filter(|a| a.status == "ready")
    {
        let (bytes, content_type) =
            assets::serve(&state, &asset.storage_key, &asset.content_type, wanted).await?;
        return Ok(asset_response(
            &asset.sha256,
            bytes,
            content_type,
            &headers,
            !wanted.is_identity(),
            false,
        ));
    }

    Err(not_found())
}

fn require_write(caller: &Caller) -> PublicResult<()> {
    if caller.key.allows(foer_api::Access::Write) {
        return Ok(());
    }
    Err(PublicError(Error::invalid(
        "uploading needs an API key with the `write` scope",
    )))
}

/// `PUT /api/v1/assets/<path>` with an API key: the body becomes the
/// asset. This is what `foer sync` uses; agents without the bytes at hand
/// use request_asset_upload or create_asset_from_url.
pub async fn upload_asset(
    State(state): State<AppState>,
    caller: Caller,
    headers: HeaderMap,
    Path(path): Path<String>,
    body: Bytes,
) -> PublicResult<Json<foer_api::assets::Asset>> {
    require_write(&caller)?;
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .filter(|t| !t.starts_with("application/octet-stream"))
        .map(str::to_string)
        .unwrap_or_else(|| {
            mime_guess::from_path(&path)
                .first_or_octet_stream()
                .to_string()
        });
    let asset = Asset::put(&state, caller.workspace.id, &path, &content_type, body).await?;
    Ok(Json(asset.to_api(
        &caller.workspace.public_url(&state.config.public_url),
    )))
}

/// `GET /api/v1/assets/<path>` with an API key: the original bytes, for
/// `foer sync` to pull. Works for any workspace, whatever host it is on.
pub async fn download_asset(
    State(state): State<AppState>,
    caller: Caller,
    Path(path): Path<String>,
) -> PublicResult<Response> {
    let asset = Asset::get(&state, caller.workspace.id, &path).await?;
    let (bytes, content_type) = assets::serve(
        &state,
        &asset.storage_key,
        &asset.content_type,
        Transform::default(),
    )
    .await?;
    Ok(([(header::CONTENT_TYPE, content_type)], bytes).into_response())
}
