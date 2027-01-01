//! Who is calling, API keys, and workspace settings.

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{method, Done};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Workspace {
    pub id: Uuid,
    pub slug: String,
    pub name: String,
    /// Where this workspace's blog and assets are served.
    pub public_url: String,
    /// The key a site sends to read published posts. Not a secret.
    pub publishable_key: String,
    /// Hostnames that serve this workspace's site.
    pub domains: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct WhoAmI {}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WhoAmIOutput {
    pub workspace: Workspace,
    pub key_name: String,
    /// `read` is implied; `write` and `admin` are granted per key.
    pub scopes: Vec<String>,
}

method!(WhoAmI => WhoAmIOutput, "whoami", Read,
    "The workspace this API key belongs to, its settings, and what the key may do.");

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct UpdateWorkspace {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub domains: Option<Vec<String>>,
}

method!(UpdateWorkspace => Workspace, "update_workspace", Admin,
    "Change workspace settings: its name and the hostnames that serve its site. Fields you \
     leave out keep their value.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ApiKeyInfo {
    pub id: Uuid,
    pub name: String,
    /// The key's first characters, to tell keys apart.
    pub prefix: String,
    pub scopes: Vec<String>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CreateApiKey {
    pub name: String,
    /// Any of `write`, `admin`. An empty list is a read-only key.
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CreateApiKeyOutput {
    /// The key itself. Shown once: only its hash is stored.
    pub key: String,
    pub info: ApiKeyInfo,
}

method!(CreateApiKey => CreateApiKeyOutput, "create_api_key", Admin,
    "Create an API key for this workspace. With no scopes it can only read; `write` lets it \
     edit and publish, `admin` lets it manage keys and settings.");

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ListApiKeys {}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ListApiKeysOutput {
    pub keys: Vec<ApiKeyInfo>,
}

method!(ListApiKeys => ListApiKeysOutput, "list_api_keys", Admin, "List this workspace's API keys.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RevokeApiKey {
    pub id: Uuid,
}

method!(RevokeApiKey => Done, "revoke_api_key", Admin,
    "Revoke an API key. It stops working at once.");
