//! Assets: images, fonts and small downloads. They sit anywhere in the
//! workspace tree, beside the files that use them.
//!
//! Bytes are stored once per workspace under their SHA-256 (`blob`), and
//! an asset row is a path pointing at a blob. That gives every run of
//! bytes a permanent URL, `/a/<hash>/<name>`: it survives the asset being
//! moved, replaced or removed, so a published post keeps
//! the image it went out with. `/a/<path>` serves whatever is at a path
//! now. Blobs are never deleted here.
//!
//! Images can be resized and converted on the way out (`?w=800&fm=webp`)
//! with the `image` crate; each variant is made once and kept next to the
//! original. That is the whole transformation story: no video, no PDF, no
//! cropping modes.

use std::io::Cursor;
use std::time::Duration;

use bytes::Bytes;
use chrono::{DateTime, Utc};
use foer_api::paths;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader};
use uuid::Uuid;

use crate::content::refs;
use crate::error::{Error, Result};
use crate::search;
use crate::state::AppState;
use crate::workspace::sha256_hex;

pub const MAX_BYTES: u64 = 25 * 1024 * 1024;
/// Largest edge a resize may ask for.
const MAX_EDGE: u32 = 4000;
const UPLOAD_URL_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Asset {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub path: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub storage_key: String,
    pub pending_key: Option<String>,
    pub pending_content_type: Option<String>,
    pub status: String,
    pub version: i32,
    pub updated_at: DateTime<Utc>,
}

const COLUMNS: &str =
    "id, workspace_id, path, content_type, size_bytes, sha256, width, height, storage_key, \
     pending_key, pending_content_type, status, version, updated_at";

/// Stored bytes, named by their hash.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Blob {
    pub sha256: String,
    pub storage_key: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub width: Option<i32>,
    pub height: Option<i32>,
}

const BLOB_COLUMNS: &str = "sha256, storage_key, content_type, size_bytes, width, height";

/// Normalizes an asset path: any workspace path that is not a post.
pub fn validate_path(raw: &str) -> Result<String> {
    let path = crate::content::clean_path(raw.trim().trim_start_matches('/'))?;
    if paths::is_content(&path) {
        return Err(Error::invalid(format!(
            "`{raw}` is a post, not an asset: write it with write_file"
        )));
    }
    Ok(path)
}

/// Checks a content type against what foer hosts.
pub fn validate_content_type(raw: &str) -> Result<String> {
    let content_type = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if content_type.starts_with("video/")
        || content_type.starts_with("audio/")
        || content_type == "application/pdf"
    {
        return Err(Error::invalid(format!(
            "{content_type} is not hosted here: assets are images, fonts and small files. Host video and PDFs elsewhere and link to them"
        )));
    }
    if !content_type.contains('/') {
        return Err(Error::invalid(format!(
            "`{raw}` is not a content type, like image/png"
        )));
    }
    Ok(content_type)
}

fn check_size(size: u64) -> Result<()> {
    if size > MAX_BYTES {
        return Err(Error::invalid(format!(
            "{size} bytes is over the {} MiB limit for an asset",
            MAX_BYTES / 1024 / 1024
        )));
    }
    Ok(())
}

/// Where an upload lands before its hash is known.
fn pending_key(workspace_id: Uuid) -> String {
    format!("{workspace_id}/pending/{}", Uuid::new_v4().simple())
}

fn blob_key(workspace_id: Uuid, sha256: &str) -> String {
    format!("{workspace_id}/blob/{sha256}")
}

fn valid_hash(sha256: &str) -> bool {
    sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Pixel size, read from the image header without decoding the image.
fn dimensions(bytes: &[u8]) -> Option<(i32, i32)> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let (w, h) = reader.into_dimensions().ok()?;
    Some((i32::try_from(w).ok()?, i32::try_from(h).ok()?))
}

