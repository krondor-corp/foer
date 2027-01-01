//! Procedures: the transport-neutral core of a callable operation.
//!
//! A procedure is a wire [`Method`] (name, description, access, shapes: all
//! in `foer-api`) plus one `run`. It knows nothing about HTTP, JSON-RPC
//! framing or MCP. Transports wrap it:
//!
//!   - `server::rpc` serves every procedure as a plain JSON-RPC method.
//!
//! New capability for an agent, the CLI or a script = a new procedure,
//! registered once in [`registry`]. Never a bespoke endpoint.

mod assets;
mod auth;
mod files;
mod publish;
mod search;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use foer_api::Access;
pub use foer_api::Method;
use schemars::generate::SchemaSettings;
use schemars::JsonSchema;
use serde_json::{json, Value};

use crate::error::Error;
use crate::state::AppState;
use crate::workspace::{ApiKey, Workspace};

/// Per-call context: who is calling, for which workspace.
pub struct Ctx<'a> {
    pub state: &'a AppState,
    pub workspace: &'a Workspace,
    pub key: &'a ApiKey,
}

impl Ctx<'_> {
    /// Where this workspace's blog and assets are served.
    pub fn public_url(&self) -> String {
        self.workspace.public_url(&self.state.config.public_url)
    }
}

/// Error from a procedure. `code()` maps to JSON-RPC error codes at the
/// transport boundary.
#[derive(Debug, thiserror::Error)]
pub enum ProcedureError {
    /// The params do not parse or do not make sense.
    #[error("invalid params: {0}")]
    InvalidParams(String),
    /// A domain failure the caller can act on: not found, conflict,
    /// refused. MCP reports these as `isError` results, not protocol errors.
    #[error("{0}")]
    Failed(String),
    /// The caller's key may not call this method.
    #[error("{0}")]
    Forbidden(String),
    #[error("internal: {0}")]
    Internal(String),
}

impl ProcedureError {
    pub fn code(&self) -> i32 {
        match self {
            ProcedureError::InvalidParams(_) => -32602,
            ProcedureError::Failed(_) => -32000,
            ProcedureError::Forbidden(_) => -32001,
            ProcedureError::Internal(_) => -32603,
        }
    }
}

impl From<Error> for ProcedureError {
    fn from(e: Error) -> Self {
        match e {
            Error::Invalid(m) => ProcedureError::InvalidParams(m),
            Error::NotFound(_) | Error::Conflict(_) | Error::Upstream(_) => {
                ProcedureError::Failed(e.to_string())
            }
            Error::Db(inner) => {
                // The caller gets no SQL; the log gets all of it.
                tracing::error!(error = %inner, "database error in procedure");
                ProcedureError::Internal("database error".into())
            }
        }
    }
}

/// JSON Schema for a wire type, with nested types inlined: several MCP
/// clients do not follow `$ref`.
pub fn schema_of<T: JsonSchema>() -> Value {
    let mut settings = SchemaSettings::draft2020_12();
    settings.inline_subschemas = true;
    let schema = settings.into_generator().into_root_schema_for::<T>();
    let mut value = serde_json::to_value(schema).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
        // MCP requires an object schema even for methods with no params.
        object.entry("type").or_insert(json!("object"));
    }
    value
}

/// The server side of a wire [`Method`]: execution, implemented directly
/// on the op's input struct.
#[async_trait]
pub trait Procedure: Method {
    async fn run(self, ctx: &Ctx<'_>) -> Result<Self::Output, ProcedureError>;
}

struct Shim<P>(std::marker::PhantomData<fn() -> P>);

/// Object-safe view of a [`Procedure`]: untyped `Value -> Value`, so
/// procedures can sit behind `dyn` in a registry and be dispatched by name.
#[async_trait]
pub trait ErasedProcedure: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn access(&self) -> Access;
    fn input_schema(&self) -> Value;
    fn output_schema(&self) -> Value;
    async fn invoke(&self, ctx: &Ctx<'_>, params: Value) -> Result<Value, ProcedureError>;
}

#[async_trait]
impl<P: Procedure> ErasedProcedure for Shim<P> {
    fn name(&self) -> &'static str {
        P::NAME
    }
    fn description(&self) -> &'static str {
        P::DESCRIPTION
    }
    fn access(&self) -> Access {
        P::ACCESS
    }
    fn input_schema(&self) -> Value {
        schema_of::<P>()
    }
    fn output_schema(&self) -> Value {
        schema_of::<P::Output>()
    }

    async fn invoke(&self, ctx: &Ctx<'_>, params: Value) -> Result<Value, ProcedureError> {
        // The one place access is enforced, for every transport.
        if !ctx.key.allows(P::ACCESS) {
            let scope = match P::ACCESS {
                Access::Read => "read",
                Access::Write => "write",
                Access::Admin => "admin",
            };
            return Err(ProcedureError::Forbidden(format!(
                "`{}` needs an API key with the `{scope}` scope; this key (`{}`) has [{}]",
                P::NAME,
                ctx.key.name,
                ctx.key.scopes.join(", ")
            )));
        }
        // Absent params arrive as null; `{}` lets all-optional inputs parse.
        let params = if params.is_null() { json!({}) } else { params };
        let input: P = serde_json::from_value(params)
            .map_err(|e| ProcedureError::InvalidParams(e.to_string()))?;
        let output = input.run(ctx).await?;
        serde_json::to_value(output).map_err(|e| ProcedureError::Internal(e.to_string()))
    }
}

