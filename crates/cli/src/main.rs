//! `foer`: write a blog from a folder and a terminal.
//!
//!   foer auth login --url <server> --key <key>  log this machine in, once
//!   foer init                                   scaffold a folder
//!   foer sync                                   two-way sync of files and assets
//!   foer watch                                  sync whenever something changes
//!   foer mcp                                    the same verbs as MCP tools, over stdio
//!   foer call <method> '<json>'                 call any procedure
//!   foer methods                                list them
//!   foer update                                 replace this binary with the newest release
//!
//! Every other command (publish, render, search, status) is a thin wrapper
//! over `call`: the server's procedures are the whole API.

mod client;
mod context;
mod mcp;
mod scaffold;
mod sync;
mod update;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use client::Client;
use context::{Context as Ctx, Login};

#[derive(Parser)]
#[command(name = "foer", version, about = "A blog you write in a folder")]
struct Cli {
    /// The workspace folder. Default: the nearest folder upwards that has
    /// a `.foer/`, else the current one.
    #[arg(long, global = true)]
    dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// The server this machine is logged in to
    #[command(subcommand)]
    Auth(Auth),
    /// Set up a folder: a `.gitignore` and a sample post
    Init {
        /// Do not write the sample blog post
        #[arg(long)]
        bare: bool,
    },
    /// Sync the folder with the server, both ways
    Sync {
        /// When both sides changed a file, take this side
        #[arg(long, value_enum)]
        prefer: Option<sync::Prefer>,
    },
    /// Keep syncing: push local edits as you save, pull remote ones
    Watch {
        /// Seconds between checks
        #[arg(long, default_value_t = 2)]
        interval: u64,
    },
    /// Who the key is, and which workspace it reaches
    Status,
    /// List every procedure the server has
    Methods,
    /// Call a procedure: foer call list_files '{"prefix": "blog"}'
    Call {
        method: String,
        /// Params as JSON. `-` reads them from stdin.
        params: Option<String>,
    },
    /// Sync, then publish a post
    Publish { path: String },
    /// Sync, then show a post as it would be published
    Render {
        path: String,
        /// Print the HTML rather than the plain text
        #[arg(long)]
        html: bool,
    },
    /// Serve sync, publish and the rest as MCP tools over stdio, for an agent working in this folder
    Mcp,
    /// Search everything
    Search { query: Vec<String> },
    /// Replace this binary with the newest release
    Update {
        /// Say whether there is a newer release, and change nothing
        #[arg(long)]
        check: bool,
    },
}

#[derive(Subcommand)]
enum Auth {
    /// Log this machine in to a server: foer auth login --url <server> --key <api key>
    Login {
        /// The server, e.g. https://foer.example.com
        #[arg(long, env = "FOER_URL")]
        url: String,
        /// An API key of that server
        #[arg(long, env = "FOER_API_KEY", hide_env_values = true)]
        key: String,
    },
    /// Who the key is, which workspace it reaches, and where it is kept
    Whoami,
    /// Forget the server and key
    Logout,
}

/// The nearest folder at or above the current one that has a `.foer/`.
fn find_root() -> Result<PathBuf> {
    let start = std::env::current_dir()?;
    let found = start.ancestors().find(|dir| dir.join(".foer").is_dir());
    Ok(found.unwrap_or(&start).to_path_buf())
}

fn init(root: &Path, bare: bool) -> Result<String> {
    fs::create_dir_all(root.join(".foer"))?;

    let mut written = Vec::new();
    // Never overwrite: `init` is safe to run again in a folder in use.
    let mut write = |relative: &str, content: &str| -> Result<()> {
        let path = root.join(relative);
        if path.exists() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, content)?;
        written.push(relative.to_string());
        Ok(())
    };
    write(".gitignore", scaffold::GITIGNORE)?;
    // Samples only go into a folder that has nothing to sync yet.
    if !bare && sync::is_empty(root) {
        for (path, content) in scaffold::SAMPLES {
            write(path, content)?;
        }
    }

    let mut out = String::new();
    for path in &written {
        out.push_str(&format!("  wrote {path}\n"));
    }
    out.push_str(&format!("Workspace folder ready at {}.\n", root.display()));
    match Login::load(&context::paths::home_dir()?)? {
        Some(login) => out.push_str(&format!("Server: {}. Next: `foer sync`.\n", login.url)),
        None => out.push_str(
            "Not logged in yet: `foer auth login --url <server> --key <api key>`, then `foer sync`.\n",
        ),
    }
    Ok(out)
}

/// Checks the key against the server before saving it: a typo should fail
/// here, not on the next command.
fn login(url: &str, key: &str) -> Result<String> {
    let url = url.trim_end_matches('/');
    let who = Client::new(url, key)?
        .call(&foer_api::auth::WhoAmI {})
        .with_context(|| format!("could not log in to {url}"))?;
    let home = context::paths::home_dir()?;
    Login {
        url: url.to_string(),
        key: key.to_string(),
    }
    .save(&home)?;
    Ok(format!(
        "logged in to {url}: workspace {} ({}), key {}\nsaved in {}\n",
        who.workspace.name,
        who.workspace.slug,
        who.key_name,
        context::paths::config_file(&home).display()
    ))
}

fn print_json(value: &Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(value)?)
}

fn sync_or_fail(client: &Client, root: &Path) -> Result<()> {
    let report = sync::run(client, root, None)?;
    if !report.conflicts.is_empty() || !report.failed.is_empty() {
        bail!("sync did not finish cleanly:\n{report}");
    }
    Ok(())
}