impl Blob {
    pub async fn find(state: &AppState, workspace_id: Uuid, sha256: &str) -> Result<Option<Blob>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {BLOB_COLUMNS} FROM blob WHERE workspace_id = $1 AND sha256 = $2"
        )))
        .bind(workspace_id)
        .bind(sha256)
        .fetch_optional(&state.db)
        .await?)
    }

    /// The blob whose hash starts with `prefix`, as it appears in a
    /// `/a/<hash>/<name>` URL.
    pub async fn by_prefix(
        state: &AppState,
        workspace_id: Uuid,
        prefix: &str,
    ) -> Result<Option<Blob>> {
        let hex = prefix.len() >= refs::HASH_LEN
            && prefix.len() <= 64
            && prefix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex {
            return Ok(None);
        }
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {BLOB_COLUMNS} FROM blob WHERE workspace_id = $1 AND starts_with(sha256, $2)
             ORDER BY created_at LIMIT 1"
        )))
        .bind(workspace_id)
        .bind(prefix)
        .fetch_optional(&state.db)
        .await?)
    }

    /// Stores bytes under their hash, once. Bytes the workspace already
    /// holds are not written again.
    async fn ensure(
        state: &AppState,
        workspace_id: Uuid,
        content_type: &str,
        bytes: &Bytes,
    ) -> Result<Blob> {
        let sha256 = sha256_hex(bytes);
        if let Some(blob) = Self::find(state, workspace_id, &sha256).await? {
            return Ok(blob);
        }
        let key = blob_key(workspace_id, &sha256);
        state.storage.put(&key, bytes.clone()).await?;
        let (width, height) = dimensions(bytes).unzip();
        sqlx::query(
            "INSERT INTO blob (workspace_id, sha256, storage_key, content_type, size_bytes, width, height)
             VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (workspace_id, sha256) DO NOTHING",
        )
        .bind(workspace_id)
        .bind(&sha256)
        .bind(&key)
        .bind(content_type)
        .bind(bytes.len() as i64)
        .bind(width)
        .bind(height)
        .execute(&state.db)
        .await?;
        Self::find(state, workspace_id, &sha256)
            .await?
            .ok_or_else(|| Error::not_found("the bytes just stored"))
    }
}

/// Every ready asset's hash, by path: what turns a path in a post into a
/// permanent URL.
pub async fn hashes(state: &AppState, workspace_id: Uuid) -> Result<refs::Assets> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT path, sha256 FROM asset
         WHERE workspace_id = $1 AND archived_at IS NULL AND status = 'ready' AND sha256 <> ''",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;
    Ok(rows.into_iter().collect())
}

