use async_trait::async_trait;
use foer_api::search::*;

use super::{Ctx, Procedure, ProcedureError};

#[async_trait]
impl Procedure for Search {
    async fn run(self, ctx: &Ctx<'_>) -> Result<SearchOutput, ProcedureError> {
        if self.query.trim().is_empty() {
            return Err(ProcedureError::InvalidParams(
                "`query` must not be empty".into(),
            ));
        }
        let limit = i64::from(self.limit.unwrap_or(20).clamp(1, 100));
        let hits = crate::search::search(
            &ctx.state.db,
            ctx.workspace.id,
            &self.query,
            self.types.as_deref(),
            limit,
        )
        .await?;
        Ok(SearchOutput { hits })
    }
}