fn watch(client: &Client, root: &Path, interval: u64) -> Result<()> {
    let mut out = std::io::stdout();
    writeln!(out, "watching {} (ctrl-c to stop)", root.display())?;
    // A conflict stays a conflict until someone resolves it: say so once.
    let mut last_trouble = String::new();
    loop {
        match sync::run(client, root, None) {
            Ok(report) => {
                let trouble = format!("{:?}{:?}", report.conflicts, report.failed);
                let news = !report.pushed.is_empty()
                    || !report.pulled.is_empty()
                    || !report.removed_local.is_empty()
                    || !report.removed_remote.is_empty();
                if news || (trouble != last_trouble && !report.is_quiet()) {
                    write!(out, "{report}")?;
                    out.flush()?;
                }
                last_trouble = trouble;
            }
            // The server being away for a moment should not end the watch.
            Err(e) => {
                let message = format!("{e:#}");
                if message != last_trouble {
                    writeln!(std::io::stderr(), "sync failed: {message}")?;
                }
                last_trouble = message;
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(interval.max(1)));
    }
}

fn run(cli: Cli) -> Result<String> {
    let root = match &cli.dir {
        Some(dir) => dir.clone(),
        None => find_root()?,
    };
    match &cli.command {
        Command::Init { bare } => return init(&root, *bare),
        Command::Auth(Auth::Login { url, key }) => return login(url, key),
        Command::Update { check } => return update::run(*check),
        Command::Auth(Auth::Logout) => {
            let home = context::paths::home_dir()?;
            return Ok(if Login::forget(&home)? {
                format!("forgot the login in {}\n", home.display())
            } else {
                "nobody was logged in\n".to_string()
            });
        }
        _ => {}
    }

    let ctx = Ctx::build()?;
    let (client, url) = (&ctx.client, &ctx.url);

    match cli.command {
        Command::Init { .. }
        | Command::Update { .. }
        | Command::Auth(Auth::Login { .. } | Auth::Logout) => {
            unreachable!("handled above")
        }
        Command::Sync { prefer } => {
            let report = sync::run(client, &root, prefer)?;
            if !report.failed.is_empty() {
                bail!("{report}");
            }
            Ok(report.to_string())
        }
        Command::Watch { interval } => {
            watch(client, &root, interval)?;
            Ok(String::new())
        }
        Command::Status | Command::Auth(Auth::Whoami) => {
            let who = client.call(&foer_api::auth::WhoAmI {})?;
            Ok(format!(
                "server     {url}\nlogin      {}\nworkspace  {} ({})\nsite       {}\nkey        {} [{}]\nsite key   {}\n",
                context::paths::config_file(&ctx.home).display(),
                who.workspace.name,
                who.workspace.slug,
                who.workspace.public_url,
                who.key_name,
                who.scopes.join(", "),
                who.workspace.publishable_key
            ))
        }
        Command::Methods => {
            let found = client.call_raw("rpc.discover", json!({}))?;
            let mut out = String::new();
            for method in found["methods"].as_array().into_iter().flatten() {
                let name = method["name"].as_str().unwrap_or("");
                let description = method["description"].as_str().unwrap_or("");
                let first = description.split(". ").next().unwrap_or(description);
                let locked = if method["allowed"] == json!(false) {
                    " (not with this key)"
                } else {
                    ""
                };
                out.push_str(&format!("{name:<24} {first}{locked}\n"));
            }
            Ok(out)
        }
        Command::Call { method, params } => {
            let params = match params.as_deref() {
                None => json!({}),
                Some("-") => {
                    serde_json::from_reader(std::io::stdin()).context("stdin is not JSON")?
                }
                Some(text) => serde_json::from_str(text).context("params are not JSON")?,
            };
            print_json(&client.call_raw(&method, params)?)
        }
        Command::Publish { path } => {
            sync_or_fail(client, &root)?;
            let file = client.call(&foer_api::publish::Publish { path })?;
            Ok(format!(
                "{} is {}{}\n",
                file.path,
                file.status,
                file.url.map(|u| format!(" at {u}")).unwrap_or_default()
            ))
        }
        Command::Render { path, html } => {
            sync_or_fail(client, &root)?;
            let rendered = client.call(&foer_api::files::RenderFile { path })?;
            Ok(if html {
                rendered.html
            } else {
                format!("{}\n\n{}\n", print_json(&rendered.meta)?, rendered.text)
            })
        }
        Command::Mcp => {
            mcp::serve(client, &root)?;
            Ok(String::new())
        }
        Command::Search { query } => {
            let found = client.call(&foer_api::search::Search {
                query: query.join(" "),
                types: None,
                limit: None,
            })?;
            let mut out = String::new();
            for hit in found.hits {
                out.push_str(&format!(
                    "{:<10} {:<32} {}\n",
                    hit.entity_type,
                    hit.reference,
                    hit.snippet.replace('\n', " ")
                ));
            }
            if out.is_empty() {
                out.push_str("nothing found\n");
            }
            Ok(out)
        }
    }
}

fn main() -> ExitCode {
    // Results go to stdout and errors to stderr, both written here: no
    // command prints on its own.
    match run(Cli::parse()) {
        Ok(output) => {
            let mut out = std::io::stdout();
            let _ = out.write_all(output.as_bytes());
            if !output.is_empty() && !output.ends_with('\n') {
                let _ = out.write_all(b"\n");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
