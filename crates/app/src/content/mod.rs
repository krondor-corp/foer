//! The workspace's content files. A blog post is a text file addressed by
//! path; the end of its name says it is one (`foer_api::paths`), and
//! folders mean nothing here and nest freely. That is what lets a
//! workspace be a folder on someone's disk, edited in their own editor and
//! synced by `foer sync`.
//!
//! A file's source is what the author owns. Everything else on the row
//! (title, slug, HTML) is derived from it on every write, and publish
//! state is kept apart from it, so syncing never has to merge anything but
//! text.
//!
//! One thing is written into the source by the server: the `id` of a
//! post. It travels with the file, so the same id at a new path is a move,
//! and history and publish state stay with it.

pub mod layout;
pub mod markdown;
pub mod meta;
pub mod publish;
pub mod refs;

use std::borrow::Cow;

use chrono::{DateTime, Utc};
use foer_api::files::{FileInfo, FileKind};
use foer_api::paths::{self, kind_of};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{Error, Result};
use crate::search;
use crate::state::AppState;
use crate::workspace::{random_token, sha256_hex, Workspace};

/// Largest source a file may hold.
pub const MAX_SOURCE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct File {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub path: String,
    pub kind: String,
    pub source: String,
    pub sha256: String,
    pub version: i32,
    pub meta: Value,
    pub title: Option<String>,
    pub slug: Option<String>,
    /// The id written in the source, for posts.
    pub content_id: Option<String>,
    pub rendered_html: Option<String>,
    pub rendered_text: Option<String>,
    pub status: String,
    pub scheduled_for: Option<DateTime<Utc>>,
    pub published_at: Option<DateTime<Utc>>,
    pub published_version: Option<i32>,
    pub published_html: Option<String>,
    pub published_meta: Option<Value>,
    pub published_title: Option<String>,
    pub publish_result: Option<Value>,
    pub updated_at: DateTime<Utc>,
}

/// Every query that returns a `File` selects these from `file`, unaliased.
pub(crate) const COLUMNS: &str = "id, workspace_id, path, kind, source, sha256, version, meta, title, slug, \
     content_id, rendered_html, rendered_text, status, scheduled_for, published_at, \
     published_version, published_html, published_meta, published_title, publish_result, updated_at";

/// Checks the shape of a workspace path: relative, forward slashes, no
/// `..`, plain characters. Shared by posts and assets.
pub fn clean_path(raw: &str) -> Result<String> {
    let path = raw.trim().trim_start_matches("./");
    if path.is_empty() || path.len() > 300 {
        return Err(Error::invalid("a path must be 1 to 300 characters"));
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(Error::invalid(format!(
            "`{raw}`: paths are relative to the workspace, like `site/blog/hello.blog.md`"
        )));
    }
    for segment in path.split('/') {
        let ok = !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !ok {
            return Err(Error::invalid(format!(
                "`{raw}`: each part of a path may use letters, digits, `.`, `_` and `-`"
            )));
        }
    }
    Ok(path.to_string())
}

/// Checks and normalizes the path of a content file.
pub fn validate_path(raw: &str) -> Result<String> {
    let path = clean_path(raw)?;
    if !paths::is_content(&path) {
        return Err(Error::invalid(format!(
            "`{raw}` is not a post: a post's name ends in `.blog.md`. Anything else a post points at is an asset: upload it with request_asset_upload or `foer sync`"
        )));
    }
    Ok(path)
}

pub(crate) fn slugify(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// The slug of a post: `slug:` in its front matter, else its name (the
/// folder's name for an `index` file).
fn named_slug(path: &str, meta: &Map<String, Value>) -> String {
    meta::text(meta, "slug")
        .map(|s| slugify(&s))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slugify(paths::stem(path)))
}

