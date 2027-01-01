//! `foer`: write a blog from a folder and a terminal.
//!
//!   foer init --url https://foer.example.com    scaffold a folder, save the server and key
//!   foer sync                                   two-way sync of files and assets
//!   foer watch                                  sync whenever something changes
//!   foer mcp                                    the same verbs as MCP tools, over stdio
//!   foer call <method> '<json>'                 call any procedure
//!   foer methods                                list them
//!
//! Every other command (publish, render, search, status) is a thin wrapper
//! over `call`: the server's procedures are the whole API.

mod client;
mod mcp;
mod scaffold;
mod sync;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use client::Client;

#[derive(Parser)]
#[command(name = "foer", version, about = "A blog you write in a folder")]
struct Cli {
    /// The workspace folder. Default: the nearest folder upwards that has
    /// a `.foer/`, else the current one.
    #[arg(long, global = true)]
    dir: Option<PathBuf>,
    /// Server URL. Overrides `.foer/config.toml`.
    #[arg(long, global = true, env = "FOER_URL")]
    url: Option<String>,
    /// API key. Overrides `.foer/config.toml`.
    #[arg(long, global = true, env = "FOER_API_KEY", hide_env_values = true)]
    key: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Set up a folder: a sample post, and where the server is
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
}

#[derive(Default, Serialize, Deserialize)]
struct Config {
    url: Option<String>,
    key: Option<String>,
}

impl Config {
    fn path(root: &Path) -> PathBuf {
        root.join(".foer").join("config.toml")
    }

    fn load(root: &Path) -> Result<Self> {
        match fs::read_to_string(Self::path(root)) {
            Ok(text) => toml::from_str(&text).context("`.foer/config.toml` is not valid"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Saved readable by the owner only: it holds an API key.
    fn save(&self, root: &Path) -> Result<()> {
        let path = Self::path(root);
        fs::create_dir_all(path.parent().unwrap_or(root))?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options
            .open(&path)?
            .write_all(toml::to_string(self)?.as_bytes())?;
        Ok(())
    }
}

/// The nearest folder at or above the current one that has a `.foer/`.
fn find_root() -> Result<PathBuf> {
    let start = std::env::current_dir()?;
    let found = start.ancestors().find(|dir| dir.join(".foer").is_dir());
    Ok(found.unwrap_or(&start).to_path_buf())
}

fn init(root: &Path, cli: &Cli, bare: bool) -> Result<String> {
    fs::create_dir_all(root)?;
    let mut config = Config::load(root)?;
    if cli.url.is_some() {
        config.url.clone_from(&cli.url);
    }
    if cli.key.is_some() {
        config.key.clone_from(&cli.key);
    }
    config.save(root)?;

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
    match (&config.url, &config.key) {
        (Some(url), Some(_)) => out.push_str(&format!("Server: {url}. Next: `foer sync`.\n")),
        _ => out.push_str("No server yet: rerun with `--url <server> --key <api key>`.\n"),
    }
    Ok(out)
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
    if let Command::Init { bare } = &cli.command {
        return init(&root, &cli, *bare);
    }

    let config = Config::load(&root)?;
    let url = cli
        .url
        .clone()
        .or(config.url)
        .context("no server URL: run `foer init --url <server> --key <api key>`")?;
    let key = cli
        .key
        .clone()
        .or(config.key)
        .context("no API key: run `foer init --key <api key>` or set FOER_API_KEY")?;
    let client = Client::new(&url, &key)?;

    match cli.command {
        Command::Init { .. } => unreachable!("handled above"),
        Command::Sync { prefer } => {
            let report = sync::run(&client, &root, prefer)?;
            if !report.failed.is_empty() {
                bail!("{report}");
            }
            Ok(report.to_string())
        }
        Command::Watch { interval } => {
            watch(&client, &root, interval)?;
            Ok(String::new())
        }
        Command::Status => {
            let who = client.call(&foer_api::auth::WhoAmI {})?;
            Ok(format!(
                "server     {url}\nworkspace  {} ({})\nsite       {}\nkey        {} [{}]\nsite key   {}\n",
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
            sync_or_fail(&client, &root)?;
            let file = client.call(&foer_api::publish::Publish { path })?;
            Ok(format!(
                "{} is {}{}\n",
                file.path,
                file.status,
                file.url.map(|u| format!(" at {u}")).unwrap_or_default()
            ))
        }
        Command::Render { path, html } => {
            sync_or_fail(&client, &root)?;
            let rendered = client.call(&foer_api::files::RenderFile { path })?;
            Ok(if html {
                rendered.html
            } else {
                format!("{}\n\n{}\n", print_json(&rendered.meta)?, rendered.text)
            })
        }
        Command::Mcp => {
            mcp::serve(&client, &root)?;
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
