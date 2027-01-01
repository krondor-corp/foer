use async_trait::async_trait;
use foer_api::assets::*;
use foer_api::Done;

use super::{Ctx, Procedure, ProcedureError};
use crate::assets::Asset as Model;

#[async_trait]
impl Procedure for ListAssets {
    async fn run(self, ctx: &Ctx<'_>) -> Result<ListAssetsOutput, ProcedureError> {
        let base = ctx.public_url();
        let assets = Model::list(ctx.state, ctx.workspace.id, self.prefix.as_deref()).await?;
        Ok(ListAssetsOutput {
            assets: assets.iter().map(|a| a.to_api(&base)).collect(),
        })
    }
}

#[async_trait]
impl Procedure for RequestAssetUpload {
    async fn run(self, ctx: &Ctx<'_>) -> Result<RequestAssetUploadOutput, ProcedureError> {
        let base = ctx.public_url();
        let (asset, upload_url) = Model::request_upload(
            ctx.state,
            ctx.workspace.id,
            &base,
            &self.path,
            &self.content_type,
            self.size_bytes,
        )
        .await?;
        Ok(RequestAssetUploadOutput {
            asset: asset.to_api(&base),
            upload_url,
            expires_in: 15 * 60,
        })
    }
}

#[async_trait]
impl Procedure for ConfirmAssetUpload {
    async fn run(self, ctx: &Ctx<'_>) -> Result<Asset, ProcedureError> {
        let asset = Model::confirm_upload(ctx.state, ctx.workspace.id, &self.path).await?;
        Ok(asset.to_api(&ctx.public_url()))
    }
}

#[async_trait]
impl Procedure for CreateAssetFromUrl {
    async fn run(self, ctx: &Ctx<'_>) -> Result<Asset, ProcedureError> {
        let asset = Model::from_url(ctx.state, ctx.workspace.id, &self.path, &self.url).await?;
        Ok(asset.to_api(&ctx.public_url()))
    }
}

#[async_trait]
impl Procedure for LinkAsset {
    async fn run(self, ctx: &Ctx<'_>) -> Result<LinkAssetOutput, ProcedureError> {
        let asset = Model::link(ctx.state, ctx.workspace.id, &self.path, &self.sha256).await?;
        let base = ctx.public_url();
        Ok(LinkAssetOutput {
            stored: asset.is_some(),
            asset: asset.map(|a| a.to_api(&base)),
        })
    }
}

#[async_trait]
impl Procedure for RemoveAsset {
    async fn run(self, ctx: &Ctx<'_>) -> Result<Done, ProcedureError> {
        Model::archive(ctx.state, ctx.workspace.id, &self.path).await?;
        Ok(Done::ok())
    }
}

#[async_trait]
impl Procedure for MoveAsset {
    async fn run(self, ctx: &Ctx<'_>) -> Result<Asset, ProcedureError> {
        let asset = Model::rename(ctx.state, ctx.workspace.id, &self.from, &self.to).await?;
        Ok(asset.to_api(&ctx.public_url()))
    }
}
