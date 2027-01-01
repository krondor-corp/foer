use async_trait::async_trait;
use foer_api::auth::*;
use foer_api::Done;

use super::{Ctx, Procedure, ProcedureError};
use crate::workspace::{ApiKey, Workspace};

#[async_trait]
impl Procedure for WhoAmI {
    async fn run(self, ctx: &Ctx<'_>) -> Result<WhoAmIOutput, ProcedureError> {
        Ok(WhoAmIOutput {
            workspace: ctx.workspace.to_api(&ctx.state.config.public_url),
            key_name: ctx.key.name.clone(),
            scopes: ctx.key.scopes.clone(),
        })
    }
}

#[async_trait]
impl Procedure for UpdateWorkspace {
    async fn run(self, ctx: &Ctx<'_>) -> Result<foer_api::auth::Workspace, ProcedureError> {
        let updated = Workspace::update(&ctx.state.db, ctx.workspace.id, self).await?;
        Ok(updated.to_api(&ctx.state.config.public_url))
    }
}

#[async_trait]
impl Procedure for CreateApiKey {
    async fn run(self, ctx: &Ctx<'_>) -> Result<CreateApiKeyOutput, ProcedureError> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(ProcedureError::InvalidParams(
                "`name` must not be empty".into(),
            ));
        }
        let (key, plaintext) =
            ApiKey::create(&ctx.state.db, ctx.workspace.id, name, &self.scopes).await?;
        Ok(CreateApiKeyOutput {
            key: plaintext,
            info: key.to_api(),
        })
    }
}

#[async_trait]
impl Procedure for ListApiKeys {
    async fn run(self, ctx: &Ctx<'_>) -> Result<ListApiKeysOutput, ProcedureError> {
        let keys = ApiKey::list(&ctx.state.db, ctx.workspace.id).await?;
        Ok(ListApiKeysOutput {
            keys: keys.iter().map(ApiKey::to_api).collect(),
        })
    }
}

#[async_trait]
impl Procedure for RevokeApiKey {
    async fn run(self, ctx: &Ctx<'_>) -> Result<Done, ProcedureError> {
        if self.id == ctx.key.id {
            return Err(ProcedureError::Failed(
                "this is the key you are calling with: revoke it with another admin key".into(),
            ));
        }
        ApiKey::revoke(&ctx.state.db, ctx.workspace.id, self.id).await?;
        Ok(Done::ok())
    }
}
