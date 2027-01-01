//! Publishing: posts go live on the hosted blog and its JSON API.

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::files::FileInfo;
use crate::method;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Publish {
    pub path: String,
}

method!(Publish => FileInfo, "publish", Write,
    "Publish a post now. The current version becomes the one the public blog serves, and later \
     edits stay private until you publish again. Refused when the post points at an asset that \
     is not in the workspace, or when another published post has the same slug.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Unpublish {
    pub path: String,
}

method!(Unpublish => FileInfo, "unpublish", Write,
    "Take a published post off the public blog and return it to draft.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Schedule {
    pub path: String,
    /// When to publish, in UTC. Leave out to cancel a schedule.
    #[serde(default)]
    pub at: Option<DateTime<Utc>>,
}

method!(Schedule => FileInfo, "schedule", Write,
    "Publish a post at a time in the future, or cancel that with no `at`. The version published \
     is the one current at that time.");
