//! The workspace's content files: blog posts, addressed by path. The end of a file's name says what it is (see [`crate::paths`]).

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{method, Done};

/// What a content file is, decided by the end of its name. Folders are free.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// `*.blog.md`: a blog post in Markdown with front matter.
    Post,
}

impl FileKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Post => "post",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "post" => Some(FileKind::Post),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FileInfo {
    /// The id written in a post's front matter (`id:`). It stays the same
    /// when the file moves or is renamed.
    pub id: Option<String>,
    pub path: String,
    pub kind: FileKind,
    /// Goes up by one on every change to the source.
    pub version: i32,
    pub sha256: String,
    pub size_bytes: u64,
    pub title: Option<String>,
    /// The public slug of a post.
    pub slug: Option<String>,
    /// `draft`, `scheduled`, `published` or `failed`.
    pub status: String,
    pub scheduled_for: Option<DateTime<Utc>>,
    pub published_at: Option<DateTime<Utc>>,
    /// The version the public site serves. Publishing again moves it.
    pub published_version: Option<i32>,
    /// True when the file is published and has changed since.
    pub unpublished_changes: bool,
    /// Where the published post is served.
    pub url: Option<String>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ListFiles {
    /// Only files under this folder, e.g. `krondor-org` or `krondor-org/blog`.
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ListFilesOutput {
    pub files: Vec<FileInfo>,
}

method!(ListFiles => ListFilesOutput, "list_files", Read,
    "List the workspace's posts with their id, version and publish status. Folders are free and \
     nest; a post is any file named <slug>.blog.md. Images and other files posts point at are \
     assets: see list_assets.");

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct ReadFile {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ReadFileOutput {
    pub file: FileInfo,
    /// The whole source.
    pub content: String,
    /// The file's front matter.
    pub meta: Value,
}

method!(ReadFile => ReadFileOutput, "read_file", Read, "Read a post's source and front matter.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct WriteFile {
    pub path: String,
    /// The whole new source.
    pub content: String,
    /// Refuse the write unless the file is still at this version (0 = the
    /// file must not exist yet). Leave out to overwrite whatever is there.
    #[serde(default)]
    pub base_version: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FileChange {
    pub file: FileInfo,
    /// False when the new source equals the old one, so nothing was written.
    pub changed: bool,
}

method!(WriteFile => FileChange, "write_file", Write,
    "Create a post or replace its whole source, in any folder. The path must end in .blog.md. \
     Front matter is checked: a key a post does not know is refused, with the list of keys it \
     allows (put anything else under `extra:`), and a post needs a `title`. The server writes \
     an `id` into a post that has none, so the stored source can differ from what you sent: \
     read `file.sha256` and `file.version` from the answer. That id follows the file when it \
     moves; a second file with the same id is refused.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RemoveFile {
    pub path: String,
}

method!(RemoveFile => Done, "remove_file", Write,
    "Archive a file. A published post stops being served.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MoveFile {
    pub from: String,
    pub to: String,
}

method!(MoveFile => FileChange, "move_file", Write,
    "Move or rename a file. Its id, history and publish state move with it. Refused when the \
     destination exists or does not end in .blog.md.");

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderFile {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RenderFileOutput {
    /// The post as readers would get it: asset paths are permanent URLs.
    pub html: String,
    pub text: String,
    pub meta: Value,
}

method!(RenderFile => RenderFileOutput, "render_file", Read,
    "Render a post's current source to HTML and return it, without publishing. Use it to \
     preview a draft. Refused when the post points at an asset that is not in the workspace.");

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct GetManifest {}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ManifestEntry {
    pub path: String,
    /// True for an asset, false for a post.
    pub asset: bool,
    /// The id written in the file, for a post.
    #[serde(default)]
    pub id: Option<String>,
    pub sha256: String,
    pub version: i32,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GetManifestOutput {
    pub entries: Vec<ManifestEntry>,
}

method!(GetManifest => GetManifestOutput, "get_manifest", Read,
    "Every file and asset of the workspace with its hash and version. `foer sync` compares it \
     with a local folder to decide what to push and pull.");