/// Name-indexed catalogue of procedures, shared by every transport.
#[derive(Default, Clone)]
pub struct ProcedureRegistry {
    procs: Arc<HashMap<&'static str, Arc<dyn ErasedProcedure>>>,
}

impl ProcedureRegistry {
    pub fn get(&self, name: &str) -> Option<Arc<dyn ErasedProcedure>> {
        self.procs.get(name).cloned()
    }

    /// Every procedure, sorted by name.
    pub fn all(&self) -> Vec<Arc<dyn ErasedProcedure>> {
        let mut entries: Vec<_> = self.procs.values().cloned().collect();
        entries.sort_by_key(|p| p.name());
        entries
    }
}

#[derive(Default)]
struct Builder {
    procs: HashMap<&'static str, Arc<dyn ErasedProcedure>>,
}

impl Builder {
    fn with<P: Procedure>(mut self) -> Self {
        let previous = self
            .procs
            .insert(P::NAME, Arc::new(Shim::<P>(std::marker::PhantomData)));
        debug_assert!(previous.is_none(), "two procedures are named {}", P::NAME);
        self
    }
}

/// The canonical set of procedures, registered once.
pub fn registry() -> ProcedureRegistry {
    use foer_api::{assets as a, auth as au, files as f, publish as p, search as s};
    let builder = Builder::default()
        .with::<au::WhoAmI>()
        .with::<au::UpdateWorkspace>()
        .with::<au::CreateApiKey>()
        .with::<au::ListApiKeys>()
        .with::<au::RevokeApiKey>()
        .with::<f::ListFiles>()
        .with::<f::ReadFile>()
        .with::<f::WriteFile>()
        .with::<f::RemoveFile>()
        .with::<f::MoveFile>()
        .with::<f::RenderFile>()
        .with::<f::GetManifest>()
        .with::<p::Publish>()
        .with::<p::Unpublish>()
        .with::<p::Schedule>()
        .with::<a::ListAssets>()
        .with::<a::RequestAssetUpload>()
        .with::<a::ConfirmAssetUpload>()
        .with::<a::CreateAssetFromUrl>()
        .with::<a::RemoveAsset>()
        .with::<a::MoveAsset>()
        .with::<a::LinkAsset>()
        .with::<s::Search>();
    ProcedureRegistry {
        procs: Arc::new(builder.procs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_codes_map_to_jsonrpc() {
        assert_eq!(ProcedureError::InvalidParams("x".into()).code(), -32602);
        assert_eq!(ProcedureError::Failed("x".into()).code(), -32000);
        assert_eq!(ProcedureError::Internal("x".into()).code(), -32603);
    }

    #[test]
    fn every_procedure_has_an_object_schema_and_a_description() {
        let registry = registry();
        let all = registry.all();
        assert!(all.len() >= 15);
        for procedure in all {
            let schema = procedure.input_schema();
            assert_eq!(schema["type"], "object", "{} input", procedure.name());
            assert!(
                !schema.to_string().contains("$ref"),
                "{} input has a $ref",
                procedure.name()
            );
            assert!(
                procedure.description().len() > 20,
                "{} needs a description",
                procedure.name()
            );
        }
        assert!(registry.get("whoami").is_some());
        assert!(registry.get("nope").is_none());
    }

    #[test]
    fn schemas_carry_field_docs() {
        let schema = schema_of::<foer_api::files::WriteFile>();
        assert!(schema["properties"]["base_version"]["description"]
            .as_str()
            .unwrap()
            .contains("still at this version"));
        assert_eq!(schema["required"], json!(["path", "content"]));
    }
}
