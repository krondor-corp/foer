//! foer API: the shared wire shapes of the server's JSON-RPC surface (`/rpc`).
//!
//! Each procedure is one input struct that implements [`Method`]: its
//! JSON-RPC name, its description, the access it needs and its
//! output type are one compile-time contract. The server (`foer-app`)
//! implements execution on the same struct; clients (`foer-cli`) call it by
//! value. This crate carries no execution logic, only data shapes.

pub mod assets;
pub mod auth;
pub mod files;
pub mod paths;
pub mod publish;
pub mod search;

use schemars::JsonSchema;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// What a caller's API key must be allowed to do to call a method.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    /// Reads workspace data. Any key.
    Read,
    /// Changes workspace data. Needs the `write` scope.
    Write,
    /// Manages keys and workspace settings. Needs the `admin` scope.
    Admin,
}

/// A wire method, implemented ON its input struct.
pub trait Method: Serialize + DeserializeOwned + JsonSchema + Send + 'static {
    const NAME: &'static str;
    /// What the method does, written for the agent that will call it.
    const DESCRIPTION: &'static str;
    const ACCESS: Access;
    type Output: Serialize + DeserializeOwned + JsonSchema + Send;
}

/// Implements [`Method`] for an input struct.
macro_rules! method {
    ($input:ty => $output:ty, $name:literal, $access:ident, $description:expr) => {
        impl $crate::Method for $input {
            const NAME: &'static str = $name;
            const DESCRIPTION: &'static str = $description;
            const ACCESS: $crate::Access = $crate::Access::$access;
            type Output = $output;
        }
    };
}
pub(crate) use method;

/// The empty result of a method that only acts.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct Done {
    pub ok: bool,
}

impl Done {
    pub fn ok() -> Self {
        Self { ok: true }
    }
}