impl Asset {
    pub async fn find(state: &AppState, workspace_id: Uuid, path: &str) -> Result<Option<Asset>> {
        let Ok(path) = validate_path(path) else {
            return Ok(None);
        };
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM asset WHERE workspace_id = $1 AND path = $2 AND archived_at IS NULL"
        )))
        .bind(workspace_id)
        .bind(path)
        .fetch_optional(&state.db)
        .await?)
    }

    pub async fn get(state: &AppState, workspace_id: Uuid, path: &str) -> Result<Asset> {
        Self::find(state, workspace_id, path)
            .await?
            .ok_or_else(|| Error::not_found(format!("asset `{path}`")))
    }

    pub async fn list(
        state: &AppState,
        workspace_id: Uuid,
        prefix: Option<&str>,
    ) -> Result<Vec<Asset>> {
        let prefix = prefix
            .map(|p| p.trim().trim_matches('/'))
            .filter(|p| !p.is_empty())
            .map(|p| format!("{p}/"));
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM asset
             WHERE workspace_id = $1 AND archived_at IS NULL AND ($2::text IS NULL OR starts_with(path, $2))
             ORDER BY path"
        )))
        .bind(workspace_id)
        .bind(prefix)
        .fetch_all(&state.db)
        .await?)
    }

    /// Stores bytes as the asset at `path`, replacing what was there. The
    /// bytes it had stay stored, and reachable by their hash.
    pub async fn put(
        state: &AppState,
        workspace_id: Uuid,
        path: &str,
        content_type: &str,
        bytes: Bytes,
    ) -> Result<Asset> {
        let path = validate_path(path)?;
        let content_type = validate_content_type(content_type)?;
        check_size(bytes.len() as u64)?;
        let blob = Blob::ensure(state, workspace_id, &content_type, &bytes).await?;
        Self::commit(state, workspace_id, &path, &content_type, &blob).await
    }

    /// Makes `path` an asset of bytes the workspace already stores. `None`
    /// when it has never seen that hash.
    pub async fn link(
        state: &AppState,
        workspace_id: Uuid,
        path: &str,
        sha256: &str,
    ) -> Result<Option<Asset>> {
        let path = validate_path(path)?;
        let sha256 = sha256.trim().to_ascii_lowercase();
        if !valid_hash(&sha256) {
            return Err(Error::invalid("`sha256` must be 64 hex characters"));
        }
        let Some(blob) = Blob::find(state, workspace_id, &sha256).await? else {
            return Ok(None);
        };
        // The new name may say more about the type than the first upload did.
        let content_type = mime_guess::from_path(&path)
            .first()
            .map(|m| m.to_string())
            .and_then(|t| validate_content_type(&t).ok())
            .unwrap_or_else(|| blob.content_type.clone());
        Self::commit(state, workspace_id, &path, &content_type, &blob)
            .await
            .map(Some)
    }

    /// Points the row at a blob and makes it `ready`.
    async fn commit(
        state: &AppState,
        workspace_id: Uuid,
        path: &str,
        content_type: &str,
        blob: &Blob,
    ) -> Result<Asset> {
        let mut tx = state.db.begin().await?;
        let asset: Asset = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO asset AS a (workspace_id, path, content_type, size_bytes, sha256, width, height, storage_key, status)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'ready')
             ON CONFLICT (workspace_id, path) WHERE archived_at IS NULL DO UPDATE SET
                content_type = EXCLUDED.content_type, size_bytes = EXCLUDED.size_bytes, sha256 = EXCLUDED.sha256,
                width = EXCLUDED.width, height = EXCLUDED.height, storage_key = EXCLUDED.storage_key,
                pending_key = NULL, pending_content_type = NULL, status = 'ready',
                version = a.version + 1, updated_at = now()
             RETURNING {COLUMNS}"
        )))
        .bind(workspace_id)
        .bind(path)
        .bind(content_type)
        .bind(blob.size_bytes)
        .bind(&blob.sha256)
        .bind(blob.width)
        .bind(blob.height)
        .bind(&blob.storage_key)
        .fetch_one(&mut *tx)
        .await?;
        search::index(
            &mut tx,
            workspace_id,
            "asset",
            asset.id,
            &asset.path,
            &asset.path.replace(['/', '-', '_', '.'], " "),
            &asset.content_type,
        )
        .await?;
        tx.commit().await?;
        Ok(asset)
    }

    /// Starts an upload. Returns the asset row and the URL to PUT bytes to.
    /// With S3 that is a presigned URL straight to the bucket; otherwise it
    /// is foer's own upload endpoint, which needs the caller's API key.
    pub async fn request_upload(
        state: &AppState,
        workspace_id: Uuid,
        public_url: &str,
        path: &str,
        content_type: &str,
        size_bytes: u64,
    ) -> Result<(Asset, String)> {
        let path = validate_path(path)?;
        let content_type = validate_content_type(content_type)?;
        check_size(size_bytes)?;
        let key = pending_key(workspace_id);
        let asset: Asset = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "INSERT INTO asset AS a (workspace_id, path, content_type, storage_key, pending_key, pending_content_type, status)
             VALUES ($1, $2, $3, $4, $4, $3, 'pending')
             ON CONFLICT (workspace_id, path) WHERE archived_at IS NULL DO UPDATE SET
                pending_key = EXCLUDED.pending_key, pending_content_type = EXCLUDED.pending_content_type
             RETURNING {COLUMNS}"
        )))
        .bind(workspace_id)
        .bind(&path)
        .bind(&content_type)
        .bind(&key)
        .fetch_one(&state.db)
        .await?;
        let url = match state.storage.upload_url(&key, UPLOAD_URL_TTL).await? {
            Some(url) => url,
            None => format!("{public_url}/api/v1/assets/{path}"),
        };
        Ok((asset, url))
    }

    /// Finishes an upload: reads the bytes that arrived, records their
    /// hash and size, and switches the asset over to them.
    pub async fn confirm_upload(state: &AppState, workspace_id: Uuid, path: &str) -> Result<Asset> {
        let asset = Self::get(state, workspace_id, path).await?;
        let Some(key) = asset.pending_key.clone() else {
            // Uploaded through foer's own endpoint: already committed.
            return if asset.status == "ready" {
                Ok(asset)
            } else {
                Err(Error::conflict(format!(
                    "`{path}` has no upload to confirm"
                )))
            };
        };
        let Some(bytes) = state.storage.get(&key).await? else {
            return Err(Error::conflict(format!(
                "no bytes have arrived for `{path}`: PUT the file to the upload_url first"
            )));
        };
        check_size(bytes.len() as u64)?;
        let content_type = asset
            .pending_content_type
            .clone()
            .unwrap_or(asset.content_type);
        let blob = Blob::ensure(state, workspace_id, &content_type, &bytes).await?;
        let asset = Self::commit(state, workspace_id, &asset.path, &content_type, &blob).await?;
        // The bytes live under their hash now; the landing spot is spare.
        if let Err(e) = state.storage.delete(&key).await {
            tracing::warn!(error = %e, "could not remove an upload's landing object");
        }
        Ok(asset)
    }

    /// Copies a public URL into an asset.
    pub async fn from_url(
        state: &AppState,
        workspace_id: Uuid,
        path: &str,
        url: &str,
    ) -> Result<Asset> {
        let path = validate_path(path)?;
        let parsed =
            url::Url::parse(url).map_err(|_| Error::invalid(format!("`{url}` is not a URL")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(Error::invalid("only http and https URLs can be copied"));
        }
        // Do not let a caller use the server to reach its own network.
        let host = parsed
            .host_str()
            .ok_or_else(|| Error::invalid("the URL has no host"))?;
        let port = parsed.port_or_known_default().unwrap_or(443);
        let addresses = tokio::net::lookup_host((host, port))
            .await
            .map_err(|e| Error::invalid(format!("cannot resolve {host}: {e}")))?;
        for address in addresses {
            let ip = address.ip();
            let private = match ip {
                std::net::IpAddr::V4(v4) => {
                    v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_unspecified()
                }
                std::net::IpAddr::V6(v6) => {
                    v6.is_loopback() || v6.is_unspecified() || (v6.segments()[0] & 0xfe00) == 0xfc00
                }
            };
            if private {
                return Err(Error::invalid(format!("{host} is not a public address")));
            }
        }
        let response = state
            .http
            .get(parsed)
            .send()
            .await
            .map_err(|e| Error::upstream(format!("could not fetch {url}: {e}")))?;
        if !response.status().is_success() {
            return Err(Error::upstream(format!(
                "{url} answered {}",
                response.status()
            )));
        }
        if let Some(length) = response.content_length() {
            check_size(length)?;
        }
        let header_type = response
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let bytes = response
            .bytes()
            .await
            .map_err(|e| Error::upstream(format!("could not read {url}: {e}")))?;
        let content_type = header_type
            .filter(|t| !t.starts_with("application/octet-stream"))
            .unwrap_or_else(|| {
                mime_guess::from_path(&path)
                    .first_or_octet_stream()
                    .to_string()
            });
        Self::put(state, workspace_id, &path, &content_type, bytes).await
    }

    pub async fn archive(state: &AppState, workspace_id: Uuid, path: &str) -> Result<()> {
        let asset = Self::get(state, workspace_id, path).await?;
        let mut tx = state.db.begin().await?;
        sqlx::query("UPDATE asset SET archived_at = now() WHERE id = $1")
            .bind(asset.id)
            .execute(&mut *tx)
            .await?;
        search::remove(&mut tx, "asset", asset.id).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn rename(
        state: &AppState,
        workspace_id: Uuid,
        from: &str,
        to: &str,
    ) -> Result<Asset> {
        let asset = Self::get(state, workspace_id, from).await?;
        let to = validate_path(to)?;
        if Self::find(state, workspace_id, &to).await?.is_some() {
            return Err(Error::conflict(format!("asset `{to}` already exists")));
        }
        let mut tx = state.db.begin().await?;
        let moved: Asset = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "UPDATE asset SET path = $2, version = version + 1, updated_at = now() WHERE id = $1 RETURNING {COLUMNS}"
        )))
        .bind(asset.id)
        .bind(&to)
        .fetch_one(&mut *tx)
        .await?;
        search::index(
            &mut tx,
            workspace_id,
            "asset",
            moved.id,
            &moved.path,
            &moved.path.replace(['/', '-', '_', '.'], " "),
            &moved.content_type,
        )
        .await?;
        tx.commit().await?;
        Ok(moved)
    }

    pub fn to_api(&self, public_url: &str) -> foer_api::assets::Asset {
        foer_api::assets::Asset {
            id: self.id,
            path: self.path.clone(),
            content_type: self.content_type.clone(),
            size_bytes: self.size_bytes.max(0) as u64,
            sha256: self.sha256.clone(),
            width: self.width.and_then(|w| u32::try_from(w).ok()),
            height: self.height.and_then(|h| u32::try_from(h).ok()),
            status: self.status.clone(),
            url: refs::hash_url(public_url, &self.sha256, paths::file_name(&self.path)),
            path_url: format!("{public_url}/a/{}", self.path),
            updated_at: self.updated_at,
        }
    }
}

