//! Object storage for asset bytes: MinIO or any S3-compatible store in
//! production, a local folder or memory for development and tests.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::local::LocalFileSystem;
use object_store::memory::InMemory;
use object_store::path::Path;
use object_store::signer::Signer;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};

use crate::config::Config;
use crate::error::{Error, Result};

#[derive(Clone)]
pub struct Storage {
    store: Arc<dyn ObjectStore>,
    /// Present for S3: the only backend that can hand out upload URLs.
    signer: Option<Arc<AmazonS3>>,
}

impl Storage {
    pub fn memory() -> Self {
        Self {
            store: Arc::new(InMemory::new()),
            signer: None,
        }
    }

    pub fn from_config(config: &Config) -> anyhow::Result<Self> {
        let url = config.storage_url.as_str();
        if url == "memory://" {
            tracing::warn!("STORAGE_URL is memory://: uploaded assets are lost on restart");
            return Ok(Self::memory());
        }
        if let Some(dir) = url.strip_prefix("file://") {
            std::fs::create_dir_all(dir)?;
            return Ok(Self {
                store: Arc::new(LocalFileSystem::new_with_prefix(dir)?),
                signer: None,
            });
        }
        let bucket = url
            .strip_prefix("s3://")
            .ok_or_else(|| {
                anyhow::anyhow!("STORAGE_URL must be s3://bucket, file:///dir or memory://")
            })?
            .trim_end_matches('/');
        let mut builder = AmazonS3Builder::new()
            .with_bucket_name(bucket)
            .with_region(&config.s3_region);
        if let Some(endpoint) = &config.s3_endpoint {
            builder = builder
                .with_endpoint(endpoint)
                .with_allow_http(endpoint.starts_with("http://"));
        }
        if let (Some(id), Some(secret)) = (&config.s3_access_key_id, &config.s3_secret_access_key) {
            builder = builder
                .with_access_key_id(id)
                .with_secret_access_key(secret);
        }
        let s3 = Arc::new(builder.build()?);
        Ok(Self {
            store: s3.clone(),
            signer: Some(s3),
        })
    }

    fn path(key: &str) -> Result<Path> {
        Path::parse(key).map_err(|e| Error::invalid(format!("bad storage key: {e}")))
    }

    pub async fn put(&self, key: &str, bytes: Bytes) -> Result<()> {
        self.store
            .put(&Self::path(key)?, PutPayload::from_bytes(bytes))
            .await
            .map_err(|e| Error::upstream(format!("storage: {e}")))?;
        Ok(())
    }

    /// The object's bytes, or `None` when there is no such object.
    pub async fn get(&self, key: &str) -> Result<Option<Bytes>> {
        match self.store.get(&Self::path(key)?).await {
            Ok(result) => Ok(Some(
                result
                    .bytes()
                    .await
                    .map_err(|e| Error::upstream(format!("storage: {e}")))?,
            )),
            Err(object_store::Error::NotFound { .. }) => Ok(None),
            Err(e) => Err(Error::upstream(format!("storage: {e}"))),
        }
    }

    pub async fn delete(&self, key: &str) -> Result<()> {
        match self.store.delete(&Self::path(key)?).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => Ok(()),
            Err(e) => Err(Error::upstream(format!("storage: {e}"))),
        }
    }

    /// A URL a client can PUT an object's bytes to, where the backend
    /// supports that.
    pub async fn upload_url(&self, key: &str, expires_in: Duration) -> Result<Option<String>> {
        let Some(signer) = &self.signer else {
            return Ok(None);
        };
        let url = signer
            .signed_url(http::Method::PUT, &Self::path(key)?, expires_in)
            .await
            .map_err(|e| Error::upstream(format!("storage: {e}")))?;
        Ok(Some(url.to_string()))
    }
}
