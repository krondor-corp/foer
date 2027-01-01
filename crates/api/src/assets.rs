//! Assets: binary files (images, fonts, downloads). They sit anywhere in
//! the workspace tree, beside the files that use them, and are stored by
//! the hash of their bytes.

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{method, Done};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Asset {
    pub id: Uuid,
    /// Workspace path, e.g. `krondor-org/blog/launch/hero.png`.
    pub path: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub sha256: String,
    /// Pixel size, for images.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// `pending` (upload requested, bytes not confirmed) or `ready`.
    pub status: String,
    /// The permanent public URL of these exact bytes, built from their
    /// hash. It keeps working when the asset is moved or replaced, and it
    /// is what published posts point at. For images,
    /// `?w=800` resizes and `?fm=webp` converts.
    pub url: String,
    /// The public URL of whatever is at this path now. It changes content
    /// when the asset is replaced and breaks when it is moved.
    pub path_url: String,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ListAssets {
    /// Only assets under this folder.
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ListAssetsOutput {
    pub assets: Vec<Asset>,
}

method!(ListAssets => ListAssetsOutput, "list_assets", Read,
    "List the workspace's assets with their public URLs.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RequestAssetUpload {
    /// Where the asset will live, e.g. `krondor-org/blog/launch/hero.png`.
    pub path: String,
    pub content_type: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RequestAssetUploadOutput {
    pub asset: Asset,
    /// PUT the file's bytes here, then call confirm_asset_upload.
    pub upload_url: String,
    /// Seconds until `upload_url` stops working.
    pub expires_in: u64,
}

method!(RequestAssetUpload => RequestAssetUploadOutput, "request_asset_upload", Write,
    "Start uploading an asset: returns a URL to PUT the file's bytes to. Call \
     confirm_asset_upload afterwards. Put it in any folder, usually beside the file that uses \
     it; that file then refers to it by relative path (`![](./hero.png)` in \
     Markdown). Images, fonts and small downloads only: video and PDF \
     are refused, and so is anything over the size limit. Text files are not assets: use \
     write_file.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ConfirmAssetUpload {
    pub path: String,
}

method!(ConfirmAssetUpload => Asset, "confirm_asset_upload", Write,
    "Finish an upload started with request_asset_upload: checks the bytes arrived, records \
     their hash and image size, and makes the asset public.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CreateAssetFromUrl {
    pub path: String,
    /// A public http(s) URL to copy the bytes from.
    pub url: String,
}

method!(CreateAssetFromUrl => Asset, "create_asset_from_url", Write,
    "Create an asset by downloading a public URL. Replaces an asset already at that path; the \
     bytes it had stay reachable at their permanent `url`.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RemoveAsset {
    pub path: String,
}

method!(RemoveAsset => Done, "remove_asset", Write,
    "Archive an asset. Its `path_url` stops working. Its permanent `url` keeps working, so \
     posts already published keep their images.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MoveAsset {
    pub from: String,
    pub to: String,
}

method!(MoveAsset => Asset, "move_asset", Write,
    "Move or rename an asset. Its permanent `url` stays the same; its `path_url` changes with \
     the path. Files that refer to it by a relative path need that path updated.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LinkAsset {
    /// Where the asset will live.
    pub path: String,
    /// The SHA-256 of the bytes, in hex.
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LinkAssetOutput {
    /// False when the workspace has never stored these bytes: upload them.
    pub stored: bool,
    pub asset: Option<Asset>,
}

method!(LinkAsset => LinkAssetOutput, "link_asset", Write,
    "Create or replace an asset from bytes the workspace already stores, named by their \
     SHA-256. Nothing is uploaded. `stored: false` means the bytes are not here yet: upload \
     them with request_asset_upload. `foer sync` calls this first, so a moved or copied image \
     is never sent twice.");