/// What a request asked an image to become.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Transform {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub format: Option<ImageFormat>,
}

impl Transform {
    /// Reads `w`, `h` and `fm` query values. Unknown formats are an error;
    /// sizes are clamped.
    pub fn parse(w: Option<&str>, h: Option<&str>, fm: Option<&str>) -> Result<Self> {
        let edge = |raw: Option<&str>, name: &str| -> Result<Option<u32>> {
            match raw {
                None | Some("") => Ok(None),
                Some(v) => v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| *n > 0)
                    .map(|n| Some(n.min(MAX_EDGE)))
                    .ok_or_else(|| Error::invalid(format!("`{name}` must be a number of pixels"))),
            }
        };
        let format = match fm.map(str::to_ascii_lowercase).as_deref() {
            None | Some("") => None,
            Some("webp") => Some(ImageFormat::WebP),
            Some("png") => Some(ImageFormat::Png),
            Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg),
            Some(other) => {
                return Err(Error::invalid(format!(
                    "`fm={other}`: use webp, png or jpg"
                )))
            }
        };
        Ok(Self {
            width: edge(w, "w")?,
            height: edge(h, "h")?,
            format,
        })
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    fn suffix(&self) -> String {
        format!(
            ".w{}h{}{}",
            self.width.unwrap_or(0),
            self.height.unwrap_or(0),
            self.format
                .map_or(String::new(), |f| format!(".{}", f.extensions_str()[0]))
        )
    }
}

