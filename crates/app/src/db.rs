//! Postgres pool and migrations.

use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

pub type Db = PgPool;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn connect(url: &str) -> Result<Db, sqlx::Error> {
    PgPoolOptions::new().max_connections(20).connect(url).await
}

/// Applies foer's migrations, then the job queue's (apalis keeps its own
/// tables and migration history in the `apalis` schema).
pub async fn migrate(db: &Db) -> anyhow::Result<()> {
    MIGRATOR.run(db).await?;
    apalis_postgres::PostgresStorage::<()>::setup(db)
        .await
        .map_err(|e| anyhow::anyhow!("job queue migrations failed: {e}"))?;
    Ok(())
}