/// Everything derived from a source.
struct Derived {
    meta: Value,
    title: Option<String>,
    slug: Option<String>,
    html: Option<String>,
    text: Option<String>,
    /// Why this source cannot be stored: bad front matter.
    reject: Option<String>,
}

fn derive(path: &str, kind: FileKind, source: &str) -> Derived {
    let fallback_title = paths::stem(path).replace(['-', '_'], " ");
    let parsed = markdown::parse(source);
    let reject = parsed
        .meta_error
        .clone()
        .or_else(|| meta::validate(kind, &parsed.meta).err());
    Derived {
        title: Some(meta::text(&parsed.meta, "title").unwrap_or(fallback_title)),
        slug: Some(named_slug(path, &parsed.meta)),
        html: Some(markdown::to_html(&parsed.body)),
        text: Some(markdown::to_text(&parsed.body)),
        reject,
        meta: Value::Object(parsed.meta),
    }
}

impl File {
    pub fn kind(&self) -> FileKind {
        FileKind::parse(&self.kind).unwrap_or(FileKind::Post)
    }

    pub fn meta_map(&self) -> Map<String, Value> {
        self.meta.as_object().cloned().unwrap_or_default()
    }

    pub fn public_url(&self, base: &str) -> Option<String> {
        // Live means a published copy exists, whatever the status says: a
        // published post that is scheduled to be republished is still up.
        self.published_version?;
        let slug = self.slug.as_deref()?;
        match self.kind() {
            FileKind::Post => Some(format!("{base}/blog/{slug}")),
        }
    }

    pub fn to_api(&self, public_base: &str) -> FileInfo {
        FileInfo {
            id: self.content_id.clone(),
            path: self.path.clone(),
            kind: self.kind(),
            version: self.version,
            sha256: self.sha256.clone(),
            size_bytes: self.source.len() as u64,
            title: self.title.clone(),
            slug: self.slug.clone(),
            status: self.status.clone(),
            scheduled_for: self.scheduled_for,
            published_at: self.published_at,
            published_version: self.published_version,
            unpublished_changes: self.published_version.is_some_and(|v| v != self.version),
            url: self.public_url(public_base),
            updated_at: self.updated_at,
        }
    }

