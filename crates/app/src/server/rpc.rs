//! `/rpc`: plain JSON-RPC 2.0 over the procedure registry.
//!
//! `method` names a procedure, `params` is its input, and the procedure's
//! output is the `result` as is. `rpc.discover` lists every method with
//! its schemas, which is how `foer methods` and `foer call` know what
//! exists without the CLI being rebuilt.

use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::auth::Caller;
use super::procedures::Ctx;
use crate::state::AppState;

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
}

impl JsonRpcResponse {
    pub fn ok(id: Option<Value>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Option<Value>, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

pub const DISCOVER: &str = "rpc.discover";

pub async fn handler(
    State(state): State<AppState>,
    Caller { workspace, key }: Caller,
    Json(req): Json<JsonRpcRequest>,
) -> Json<JsonRpcResponse> {
    let id = req.id.clone();
    if req.method == DISCOVER {
        let methods: Vec<Value> = state
            .procedures
            .all()
            .iter()
            .map(|p| {
                json!({
                    "name": p.name(),
                    "description": p.description(),
                    "access": p.access(),
                    "allowed": key.allows(p.access()),
                    "inputSchema": p.input_schema(),
                    "outputSchema": p.output_schema(),
                })
            })
            .collect();
        return Json(JsonRpcResponse::ok(id, json!({ "methods": methods })));
    }
    let ctx = Ctx {
        state: &state,
        workspace: &workspace,
        key: &key,
    };
    Json(match state.procedures.get(&req.method) {
        Some(procedure) => match procedure.invoke(&ctx, req.params).await {
            Ok(result) => JsonRpcResponse::ok(id, result),
            Err(e) => JsonRpcResponse::err(id, e.code(), e.to_string()),
        },
        None => JsonRpcResponse::err(
            id,
            -32601,
            format!("method not found: {} (try {DISCOVER})", req.method),
        ),
    })
}
