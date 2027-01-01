//! Workspaces and the API keys that act in them.

use chrono::{DateTime, Utc};
use rand::Rng;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::db::Db;
use crate::error::{Error, Result};

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Workspace {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    pub publishable_key: String,
    pub domains: Vec<String>,
}

const COLUMNS: &str = "id, slug, name, publishable_key, domains";

/// Random URL-safe text for keys.
pub(crate) fn random_token(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..len)
        .map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char)
        .collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

impl Workspace {
    pub async fn by_id(db: &Db, id: Uuid) -> Result<Workspace> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM workspace WHERE id = $1"
        )))
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| Error::not_found("workspace"))
    }

    pub async fn by_slug(db: &Db, slug: &str) -> Result<Option<Workspace>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM workspace WHERE slug = $1"
        )))
        .bind(slug)
        .fetch_optional(db)
        .await?)
    }

    pub async fn by_publishable_key(db: &Db, key: &str) -> Result<Option<Workspace>> {
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM workspace WHERE publishable_key = $1"
        )))
        .bind(key)
        .fetch_optional(db)
        .await?)
    }

    /// The workspace whose `domains` include this host (port ignored).
    pub async fn by_host(db: &Db, host: &str) -> Result<Option<Workspace>> {
        let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {COLUMNS} FROM workspace WHERE $1 = ANY(domains)"
        )))
        .bind(host)
        .fetch_optional(db)
        .await?)
    }

    /// The workspace with this slug, created if missing.
    pub async fn ensure(db: &Db, slug: &str, name: &str) -> Result<Workspace> {
        if let Some(ws) = Self::by_slug(db, slug).await? {
            return Ok(ws);
        }
        let key = format!("foer_pk_{}", random_token(24));
        sqlx::query(
            "INSERT INTO workspace (slug, name, publishable_key) VALUES ($1, $2, $3)
             ON CONFLICT (slug) DO NOTHING",
        )
        .bind(slug)
        .bind(name)
        .bind(key)
        .execute(db)
        .await?;
        Self::by_slug(db, slug)
            .await?
            .ok_or_else(|| Error::not_found("workspace"))
    }

    pub async fn update(
        db: &Db,
        id: Uuid,
        change: foer_api::auth::UpdateWorkspace,
    ) -> Result<Workspace> {
        let domains = change.domains.map(|d| {
            d.into_iter()
                .map(|h| h.trim().to_ascii_lowercase())
                .collect::<Vec<_>>()
        });
        sqlx::query(
            "UPDATE workspace SET
                name = COALESCE($2, name),
                domains = COALESCE($3, domains),
                updated_at = now()
             WHERE id = $1",
        )
        .bind(id)
        .bind(change.name)
        .bind(domains)
        .execute(db)
        .await?;
        Self::by_id(db, id).await
    }

    /// Where this workspace is reachable: its first domain, else the
    /// server's own public URL.
    pub fn public_url(&self, server_public_url: &str) -> String {
        match self.domains.first() {
            Some(host) => format!("https://{host}"),
            None => server_public_url.to_string(),
        }
    }

    pub fn to_api(&self, server_public_url: &str) -> foer_api::auth::Workspace {
        foer_api::auth::Workspace {
            id: self.id,
            slug: self.slug.clone(),
            name: self.name.clone(),
            public_url: self.public_url(server_public_url),
            publishable_key: self.publishable_key.clone(),
            domains: self.domains.clone(),
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ApiKey {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub name: String,
    pub prefix: String,
    pub scopes: Vec<String>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub const SCOPES: &[&str] = &["write", "admin"];

impl ApiKey {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }

    /// True when this key may call a method needing `access`. `admin`
    /// implies `write`.
    pub fn allows(&self, access: foer_api::Access) -> bool {
        use foer_api::Access;
        match access {
            Access::Read => true,
            Access::Write => self.has_scope("write") || self.has_scope("admin"),
            Access::Admin => self.has_scope("admin"),
        }
    }

    /// Creates a key and returns it with its plaintext, which is not stored.
    pub async fn create(
        db: &Db,
        workspace_id: Uuid,
        name: &str,
        scopes: &[String],
    ) -> Result<(ApiKey, String)> {
        if let Some(bad) = scopes.iter().find(|s| !SCOPES.contains(&s.as_str())) {
            return Err(Error::invalid(format!(
                "unknown scope `{bad}`: use any of write, admin"
            )));
        }
        let plaintext = format!("foer_sk_{}", random_token(40));
        let key = Self::insert(db, workspace_id, name, scopes, &plaintext).await?;
        Ok((key, plaintext))
    }

    /// Stores a key whose plaintext the caller chose (`BOOTSTRAP_API_KEY`).
    /// Does nothing when that key already exists.
    pub async fn insert(
        db: &Db,
        workspace_id: Uuid,
        name: &str,
        scopes: &[String],
        plaintext: &str,
    ) -> Result<ApiKey> {
        let prefix: String = plaintext.chars().take(14).collect();
        sqlx::query(
            "INSERT INTO api_key (workspace_id, name, prefix, hash, scopes) VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (hash) DO NOTHING",
        )
        .bind(workspace_id)
        .bind(name)
        .bind(prefix)
        .bind(sha256_hex(plaintext.as_bytes()))
        .bind(scopes)
        .execute(db)
        .await?;
        Self::verify(db, plaintext)
            .await?
            .ok_or_else(|| Error::conflict("that key exists but is revoked"))
    }

    /// The live key matching this bearer token, if any.
    pub async fn verify(db: &Db, token: &str) -> Result<Option<ApiKey>> {
        Ok(sqlx::query_as(
            "UPDATE api_key SET last_used_at = now()
             WHERE hash = $1 AND archived_at IS NULL
             RETURNING id, workspace_id, name, prefix, scopes, last_used_at, created_at",
        )
        .bind(sha256_hex(token.as_bytes()))
        .fetch_optional(db)
        .await?)
    }

    pub async fn list(db: &Db, workspace_id: Uuid) -> Result<Vec<ApiKey>> {
        Ok(sqlx::query_as(
            "SELECT id, workspace_id, name, prefix, scopes, last_used_at, created_at
             FROM api_key WHERE workspace_id = $1 AND archived_at IS NULL ORDER BY created_at",
        )
        .bind(workspace_id)
        .fetch_all(db)
        .await?)
    }

    pub async fn count(db: &Db) -> Result<i64> {
        Ok(
            sqlx::query_scalar("SELECT count(*) FROM api_key WHERE archived_at IS NULL")
                .fetch_one(db)
                .await?,
        )
    }

    pub async fn revoke(db: &Db, workspace_id: Uuid, id: Uuid) -> Result<()> {
        let done = sqlx::query(
            "UPDATE api_key SET archived_at = now() WHERE id = $1 AND workspace_id = $2 AND archived_at IS NULL",
        )
        .bind(id)
        .bind(workspace_id)
        .execute(db)
        .await?;
        if done.rows_affected() == 0 {
            return Err(Error::not_found(format!("api key {id}")));
        }
        Ok(())
    }

    pub fn to_api(&self) -> foer_api::auth::ApiKeyInfo {
        foer_api::auth::ApiKeyInfo {
            id: self.id,
            name: self.name.clone(),
            prefix: self.prefix.clone(),
            scopes: self.scopes.clone(),
            last_used_at: self.last_used_at,
            created_at: self.created_at,
        }
    }
}