/// Resizes to fit inside the requested box (never upscaling) and encodes.
/// Returns the bytes and their content type.
pub fn transform(bytes: &[u8], transform: Transform) -> Result<(Vec<u8>, &'static str)> {
    let source_format = image::guess_format(bytes)
        .map_err(|_| Error::invalid("this asset is not an image that can be resized"))?;
    let mut img = image::load_from_memory_with_format(bytes, source_format)
        .map_err(|e| Error::invalid(format!("could not read the image: {e}")))?;
    if transform.width.is_some() || transform.height.is_some() {
        let w = transform.width.unwrap_or(u32::MAX).min(img.width());
        let h = transform.height.unwrap_or(u32::MAX).min(img.height());
        if w < img.width() || h < img.height() {
            img = img.resize(w, h, FilterType::Lanczos3);
        }
    }
    let format = match transform.format.unwrap_or(source_format) {
        // The encoders compiled in. Anything else (gif) comes out as PNG.
        f @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => f,
        _ => ImageFormat::Png,
    };
    if format == ImageFormat::Jpeg {
        // JPEG has no alpha channel.
        img = DynamicImage::ImageRgb8(img.to_rgb8());
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), format)
        .map_err(|e| Error::invalid(format!("could not encode the image: {e}")))?;
    Ok((out, format.to_mime_type()))
}

