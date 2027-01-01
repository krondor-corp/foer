//! One search over every kind of thing in the workspace.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::method;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Search {
    pub query: String,
    /// Only these kinds: `post`, `asset`.
    #[serde(default)]
    pub types: Option<Vec<String>>,
    /// At most 100. Default 20.
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SearchHit {
    #[serde(rename = "type")]
    pub entity_type: String,
    pub id: Uuid,
    /// How to fetch it: a file or asset path.
    pub reference: String,
    pub title: String,
    /// The matching passage, with matches wrapped in `**`.
    pub snippet: String,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SearchOutput {
    pub hits: Vec<SearchHit>,
}

method!(Search => SearchOutput, "search", Read,
    "Search everything in the workspace by text: posts and assets. Best \
     matches first. Tolerates typos in titles and paths.");
