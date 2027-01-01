use async_trait::async_trait;
use foer_api::files::FileInfo;
use foer_api::publish::*;

use super::{Ctx, Procedure, ProcedureError};
use crate::content::publish;

#[async_trait]
impl Procedure for Publish {
    async fn run(self, ctx: &Ctx<'_>) -> Result<FileInfo, ProcedureError> {
        let file = publish::publish(ctx.state, ctx.workspace, &self.path).await?;
        Ok(file.to_api(&ctx.public_url()))
    }
}

#[async_trait]
impl Procedure for Unpublish {
    async fn run(self, ctx: &Ctx<'_>) -> Result<FileInfo, ProcedureError> {
        let file = publish::unpublish(ctx.state, ctx.workspace, &self.path).await?;
        Ok(file.to_api(&ctx.public_url()))
    }
}

#[async_trait]
impl Procedure for Schedule {
    async fn run(self, ctx: &Ctx<'_>) -> Result<FileInfo, ProcedureError> {
        let file = publish::schedule(ctx.state, ctx.workspace, &self.path, self.at).await?;
        Ok(file.to_api(&ctx.public_url()))
    }
}