/// The bytes to serve for stored bytes, transformed if asked. A variant
/// is made on first request and stored beside the original.
pub async fn serve(
    state: &AppState,
    storage_key: &str,
    stored_type: &str,
    wanted: Transform,
) -> Result<(Bytes, String)> {
    if wanted.is_identity() {
        let bytes = state
            .storage
            .get(storage_key)
            .await?
            .ok_or_else(|| Error::not_found("asset"))?;
        return Ok((bytes, stored_type.to_string()));
    }
    if !stored_type.starts_with("image/") || stored_type == "image/svg+xml" {
        return Err(Error::invalid(
            "only raster images can be resized or converted",
        ));
    }
    let variant_key = format!("{storage_key}{}", wanted.suffix());
    let content_type = wanted
        .format
        .map_or(stored_type, |f| f.to_mime_type())
        .to_string();
    if let Some(bytes) = state.storage.get(&variant_key).await? {
        return Ok((bytes, content_type));
    }
    let original = state
        .storage
        .get(storage_key)
        .await?
        .ok_or_else(|| Error::not_found("asset"))?;
    // Decoding and resizing are CPU work: keep them off the async threads.
    let (bytes, content_type) = tokio::task::spawn_blocking(move || transform(&original, wanted))
        .await
        .map_err(|e| Error::upstream(format!("image worker: {e}")))??;
    let bytes = Bytes::from(bytes);
    state.storage.put(&variant_key, bytes.clone()).await?;
    Ok((bytes, content_type.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        DynamicImage::new_rgba8(width, height)
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn paths_and_types() {
        assert_eq!(
            validate_path("site/blog/launch/logo.png").unwrap(),
            "site/blog/launch/logo.png"
        );
        assert_eq!(validate_path("/img/logo.png").unwrap(), "img/logo.png");
        assert!(validate_path("img/../secret").is_err());
        assert!(validate_path("").is_err());
        // Text belongs to write_file.
        assert!(validate_path("site/x.blog.md").is_err());
        assert!(valid_hash(&"a1".repeat(32)) && !valid_hash("xyz"));
        assert_eq!(
            validate_content_type("image/PNG; charset=x").unwrap(),
            "image/png"
        );
        assert!(validate_content_type("video/mp4").is_err());
        assert!(validate_content_type("application/pdf").is_err());
        assert!(validate_content_type("png").is_err());
    }

    #[test]
    fn dimensions_come_from_the_header() {
        assert_eq!(dimensions(&png(40, 20)), Some((40, 20)));
        assert_eq!(dimensions(b"not an image"), None);
    }

    #[test]
    fn resize_fits_the_box_and_never_upscales() {
        let source = png(400, 200);
        let (bytes, mime) = transform(
            &source,
            Transform::parse(Some("100"), None, Some("webp")).unwrap(),
        )
        .unwrap();
        assert_eq!(mime, "image/webp");
        assert_eq!(dimensions(&bytes), Some((100, 50)));
        let (bytes, mime) =
            transform(&source, Transform::parse(Some("9000"), None, None).unwrap()).unwrap();
        assert_eq!(mime, "image/png");
        assert_eq!(dimensions(&bytes), Some((400, 200)));
        let (bytes, mime) = transform(
            &source,
            Transform::parse(None, Some("50"), Some("jpg")).unwrap(),
        )
        .unwrap();
        assert_eq!(mime, "image/jpeg");
        assert_eq!(dimensions(&bytes), Some((100, 50)));
        assert!(Transform::parse(Some("abc"), None, None).is_err());
        assert!(Transform::parse(None, None, Some("avif")).is_err());
        assert!(transform(b"nope", Transform::default()).is_err());
    }
}
