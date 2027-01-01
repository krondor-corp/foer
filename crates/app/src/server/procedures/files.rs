use async_trait::async_trait;
use foer_api::files::*;
use foer_api::Done;
use serde_json::Value;

use super::{Ctx, Procedure, ProcedureError};
use crate::assets::Asset;
use crate::content::File;

#[async_trait]
impl Procedure for ListFiles {
    async fn run(self, ctx: &Ctx<'_>) -> Result<ListFilesOutput, ProcedureError> {
        let files = File::list(ctx.state, ctx.workspace.id, self.prefix.as_deref()).await?;
        let base = ctx.public_url();
        Ok(ListFilesOutput {
            files: files.iter().map(|f| f.to_api(&base)).collect(),
        })
    }
}

#[async_trait]
impl Procedure for ReadFile {
    async fn run(self, ctx: &Ctx<'_>) -> Result<ReadFileOutput, ProcedureError> {
        let file = File::get(ctx.state, ctx.workspace.id, &self.path).await?;
        Ok(ReadFileOutput {
            file: file.to_api(&ctx.public_url()),
            meta: Value::Object(file.meta_map()),
            content: file.source,
        })
    }
}

#[async_trait]
impl Procedure for WriteFile {
    async fn run(self, ctx: &Ctx<'_>) -> Result<FileChange, ProcedureError> {
        let (file, changed) = File::write(
            ctx.state,
            ctx.workspace,
            &self.path,
            &self.content,
            self.base_version,
        )
        .await?;
        Ok(FileChange {
            file: file.to_api(&ctx.public_url()),
            changed,
        })
    }
}

#[async_trait]
impl Procedure for RemoveFile {
    async fn run(self, ctx: &Ctx<'_>) -> Result<Done, ProcedureError> {
        File::archive(ctx.state, ctx.workspace.id, &self.path).await?;
        Ok(Done::ok())
    }
}

#[async_trait]
impl Procedure for MoveFile {
    async fn run(self, ctx: &Ctx<'_>) -> Result<FileChange, ProcedureError> {
        let file = File::rename(ctx.state, ctx.workspace, &self.from, &self.to).await?;
        Ok(FileChange {
            file: file.to_api(&ctx.public_url()),
            changed: true,
        })
    }
}

#[async_trait]
impl Procedure for RenderFile {
    async fn run(self, ctx: &Ctx<'_>) -> Result<RenderFileOutput, ProcedureError> {
        let file = File::get(ctx.state, ctx.workspace.id, &self.path).await?;
        // The HTML readers would get, asset paths resolved. A path to an
        // asset that is not there is an error here, as it would be on
        // publish.
        let html = file.public_html(ctx.state, ctx.workspace).await?;
        Ok(RenderFileOutput {
            html,
            text: file.rendered_text.clone().unwrap_or_default(),
            meta: Value::Object(file.meta_map()),
        })
    }
}

#[async_trait]
impl Procedure for GetManifest {
    async fn run(self, ctx: &Ctx<'_>) -> Result<GetManifestOutput, ProcedureError> {
        let files = File::list(ctx.state, ctx.workspace.id, None).await?;
        let assets = Asset::list(ctx.state, ctx.workspace.id, None).await?;
        let mut entries: Vec<ManifestEntry> = files
            .iter()
            .map(|f| ManifestEntry {
                path: f.path.clone(),
                asset: false,
                id: f.content_id.clone(),
                sha256: f.sha256.clone(),
                version: f.version,
                size_bytes: f.source.len() as u64,
            })
            .collect();
        entries.extend(
            assets
                .iter()
                .filter(|a| a.status == "ready")
                .map(|a| ManifestEntry {
                    path: a.path.clone(),
                    asset: true,
                    id: None,
                    sha256: a.sha256.clone(),
                    version: a.version,
                    size_bytes: a.size_bytes.max(0) as u64,
                }),
        );
        Ok(GetManifestOutput { entries })
    }
}