    pub async fn by_id(state: &AppState, id: Uuid) -> Result<Option<File>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM file WHERE id = $1"
        )))
        .bind(id)
        .fetch_optional(&state.db)
        .await?)
    }

    pub async fn find(state: &AppState, workspace_id: Uuid, path: &str) -> Result<Option<File>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM file WHERE workspace_id = $1 AND path = $2 AND archived_at IS NULL"
        )))
        .bind(workspace_id)
        .bind(path.trim().trim_start_matches("./"))
        .fetch_optional(&state.db)
        .await?)
    }

    pub async fn get(state: &AppState, workspace_id: Uuid, path: &str) -> Result<File> {
        Self::find(state, workspace_id, path)
            .await?
            .ok_or_else(|| Error::not_found(format!("file `{path}`")))
    }

    pub async fn list(
        state: &AppState,
        workspace_id: Uuid,
        prefix: Option<&str>,
    ) -> Result<Vec<File>> {
        let prefix = prefix
            .map(|p| format!("{}/", p.trim().trim_matches('/')))
            .filter(|p| p != "/");
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM file
             WHERE workspace_id = $1 AND archived_at IS NULL
               AND ($2::text IS NULL OR starts_with(path, $2))
             ORDER BY path"
        )))
        .bind(workspace_id)
        .bind(prefix)
        .fetch_all(&state.db)
        .await?)
    }

    /// Creates the file or replaces its source. Returns the file and
    /// whether anything changed. `base_version` makes the write
    /// conditional: `Some(0)` only creates, `Some(n)` only replaces
    /// version `n`.
    ///
    /// The stored source can differ from `content`: a post with no `id`
    /// gets one written in.
    pub async fn write(
        state: &AppState,
        ws: &Workspace,
        path: &str,
        content: &str,
        base_version: Option<i32>,
    ) -> Result<(File, bool)> {
        let path = validate_path(path)?;
        Self::store(state, ws, &path, content, base_version, None).await
    }

    /// Moves a file. Its id, history and publish state move with it.
    pub async fn rename(state: &AppState, ws: &Workspace, from: &str, to: &str) -> Result<File> {
        let file = Self::get(state, ws.id, from).await?;
        let to = validate_path(to)?;
        if Self::find(state, ws.id, &to).await?.is_some() {
            return Err(Error::conflict(format!("`{to}` already exists")));
        }
        let source = file.source.clone();
        let (moved, _) = Self::store(state, ws, &to, &source, None, Some(file)).await?;
        Ok(moved)
    }

    /// The one place a source is stored. With `moving`, that row takes the
    /// new path; otherwise the row at `path` is replaced or created.
    async fn store(
        state: &AppState,
        ws: &Workspace,
        path: &str,
        content: &str,
        base_version: Option<i32>,
        moving: Option<File>,
    ) -> Result<(File, bool)> {
        if content.len() > MAX_SOURCE_BYTES {
            return Err(Error::invalid(format!(
                "a file may hold at most {} KiB of text",
                MAX_SOURCE_BYTES / 1024
            )));
        }
        let kind = kind_of(path)
            .ok_or_else(|| Error::invalid(format!("`{path}` is not a content file")))?;
        let given = paths::find_id(path, content);
        if let Some(id) = &given {
            if !paths::is_id(id) {
                return Err(Error::invalid(format!(
                    "`{path}`: `id: {id}` is not an id (6 to 32 lowercase letters and digits). Delete the line and foer writes one"
                )));
            }
        }

        let mut tx = state.db.begin().await?;
        let is_move = moving.is_some();
        let existing: Option<File> = match &moving {
            Some(file) => sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM file WHERE id = $1 AND archived_at IS NULL FOR UPDATE"
            )))
            .bind(file.id)
            .fetch_optional(&mut *tx)
            .await?,
            None => sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM file WHERE workspace_id = $1 AND path = $2 AND archived_at IS NULL FOR UPDATE"
            )))
            .bind(ws.id)
            .bind(path)
            .fetch_optional(&mut *tx)
            .await?,
        };
        if is_move && existing.is_none() {
            return Err(Error::not_found("the file being moved"));
        }

        let current = existing.as_ref().map_or(0, |f| f.version);
        if let Some(base) = base_version {
            if base != current {
                return Err(Error::conflict(match current {
                    0 => format!("`{path}` does not exist (base_version {base})"),
                    _ => format!(
                        "`{path}` is at version {current}, not {base}: someone changed it. Read it again and reapply your edit"
                    ),
                }));
            }
        }

        if let Some(id) = &given {
            let other: Option<String> = sqlx::query_scalar(
                "SELECT path FROM file
                 WHERE workspace_id = $1 AND content_id = $2 AND archived_at IS NULL
                   AND id IS DISTINCT FROM $3",
            )
            .bind(ws.id)
            .bind(id)
            .bind(existing.as_ref().map(|f| f.id))
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(other) = other {
                return Err(Error::conflict(format!(
                    "`{path}` has the same id as `{other}` (`{id}`). If you moved the file, use move_file (`foer sync` does that itself). If you copied it, delete the `id` line from the copy"
                )));
            }
        }
        let content_id = given
            .clone()
            .or_else(|| existing.as_ref().and_then(|f| f.content_id.clone()))
            .unwrap_or_else(|| random_token(10));
        let source: Cow<'_, str> = match &given {
            None => Cow::Owned(paths::insert_id(content, &content_id)),
            Some(_) => Cow::Borrowed(content),
        };
        let sha = sha256_hex(source.as_bytes());
        if let (Some(file), false) = (&existing, is_move) {
            if file.sha256 == sha {
                return Ok((file.clone(), false));
            }
        }

        let derived = derive(path, kind, &source);
        if let Some(why) = &derived.reject {
            return Err(Error::invalid(format!("`{path}`: {why}")));
        }
        let version = current + 1;

        let file: File = match &existing {
            Some(file) => {
                // A slug readers may still follow is remembered.
                let old_slug = file.slug.clone().unwrap_or_default();
                let old_kind = file.kind();
                let remembered = file.published_version.is_some();
                let moved_on = derived.slug.as_deref() != Some(old_slug.as_str())
                    || paths::top_folder(&file.path) != paths::top_folder(path)
                    || old_kind != kind;
                if remembered && moved_on && !old_slug.is_empty() {
                    sqlx::query(
                        "INSERT INTO slug_alias (workspace_id, kind, scope, slug, file_id)
                         VALUES ($1, $2, $3, $4, $5)
                         ON CONFLICT (workspace_id, kind, scope, slug) DO UPDATE SET file_id = EXCLUDED.file_id",
                    )
                    .bind(ws.id)
                    .bind(old_kind.as_str())
                    .bind(paths::top_folder(&file.path))
                    .bind(&old_slug)
                    .bind(file.id)
                    .execute(&mut *tx)
                    .await?;
                }
                if is_move {
                    search::remove(&mut tx, &file.kind, file.id).await?;
                }
                sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "UPDATE file SET path = $2, source = $3, sha256 = $4, version = $5, kind = $6, updated_at = now(),
                        content_id = $7, meta = $8, title = $9, slug = $10,
                        rendered_html = $11, rendered_text = $12
                     WHERE id = $1 RETURNING {COLUMNS}"
                )))
                .bind(file.id)
                .bind(path)
                .bind(source.as_ref())
                .bind(&sha)
                .bind(version)
                .bind(kind.as_str())
                .bind(&content_id)
                .bind(&derived.meta)
                .bind(&derived.title)
                .bind(&derived.slug)
                .bind(&derived.html)
                .bind(&derived.text)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| unique(e, path))?
            }
            None => sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "INSERT INTO file (workspace_id, path, kind, source, sha256, version, meta, title, slug,
                                   content_id, rendered_html, rendered_text)
                 VALUES ($1, $2, $3, $4, $5, 1, $6, $7, $8, $9, $10, $11)
                 RETURNING {COLUMNS}"
            )))
            .bind(ws.id)
            .bind(path)
            .bind(kind.as_str())
            .bind(source.as_ref())
            .bind(&sha)
            .bind(&derived.meta)
            .bind(&derived.title)
            .bind(&derived.slug)
            .bind(&content_id)
            .bind(&derived.html)
            .bind(&derived.text)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| unique(e, path))?,
        };
        file.index(&mut tx).await?;
        tx.commit().await?;
        Ok((file, true))
    }

    async fn index(&self, tx: &mut sqlx::PgConnection) -> Result<()> {
        let body = self.rendered_text.as_deref().unwrap_or(&self.source);
        search::index(
            tx,
            self.workspace_id,
            &self.kind,
            self.id,
            &self.path,
            &format!("{} {}", self.title.as_deref().unwrap_or(""), self.path),
            body,
        )
        .await
    }

    pub async fn archive(state: &AppState, workspace_id: Uuid, path: &str) -> Result<()> {
        let file = Self::get(state, workspace_id, path).await?;
        let mut tx = state.db.begin().await?;
        sqlx::query("UPDATE file SET archived_at = now(), status = 'draft', scheduled_for = NULL WHERE id = $1")
            .bind(file.id)
            .execute(&mut *tx)
            .await?;
        search::remove(&mut tx, &file.kind, file.id).await?;
        tx.commit().await?;
        Ok(())
    }

    /// The HTML of a post's current source.
    pub fn require_rendered(&self) -> Result<&str> {
        self.rendered_html
            .as_deref()
            .ok_or_else(|| Error::conflict(format!("`{}` has no HTML yet", self.path)))
    }

    /// The post's HTML as readers get it: every path to an asset turned
    /// into that asset's permanent URL. Fails when the file is not a post
    /// or points at an asset that is not there.
    pub async fn public_html(&self, state: &AppState, ws: &Workspace) -> Result<String> {
        let html = self.require_rendered()?;
        let assets = crate::assets::hashes(state, ws.id).await?;
        let public_url = ws.public_url(&state.config.public_url);
        refs::resolve(html, &self.path, &public_url, &assets)
            .map_err(|missing| Error::conflict(self.missing_assets(&missing)))
    }

    pub(crate) fn missing_assets(&self, missing: &[String]) -> String {
        let listed: Vec<String> = missing.iter().map(|m| format!("`{m}`")).collect();
        format!(
            "`{}` refers to {} which {} not in the workspace. Paths are relative to the file: add the asset there (`foer sync` uploads it) or fix the path",
            self.path,
            listed.join(", "),
            if missing.len() == 1 { "is" } else { "are" }
        )
    }
}

