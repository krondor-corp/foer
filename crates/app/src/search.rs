//! Search over everything: one `search_doc` row per file, contact,
//! company, list, topic, broadcast and asset, kept current by the code that
//! writes the thing (in the same transaction), queried with Postgres
//! full-text search plus trigram matching on titles for typos and partial
//! words (half a title, part of a path).

use foer_api::search::SearchHit;
use uuid::Uuid;

use crate::db::Db;
use crate::error::Result;

/// Adds or replaces a thing's search row.
pub async fn index(
    conn: &mut sqlx::PgConnection,
    workspace_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    reference: &str,
    title: &str,
    body: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO search_doc (workspace_id, entity_type, entity_id, reference, title, body)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (entity_type, entity_id) DO UPDATE
            SET reference = EXCLUDED.reference, title = EXCLUDED.title, body = EXCLUDED.body, updated_at = now()",
    )
    .bind(workspace_id)
    .bind(entity_type)
    .bind(entity_id)
    .bind(reference)
    .bind(title.trim())
    .bind(body)
    .execute(conn)
    .await?;
    Ok(())
}

/// Drops a thing from search, when it is archived.
pub async fn remove(
    conn: &mut sqlx::PgConnection,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<()> {
    sqlx::query("DELETE FROM search_doc WHERE entity_type = $1 AND entity_id = $2")
        .bind(entity_type)
        .bind(entity_id)
        .execute(conn)
        .await?;
    Ok(())
}

pub async fn search(
    db: &Db,
    workspace_id: Uuid,
    query: &str,
    types: Option<&[String]>,
    limit: i64,
) -> Result<Vec<SearchHit>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let rows: Vec<(String, Uuid, String, String, String, f32)> = sqlx::query_as(
        "SELECT entity_type, entity_id, reference, title,
                CASE WHEN tsv @@ q
                     THEN ts_headline('english', left(body, 20000), q,
                                      'StartSel=**, StopSel=**, MaxWords=30, MinWords=10, MaxFragments=1')
                     ELSE left(body, 200) END AS snippet,
                (ts_rank_cd(tsv, q) * 4 + word_similarity($2, title))::real AS score
         FROM search_doc, websearch_to_tsquery('english', $2) AS q
         WHERE workspace_id = $1
           AND ($3::text[] IS NULL OR entity_type = ANY($3))
           AND (tsv @@ q OR $2 <% title OR title ILIKE '%' || $2 || '%')
         ORDER BY score DESC, updated_at DESC
         LIMIT $4",
    )
    .bind(workspace_id)
    .bind(query)
    .bind(types)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(entity_type, id, reference, title, snippet, score)| SearchHit {
                entity_type,
                id,
                reference,
                title,
                snippet,
                score,
            },
        )
        .collect())
}
