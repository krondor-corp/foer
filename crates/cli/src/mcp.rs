//! `foer mcp`: the blog's verbs as MCP tools, over stdio.
//!
//! The server runs in the workspace folder, beside the agent. The agent
//! reads and edits posts as files, with its own tools; what it needs from
//! foer is what files cannot do: sync them, publish them, and ask the
//! server what is live. So there are no read or write tools here.
//!
//! One JSON-RPC message per line, in and out. Nothing else is ever written
//! to stdout.

use std::io::{BufRead, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use foer_api::files::{ListFiles, RenderFile};
use foer_api::publish::{Publish, Schedule, Unpublish};
use foer_api::search::Search;
use serde_json::{json, Value};

use crate::client::Client;
use crate::sync;

const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "foer publishes the blog kept in this folder.\n\n\
A post is any file named <slug>.blog.md, in any folder: Markdown with YAML front matter. Front matter keys: \
title (required), slug, description, date, tags, author, image, and `extra:` for anything else; an unknown key \
is refused. The server writes an `id:` line into each post: leave it, it is how a moved post stays the same post.\n\n\
Images sit beside the post and are referred to by relative path: `![alt](./chart.png)`. Only posts and the \
files they point at are synced; everything else in the folder is left alone.\n\n\
Read and edit posts as files, with your own file tools. Then: `sync` sends your edits to the server and brings \
down anyone else's; `publish` makes the current version of a post public; `schedule` and `unpublish` do what \
they say; `render` shows a post's HTML without publishing; `list_posts` and `search` say what the server has. \
An edit to a published post stays private until it is published again.";

fn tools() -> Value {
    let path = json!({ "type": "string", "description": "The post's path in the folder, e.g. blog/hello.blog.md" });
    json!([
        {
            "name": "sync",
            "description": "Two-way sync of this folder with the server: pushes posts and the images they point at, pulls changes made elsewhere. A post changed on both sides is a conflict: the local file is kept, the server's copy is written beside it as <name>.remote, and nothing is pushed for it until you resolve it or pass `prefer`.",
            "inputSchema": { "type": "object", "properties": {
                "prefer": { "type": "string", "enum": ["local", "remote"], "description": "Which side wins for files changed on both. Leave out to report conflicts." }
            } }
        },
        {
            "name": "status",
            "description": "Which server and workspace this folder is connected to, where its blog is served, and what this key may do.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_posts",
            "description": "The posts the server has, with status (draft, scheduled, published), public URL, and whether a published post has unpublished changes. Does not sync first.",
            "inputSchema": { "type": "object", "properties": {
                "prefix": { "type": "string", "description": "Only posts under this folder." }
            } }
        },
        {
            "name": "publish",
            "description": "Sync, then make the post's current version public. Refused when the sync has conflicts, when the post points at an image that is not there, or when another published post has its slug.",
            "inputSchema": { "type": "object", "properties": { "path": path }, "required": ["path"] }
        },
        {
            "name": "schedule",
            "description": "Sync, then publish the post at a time in the future. With no `at`, cancels its schedule.",
            "inputSchema": { "type": "object", "properties": {
                "path": path,
                "at": { "type": "string", "description": "When to publish: an RFC 3339 time, e.g. 2027-01-05T09:00:00Z." }
            }, "required": ["path"] }
        },
        {
            "name": "unpublish",
            "description": "Take a published post off the public blog. The file stays, as a draft.",
            "inputSchema": { "type": "object", "properties": { "path": path }, "required": ["path"] }
        },
        {
            "name": "render",
            "description": "Sync, then return the post's HTML as readers would get it, without publishing.",
            "inputSchema": { "type": "object", "properties": { "path": path }, "required": ["path"] }
        },
        {
            "name": "search",
            "description": "Search the server's posts and assets by text. Tolerates typos.",
            "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } }, "required": ["query"] }
        }
    ])
}

fn text(arguments: &Value, key: &str) -> Result<String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .with_context(|| format!("`{key}` is required"))
}