fn unique(e: sqlx::Error, path: &str) -> Error {
    match &e {
        sqlx::Error::Database(db) if db.is_unique_violation() => Error::conflict(format!(
            "`{path}` or a file with its id was created by someone else just now: read it and retry"
        )),
        _ => Error::Db(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_validated() {
        assert_eq!(
            validate_path("./site/blog/hello.blog.md").unwrap(),
            "site/blog/hello.blog.md"
        );
        assert_eq!(
            validate_path("a/b/c/d/e/x.blog.md").unwrap(),
            "a/b/c/d/e/x.blog.md"
        );
        for bad in [
            "",
            "/etc/passwd",
            "blog/../x.blog.md",
            "blog//x.blog.md",
            "blog/x y.blog.md",
            "blog/notes.md",
            "blog/photo.png",
            "blog/x.exe",
            "blog/",
        ] {
            assert!(validate_path(bad).is_err(), "{bad} should be refused");
        }
        // An asset path is any clean path.
        assert_eq!(
            clean_path("site/blog/launch/1.png").unwrap(),
            "site/blog/launch/1.png"
        );
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("  Hello, World! "), "hello-world");

        let d = derive(
            "site/blog/2026-launch.blog.md",
            FileKind::Post,
            "---\ntitle: We launched\n---\n\nHi.",
        );
        assert_eq!(d.slug.as_deref(), Some("2026-launch"));
        assert_eq!(d.title.as_deref(), Some("We launched"));
        assert!(d.reject.is_none());
        assert!(d.html.unwrap().contains("<p>Hi.</p>"));

        // `slug:` wins over the name, and a folder names its index file.
        let d = derive(
            "site/blog/x.blog.md",
            FileKind::Post,
            "---\ntitle: T\nslug: Custom Slug\n---\n",
        );
        assert_eq!(d.slug.as_deref(), Some("custom-slug"));
        let d = derive(
            "site/blog/more-in-depth/index.blog.md",
            FileKind::Post,
            "---\ntitle: T\n---\n",
        );
        assert_eq!(d.slug.as_deref(), Some("more-in-depth"));
    }

    #[test]
    fn bad_front_matter_is_a_reason_not_to_store() {
        let d = derive("b/x.blog.md", FileKind::Post, "---\ntittle: Oops\n---\n");
        assert!(d.reject.unwrap().contains("unknown key `tittle`"));
        let d = derive(
            "b/x.blog.md",
            FileKind::Post,
            "# No title in front matter\n",
        );
        assert!(d.reject.unwrap().contains("needs a `title`"));
        let d = derive(
            "b/x.blog.md",
            FileKind::Post,
            "---\ntitle: [unclosed\n---\n",
        );
        assert!(d.reject.unwrap().contains("not valid YAML"));
    }
}
