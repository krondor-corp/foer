//! Publishing: making a post public.
//!
//! Publishing copies the file's current HTML, title and meta into its
//! `published_*` columns. The public site serves only that copy, so a
//! half-finished edit synced from someone's editor never shows up live.

use chrono::{DateTime, Utc};
use foer_api::files::FileKind;
use foer_api::paths;
use serde_json::{json, Value};
use uuid::Uuid;

use super::{meta, refs, File, COLUMNS};
use crate::error::{Error, Result};
use crate::jobs::Job;
use crate::state::AppState;
use crate::workspace::Workspace;

/// A `date` in front matter: `2026-12-18` or a full RFC 3339 time.
fn meta_date(file: &File) -> Option<DateTime<Utc>> {
    meta::text(&file.meta_map(), "date").and_then(|raw| meta::parse_date(&raw))
}

pub async fn publish(state: &AppState, ws: &Workspace, path: &str) -> Result<File> {
    let file = File::get(state, ws.id, path).await?;
    match file.kind() {
        FileKind::Post => publish_to_site(state, ws, file).await,
    }
}

async fn publish_to_site(state: &AppState, ws: &Workspace, file: File) -> Result<File> {
    // Asset paths become permanent URLs here: the published copy keeps the
    // images it was published with, whatever happens to the files later.
    let html = file.public_html(state, ws).await?;
    let slug = file.slug.clone().unwrap_or_default();
    if slug.is_empty() {
        return Err(Error::invalid(format!(
            "`{}` has no slug: give it a `slug:` or a name",
            file.path
        )));
    }

    // A post's slug is unique within its top-level folder, the unit a site
    // loads.
    let taken: Option<String> = sqlx::query_scalar(
        "SELECT path FROM file
         WHERE workspace_id = $1 AND kind = $2 AND slug = $3 AND id <> $4
           AND published_version IS NOT NULL AND archived_at IS NULL
           AND (CASE WHEN position('/' in path) > 0 THEN split_part(path, '/', 1) ELSE '' END) = $5",
    )
    .bind(ws.id)
    .bind(&file.kind)
    .bind(&slug)
    .bind(file.id)
    .bind(paths::top_folder(&file.path))
    .fetch_optional(&state.db)
    .await?;
    if let Some(other) = taken {
        return Err(Error::conflict(format!(
            "`{other}` is already published as `{slug}` in the same top-level folder: give one of them another `slug:`"
        )));
    }

    // `image:` is a path beside the file; readers get its URL.
    let mut meta = file.meta_map();
    if let Some(image) = meta::text(&meta, "image") {
        let assets = crate::assets::hashes(state, ws.id).await?;
        let public_url = ws.public_url(&state.config.public_url);
        let url = refs::resolve_path(&image, &file.path, &public_url, &assets)
            .map_err(|missing| Error::conflict(file.missing_assets(&[missing])))?;
        meta.insert("image".into(), Value::String(url));
    }

    // A `date` in front matter wins; otherwise the first publish sets the
    // date and republishing keeps it.
    let published_at = meta_date(&file)
        .or(file.published_at)
        .unwrap_or_else(Utc::now);
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE file SET status = 'published', scheduled_for = NULL, published_at = $2,
            published_version = version, published_html = $3,
            published_meta = $4, published_title = title, publish_result = NULL
         WHERE id = $1 RETURNING {COLUMNS}"
    )))
    .bind(file.id)
    .bind(published_at)
    .bind(html)
    .bind(Value::Object(meta))
    .fetch_one(&state.db)
    .await?)
}

pub async fn unpublish(state: &AppState, ws: &Workspace, path: &str) -> Result<File> {
    let file = File::get(state, ws.id, path).await?;
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE file SET status = 'draft', scheduled_for = NULL, published_version = NULL,
            published_html = NULL, published_meta = NULL, published_title = NULL
         WHERE id = $1 RETURNING {COLUMNS}"
    )))
    .bind(file.id)
    .fetch_one(&state.db)
    .await?)
}

/// Schedules a publish, or with `None` cancels one.
pub async fn schedule(
    state: &AppState,
    ws: &Workspace,
    path: &str,
    at: Option<DateTime<Utc>>,
) -> Result<File> {
    let file = File::get(state, ws.id, path).await?;
    let Some(at) = at else {
        if file.status != "scheduled" {
            return Err(Error::conflict(format!("`{path}` is not scheduled")));
        }
        // Back to what it was: a published post stays published.
        return Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "UPDATE file SET scheduled_for = NULL,
                status = CASE WHEN published_version IS NULL THEN 'draft' ELSE 'published' END
             WHERE id = $1 RETURNING {COLUMNS}"
        )))
        .bind(file.id)
        .fetch_one(&state.db)
        .await?);
    };
    if at <= Utc::now() {
        return Err(Error::invalid(
            "`at` is in the past: use publish to publish now",
        ));
    }
    let file: File = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "UPDATE file SET status = 'scheduled', scheduled_for = $2 WHERE id = $1 RETURNING {COLUMNS}"
    )))
    .bind(file.id)
    .bind(at)
    .fetch_one(&state.db)
    .await?;
    state
        .jobs
        .push_at(
            Job::PublishScheduled {
                file_id: file.id,
                at,
            },
            Some(at),
        )
        .await?;
    Ok(file)
}

/// The scheduled-publish job. Does nothing unless the file is still
/// scheduled for exactly `at`: rescheduling or canceling leaves the old job
/// in the queue, and this check is what disarms it.
pub async fn run_scheduled(state: &AppState, file_id: Uuid, at: DateTime<Utc>) -> Result<()> {
    let Some(file) = File::by_id(state, file_id).await? else {
        return Ok(());
    };
    let same_time = file
        .scheduled_for
        .is_some_and(|s| (s - at).num_milliseconds().abs() < 1000);
    if file.status != "scheduled" || !same_time {
        return Ok(());
    }
    let ws = Workspace::by_id(&state.db, file.workspace_id).await?;
    match publish(state, &ws, &file.path).await {
        Ok(_) => Ok(()),
        // Retrying would not fix a missing asset or a slug clash: record
        // why, so list_files shows it, and stop.
        Err(e @ (Error::Conflict(_) | Error::Invalid(_) | Error::NotFound(_))) => {
            sqlx::query("UPDATE file SET status = 'failed', scheduled_for = NULL, publish_result = $2 WHERE id = $1")
                .bind(file_id)
                .bind(json!({ "error": e.to_string() }))
                .execute(&state.db)
                .await?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}