/// Syncs, and fails when the folder and the server do not agree afterwards.
fn sync_clean(client: &Client, root: &Path) -> Result<()> {
    let report = sync::run(client, root, None)?;
    if !report.conflicts.is_empty() || !report.failed.is_empty() {
        bail!("sync did not finish cleanly, so nothing else was done:\n{report}");
    }
    Ok(())
}

fn call(client: &Client, root: &Path, name: &str, arguments: &Value) -> Result<String> {
    match name {
        "sync" => {
            let prefer = match arguments.get("prefer").and_then(Value::as_str) {
                None => None,
                Some("local") => Some(sync::Prefer::Local),
                Some("remote") => Some(sync::Prefer::Remote),
                Some(other) => bail!("`prefer` is `local` or `remote`, not `{other}`"),
            };
            Ok(sync::run(client, root, prefer)?.to_string())
        }
        "status" => {
            let who = client.call(&foer_api::auth::WhoAmI {})?;
            Ok(format!(
                "folder     {}\nworkspace  {} ({})\nsite       {}\nkey        {} [{}]\n",
                root.display(),
                who.workspace.name,
                who.workspace.slug,
                who.workspace.public_url,
                who.key_name,
                who.scopes.join(", ")
            ))
        }
        "list_posts" => {
            let prefix = arguments
                .get("prefix")
                .and_then(Value::as_str)
                .map(str::to_string);
            let found = client.call(&ListFiles { prefix })?;
            Ok(serde_json::to_string_pretty(&found.files)?)
        }
        "publish" => {
            sync_clean(client, root)?;
            let file = client.call(&Publish {
                path: text(arguments, "path")?,
            })?;
            Ok(format!(
                "{} is {}{}",
                file.path,
                file.status,
                file.url.map(|u| format!(" at {u}")).unwrap_or_default()
            ))
        }
        "schedule" => {
            sync_clean(client, root)?;
            let at = match arguments.get("at").and_then(Value::as_str) {
                None => None,
                Some(raw) => Some(
                    DateTime::parse_from_rfc3339(raw)
                        .with_context(|| format!("`at` is not an RFC 3339 time: {raw}"))?
                        .with_timezone(&Utc),
                ),
            };
            let file = client.call(&Schedule {
                path: text(arguments, "path")?,
                at,
            })?;
            Ok(match file.scheduled_for {
                Some(when) => format!("{} will be published at {when}", file.path),
                None => format!("{} is no longer scheduled ({})", file.path, file.status),
            })
        }
        "unpublish" => {
            let file = client.call(&Unpublish {
                path: text(arguments, "path")?,
            })?;
            Ok(format!("{} is {}", file.path, file.status))
        }
        "render" => {
            sync_clean(client, root)?;
            let rendered = client.call(&RenderFile {
                path: text(arguments, "path")?,
            })?;
            Ok(rendered.html)
        }
        "search" => {
            let found = client.call(&Search {
                query: text(arguments, "query")?,
                types: None,
                limit: None,
            })?;
            Ok(serde_json::to_string_pretty(&found.hits)?)
        }
        other => bail!("there is no tool named `{other}`"),
    }
}

/// The answer to one message, or `None` for a notification.
fn answer(client: &Client, root: &Path, message: &Value) -> Option<Value> {
    let id = message.get("id").filter(|id| !id.is_null())?.clone();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| PROTOCOL_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "foer", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            // A tool that fails is a result the agent can read and act on,
            // not a protocol error.
            Ok(match call(client, root, name, &arguments) {
                Ok(text) => {
                    json!({ "content": [{ "type": "text", "text": text }], "isError": false })
                }
                Err(e) => {
                    json!({ "content": [{ "type": "text", "text": format!("{e:#}") }], "isError": true })
                }
            })
        }
        other => Err(json!({ "code": -32601, "message": format!("method not found: {other}") })),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    })
}

/// Serves until stdin closes.
pub fn serve(client: &Client, root: &Path) -> Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => answer(client, root, &message),
            Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null,
                "error": { "code": -32700, "message": format!("not JSON: {e}") } })),
        };
        if let Some(reply) = reply {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}
