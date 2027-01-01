//! Two-way sync between a local folder and a foer workspace.
//!
//! The folder can hold anything: it may be a vault of notes. Sync takes
//! only what is foer's business:
//!
//!   - posts: files named `*.blog.md`, wherever they sit;
//!   - the files those posts point at (an image in the body, `image:` in
//!     front matter), which sync as assets.
//!
//! Everything else is never read, uploaded or touched. Nor are dotfiles,
//! `node_modules`, other Markdown files even when a post links to them,
//! and whatever `.foerignore` lists.
//!
//! Sync is a three-way merge by whole file, against what both sides had
//! at the last sync (`.foer/state.json`):
//!
//!   changed here only      -> push
//!   changed there only     -> pull
//!   changed on both sides  -> conflict: the local file is kept, the
//!                             server's copy is written next to it as
//!                             `<name>.remote`, and nothing is pushed
//!
//! A file deleted on one side is deleted on the other, unless the other
//! side changed it since: then it is kept and reported. An image no post
//! points at any more is removed from the server; its bytes stay there,
//! so posts already published keep it.
//!
//! A move is a move, not a delete and a create. A post carries an `id`
//! the server wrote into it; the
//! same id at a new path is moved on the server, with its history and
//! publish state. An asset that turns up at a new path with the same
//! bytes is moved too, and never uploaded twice: the server stores bytes
//! by their hash and is asked first whether it has them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use foer_api::assets::{LinkAsset, MoveAsset, RemoveAsset};
use foer_api::files::{GetManifest, MoveFile, ReadFile, RemoveFile, WriteFile};
use foer_api::paths;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::client::Client;

const CONFLICT_SUFFIX: &str = ".remote";
const FOLDER_SKIP: &[&str] = &["node_modules"];
const IGNORE_FILE: &str = ".foerignore";

/// What both sides agreed on at the last sync, by path.
#[derive(Default, Serialize, Deserialize)]
pub struct State {
    /// The server these files were last synced with. The state says
    /// nothing about any other one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub files: BTreeMap<String, Entry>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub sha256: String,
    pub version: i32,
    /// The id written in the file, for kinds that carry one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl State {
    fn path(root: &Path) -> PathBuf {
        root.join(".foer").join("state.json")
    }

    pub fn load(root: &Path) -> Result<Self> {
        match fs::read(Self::path(root)) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .context("`.foer/state.json` is not valid: delete it to start over"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = Self::path(root);
        fs::create_dir_all(path.parent().unwrap_or(root))?;
        // Write then rename: an interrupted save must not leave half a file.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

/// Which side wins when both changed a file.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Prefer {
    Local,
    Remote,
}

#[derive(Default)]
pub struct Report {
    pub pushed: Vec<String>,
    pub pulled: Vec<String>,
    pub moved: Vec<String>,
    pub removed_remote: Vec<String>,
    pub removed_local: Vec<String>,
    pub conflicts: Vec<String>,
    pub failed: Vec<(String, String)>,
}

impl Report {
    pub fn is_quiet(&self) -> bool {
        !self.changed() && self.conflicts.is_empty() && self.failed.is_empty()
    }

    /// True when something moved between the two sides.
    pub fn changed(&self) -> bool {
        !(self.pushed.is_empty()
            && self.pulled.is_empty()
            && self.moved.is_empty()
            && self.removed_remote.is_empty()
            && self.removed_local.is_empty())
    }
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let groups: [(&str, &Vec<String>); 6] = [
            ("moved", &self.moved),
            ("pushed", &self.pushed),
            ("pulled", &self.pulled),
            ("removed on server", &self.removed_remote),
            ("removed locally", &self.removed_local),
            ("CONFLICT", &self.conflicts),
        ];
        for (label, paths) in groups {
            for path in paths {
                writeln!(f, "{label:>18}  {path}")?;
            }
        }
        for (path, why) in &self.failed {
            writeln!(f, "{:>18}  {path}: {why}", "REFUSED")?;
        }
        if !self.conflicts.is_empty() {
            writeln!(
                f,
                "\nBoth sides changed the files marked CONFLICT. Yours are untouched; the server's copies are beside \
                 them as `*{CONFLICT_SUFFIX}`.\nMerge by hand and delete the `{CONFLICT_SUFFIX}` file, or rerun with \
                 `--prefer local` or `--prefer remote`."
            )?;
        }
        if self.is_quiet() {
            writeln!(f, "in sync")?;
        }
        Ok(())
    }
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_asset(path: &str) -> bool {
    !paths::is_content(path)
}

/// Lines of `.foerignore`: a path, a folder, or a pattern with `*`.
struct Ignore(Vec<String>);

impl Ignore {
    fn load(root: &Path) -> Self {
        let lines = fs::read_to_string(root.join(IGNORE_FILE)).unwrap_or_default();
        Self(
            lines
                .lines()
                .map(|l| l.trim().trim_matches('/').to_string())
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .collect(),
        )
    }

    fn matches(&self, path: &str) -> bool {
        let name = paths::file_name(path);
        self.0.iter().any(|pattern| {
            if pattern.contains('*') {
                glob(pattern, path) || glob(pattern, name)
            } else {
                path == pattern || path.starts_with(&format!("{pattern}/")) || name == pattern
            }
        })
    }
}

/// `*` matches any run of characters. Nothing else is special.
fn glob(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        if last {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.is_empty()
}

struct Local {
    sha256: String,
    id: Option<String>,
}

/// Text files a post may link to that are never taken for assets: in a
/// folder of notes, a link to another note is not a request to publish it.
const NEVER_ASSETS: &[&str] = &["md", "markdown", "txt", "html", "htm"];

/// `base_dir` joined with `relative`, as the server resolves a post's
/// references. `None` when it is not a path in the folder.
fn join(base_dir: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = if relative.starts_with('/') {
        Vec::new()
    } else {
        base_dir.split('/').filter(|p| !p.is_empty()).collect()
    };
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The value of each `src`, `href` and `poster` attribute in raw HTML.
fn html_targets(html: &str, out: &mut Vec<String>) {
    for attribute in ["src=", "href=", "poster="] {
        let mut rest = html;
        while let Some(at) = rest.find(attribute) {
            rest = &rest[at + attribute.len()..];
            let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
                continue;
            };
            if let Some(end) = rest[1..].find(quote) {
                out.push(rest[1..=end].to_string());
            }
        }
    }
}

/// The workspace paths a post points at: images and links in its body,
/// and `image:` in its front matter. Only paths, not URLs.
fn references(post: &str, source: &str) -> BTreeSet<String> {
    let mut targets = Vec::new();
    for event in pulldown_cmark::Parser::new(source) {
        match event {
            pulldown_cmark::Event::Start(
                pulldown_cmark::Tag::Image { dest_url, .. }
                | pulldown_cmark::Tag::Link { dest_url, .. },
            ) => targets.push(dest_url.to_string()),
            pulldown_cmark::Event::Html(html) | pulldown_cmark::Event::InlineHtml(html) => {
                html_targets(&html, &mut targets);
            }
            _ => {}
        }
    }
    if let Some(rest) = source.strip_prefix("---") {
        for line in rest.lines().skip(1).take_while(|l| l.trim_end() != "---") {
            if let Some(value) = line.strip_prefix("image:") {
                targets.push(value.trim().trim_matches(['"', '\'']).to_string());
            }
        }
    }
    let base_dir = paths::parent(post);
    targets
        .iter()
        .filter(|t| !t.starts_with("//") && !t.starts_with('#') && !t.contains("://"))
        .filter(|t| !t.starts_with("mailto:") && !t.starts_with("tel:"))
        .filter_map(|t| {
            let cut = t.find(['?', '#']).unwrap_or(t.len());
            join(base_dir, &t[..cut])
        })
        .filter(|path| {
            !paths::is_content(path)
                && !NEVER_ASSETS.contains(&paths::extension(path).to_ascii_lowercase().as_str())
        })
        .collect()
}

/// Every file under `root` that sync could take, by workspace path.
fn walk(root: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let ignore = Ignore::load(root);
    let mut found = BTreeMap::new();
    let walker = walkdir::WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            // Editors and the OS leave dotfiles and swap files around.
            !name.starts_with('.') && !(e.file_type().is_dir() && FOLDER_SKIP.contains(&&*name))
        });
    for entry in walker {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        if name.ends_with(CONFLICT_SUFFIX) || name.ends_with('~') {
            continue;
        }
        let relative = entry.path().strip_prefix(root)?;
        let path = relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if !ignore.matches(&path) {
            found.insert(path, entry.path().to_path_buf());
        }
    }
    Ok(found)
}

/// What syncs: every post under `root`, and the files posts point at.
/// Nothing else is read.
fn scan(root: &Path) -> Result<BTreeMap<String, Local>> {
    let files = walk(root)?;
    let mut found = BTreeMap::new();
    let mut wanted = BTreeSet::new();
    for (path, on_disk) in files.iter().filter(|(path, _)| paths::is_content(path)) {
        let bytes = fs::read(on_disk)?;
        let text = String::from_utf8_lossy(&bytes);
        wanted.extend(references(path, &text));
        found.insert(
            path.clone(),
            Local {
                sha256: sha256(&bytes),
                id: paths::find_id(path, &text),
            },
        );
    }
    for path in wanted {
        if let Some(on_disk) = files.get(&path) {
            found.insert(
                path,
                Local {
                    sha256: sha256(&fs::read(on_disk)?),
                    id: None,
                },
            );
        }
    }
    Ok(found)
}

/// True when the folder holds nothing that would sync yet.
pub fn is_empty(root: &Path) -> bool {
    scan(root).map(|found| found.is_empty()).unwrap_or(false)
}

/// Where a workspace path lives on disk. Refuses anything that would
/// leave the folder or land somewhere sync itself never reads: the path
/// came from the server.
fn local_path(root: &Path, path: &str) -> Result<PathBuf> {
    let safe = !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.contains('\\')
                && !FOLDER_SKIP.contains(&part)
        });
    anyhow::ensure!(
        safe,
        "the server listed a path that cannot be synced: {path}"
    );
    Ok(root.join(path))
}

fn write_local(target: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(target, bytes).with_context(|| format!("could not write {}", target.display()))
}

struct Sync<'a> {
    client: &'a Client,
    root: &'a Path,
    state: State,
    report: Report,
}

impl Sync<'_> {
    fn fetch(&self, path: &str) -> Result<Vec<u8>> {
        if is_asset(path) {
            return self.client.get_asset(path);
        }
        let read = self.client.call(&ReadFile {
            path: path.to_string(),
        })?;
        Ok(read.content.into_bytes())
    }

    fn pull(&mut self, path: &str, remote: &Entry) -> Result<()> {
        let bytes = self.fetch(path)?;
        write_local(&local_path(self.root, path)?, &bytes)?;
        self.state.files.insert(
            path.to_string(),
            Entry {
                sha256: sha256(&bytes),
                version: remote.version,
                id: remote.id.clone(),
            },
        );
        self.report.pulled.push(path.to_string());
        Ok(())
    }

    /// Pushes the local file. `expect` is the server version this change
    /// is based on; the server refuses if it has moved on since.
    fn push(&mut self, path: &str, expect: Option<i32>) -> Result<()> {
        let target = local_path(self.root, path)?;
        let bytes = fs::read(&target)?;
        let hash = sha256(&bytes);
        if is_asset(path) {
            // Bytes the server already holds (a moved or copied image) are
            // linked, not sent again.
            let linked = self.client.call(&LinkAsset {
                path: path.to_string(),
                sha256: hash.clone(),
            })?;
            if !linked.stored {
                let content_type = mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .to_string();
                self.client.put_asset(path, &content_type, bytes)?;
            }
            self.state.files.insert(
                path.to_string(),
                Entry {
                    sha256: hash,
                    // Assets have no guarded write; the next manifest has the version.
                    version: expect.unwrap_or(0) + 1,
                    id: None,
                },
            );
            self.report.pushed.push(path.to_string());
            return Ok(());
        }

        let content = String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("not UTF-8 text"))?;
        let change = self.client.call(&WriteFile {
            path: path.to_string(),
            content,
            base_version: expect,
        })?;
        let file = change.file;
        if file.sha256 != hash {
            // The server wrote into the source (the file's `id`): take its
            // copy, so both sides hold the same text.
            let theirs = self.fetch(path)?;
            write_local(&target, &theirs)?;
        }
        self.state.files.insert(
            path.to_string(),
            Entry {
                sha256: file.sha256.clone(),
                version: file.version,
                id: file.id.clone(),
            },
        );
        self.report.pushed.push(path.to_string());
        Ok(())
    }

    fn remove_remote(&mut self, path: &str) -> Result<()> {
        if is_asset(path) {
            self.client.call(&RemoveAsset {
                path: path.to_string(),
            })?;
        } else {
            self.client.call(&RemoveFile {
                path: path.to_string(),
            })?;
        }
        self.state.files.remove(path);
        self.report.removed_remote.push(path.to_string());
        Ok(())
    }

    fn remove_local(&mut self, path: &str) -> Result<()> {
        fs::remove_file(local_path(self.root, path)?)?;
        self.state.files.remove(path);
        self.report.removed_local.push(path.to_string());
        Ok(())
    }

    fn conflict(
        &mut self,
        path: &str,
        remote: Option<&Entry>,
        prefer: Option<Prefer>,
    ) -> Result<()> {
        match (prefer, remote) {
            (Some(Prefer::Local), remote) => self.push(path, remote.map(|r| r.version)),
            (Some(Prefer::Remote), Some(remote)) => self.pull(path, remote),
            (Some(Prefer::Remote), None) => self.remove_local(path),
            (None, remote) => {
                if remote.is_some() {
                    let bytes = self.fetch(path)?;
                    let mut beside = local_path(self.root, path)?.into_os_string();
                    beside.push(CONFLICT_SUFFIX);
                    write_local(Path::new(&beside), &bytes)?;
                }
                self.report.conflicts.push(path.to_string());
                Ok(())
            }
        }
    }

    fn one(
        &mut self,
        path: &str,
        local: Option<&String>,
        remote: Option<&Entry>,
        prefer: Option<Prefer>,
    ) -> Result<()> {
        let base = self.state.files.get(path).cloned();
        let base_hash = base.as_ref().map(|b| &b.sha256);
        let remote_hash = remote.map(|r| &r.sha256);
        let local_changed = local != base_hash;
        let remote_changed = remote_hash != base_hash;

        match (local, remote) {
            (None, None) => {
                self.state.files.remove(path);
                Ok(())
            }
            // Same on both sides: just remember it.
            (Some(l), Some(r)) if *l == r.sha256 => {
                self.state.files.insert(path.to_string(), r.clone());
                Ok(())
            }
            (Some(_), Some(r)) => match (local_changed, remote_changed) {
                (true, false) => self.push(path, Some(r.version)),
                (false, true) => self.pull(path, r),
                _ => self.conflict(path, Some(r), prefer),
            },
            // Only here.
            (Some(_), None) if base.is_none() => self.push(path, None),
            (Some(_), None) if !local_changed => self.remove_local(path),
            (Some(_), None) => self.conflict(path, None, prefer),
            // Only there. A file sitting at that path that sync does not
            // take (an image no post points at) is not overwritten.
            (None, Some(r)) if base.is_none() => {
                let on_disk = local_path(self.root, path)?;
                match fs::read(&on_disk) {
                    Ok(bytes) if sha256(&bytes) != r.sha256 => self.conflict(path, Some(r), prefer),
                    _ => self.pull(path, r),
                }
            }
            (None, Some(_)) if !remote_changed => self.remove_remote(path),
            // Deleted here, changed there: the change wins over the delete.
            (None, Some(r)) => self.pull(path, r),
        }
    }

    /// Tells the server that `from` is now at `to`, and updates what both
    /// sides are known to hold so the rest of the pass sees one file.
    fn relocate(
        &mut self,
        from: &str,
        to: &str,
        remote: &mut BTreeMap<String, Entry>,
    ) -> Result<()> {
        let version = if is_asset(from) {
            self.client.call(&MoveAsset {
                from: from.to_string(),
                to: to.to_string(),
            })?;
            remote.get(from).map_or(1, |r| r.version + 1)
        } else {
            self.client
                .call(&MoveFile {
                    from: from.to_string(),
                    to: to.to_string(),
                })?
                .file
                .version
        };
        if let Some(mut entry) = remote.remove(from) {
            entry.version = version;
            remote.insert(to.to_string(), entry);
        }
        if let Some(mut entry) = self.state.files.remove(from) {
            entry.version = version;
            self.state.files.insert(to.to_string(), entry);
        }
        self.report.moved.push(format!("{from} -> {to}"));
        Ok(())
    }
}

/// Files that left one path and turned up at another since the last
/// sync: `(from, to)`. A content file is known by its id, an asset by its
/// bytes. Only clear cases count: the old path is gone here and still on
/// the server, and the new path is new to both sides.
fn moves(
    state: &State,
    local: &BTreeMap<String, Local>,
    remote: &BTreeMap<String, Entry>,
) -> Vec<(String, String)> {
    let fresh = |path: &str| !state.files.contains_key(path) && !remote.contains_key(path);
    let mut taken = BTreeSet::new();
    let mut found = Vec::new();
    for (from, base) in &state.files {
        if local.contains_key(from) || !remote.contains_key(from) {
            continue;
        }
        let to = local.iter().find(|(to, there)| {
            if !fresh(to) || taken.contains(*to) || is_asset(to) != is_asset(from) {
                return false;
            }
            match &base.id {
                Some(id) => there.id.as_ref() == Some(id),
                None => is_asset(from) && there.sha256 == base.sha256,
            }
        });
        if let Some((to, _)) = to {
            taken.insert(to.clone());
            found.push((from.clone(), to.clone()));
        }
    }
    found
}

/// Assets first, then the posts that point at them.
fn order(path: &str) -> u8 {
    u8::from(paths::is_content(path))
}

/// One pass. The state file is saved even when some files failed, so the
/// ones that worked are not redone.
pub fn run(client: &Client, root: &Path, prefer: Option<Prefer>) -> Result<Report> {
    let mut state = State::load(root)?;
    // Against another server every post here would look deleted there,
    // and be removed from this folder.
    match &state.server {
        Some(server) if server != client.url() => bail!(
            "this folder was last synced with {server}, and you are logged in to {}.\n\
             Log in to {server} again, or delete `.foer/state.json` to start this folder over on the new server.",
            client.url()
        ),
        _ => state.server = Some(client.url().to_string()),
    }
    let mut local = scan(root)?;
    let mut remote: BTreeMap<String, Entry> = client
        .call(&GetManifest {})?
        .entries
        .into_iter()
        .map(|e| {
            (
                e.path,
                Entry {
                    sha256: e.sha256,
                    version: e.version,
                    id: e.id,
                },
            )
        })
        .collect();

    let mut sync = Sync {
        client,
        root,
        state,
        report: Report::default(),
    };

    // Two local files with one id: one of them is a copy. Keep the one
    // sync already knows and refuse the other, so nothing is overwritten.
    let mut by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, file) in &local {
        if let Some(id) = &file.id {
            by_id.entry(id.clone()).or_default().push(path.clone());
        }
    }
    let mut skip: BTreeSet<String> = BTreeSet::new();
    for (id, mut holders) in by_id {
        if holders.len() < 2 {
            continue;
        }
        holders.sort_by_key(|p| !sync.state.files.contains_key(p));
        let keeper = holders.remove(0);
        for copy in holders {
            sync.report.failed.push((
                copy.clone(),
                format!("has the same id as `{keeper}` (`{id}`). If it is a copy, delete its `id` line and sync again"),
            ));
            skip.insert(copy);
        }
    }
    for path in &skip {
        local.remove(path);
    }

    for (from, to) in moves(&sync.state, &local, &remote) {
        if let Err(e) = sync.relocate(&from, &to, &mut remote) {
            sync.report.failed.push((to.clone(), format!("{e:#}")));
            skip.insert(from);
            skip.insert(to);
        }
    }

    let mut paths: BTreeSet<String> = local.keys().cloned().collect();
    paths.extend(remote.keys().cloned());
    paths.extend(sync.state.files.keys().cloned());
    let mut paths: Vec<String> = paths.into_iter().filter(|p| !skip.contains(p)).collect();
    paths.sort_by_key(|p| order(p));

    for path in &paths {
        let here = local.get(path).map(|l| &l.sha256);
        if let Err(e) = sync.one(path, here, remote.get(path), prefer) {
            sync.report.failed.push((path.clone(), format!("{e:#}")));
        }
    }
    sync.state.save(root)?;
    Ok(sync.report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sha: &str, id: Option<&str>) -> Entry {
        Entry {
            sha256: sha.into(),
            version: 1,
            id: id.map(str::to_string),
        }
    }

    fn local(sha: &str, id: Option<&str>) -> Local {
        Local {
            sha256: sha.into(),
            id: id.map(str::to_string),
        }
    }

    #[test]
    fn a_file_with_the_same_id_at_a_new_path_is_a_move() {
        let mut state = State::default();
        state
            .files
            .insert("blog/a.blog.md".into(), entry("s1", Some("abc123")));
        state
            .files
            .insert("blog/hero.png".into(), entry("p1", None));
        let remote = state.files.clone();
        let mut here = BTreeMap::new();
        // Moved and edited: the id still says which file it is.
        here.insert(
            "site/blog/a.blog.md".to_string(),
            local("s2", Some("abc123")),
        );
        // An asset is known by its bytes.
        here.insert("site/blog/hero.png".to_string(), local("p1", None));
        assert_eq!(
            moves(&state, &here, &remote),
            vec![
                (
                    "blog/a.blog.md".to_string(),
                    "site/blog/a.blog.md".to_string()
                ),
                (
                    "blog/hero.png".to_string(),
                    "site/blog/hero.png".to_string()
                ),
            ]
        );

        // Still at the old path too: that is a copy, not a move.
        here.insert("blog/a.blog.md".to_string(), local("s1", Some("abc123")));
        assert_eq!(moves(&state, &here, &remote).len(), 1);
    }

    #[test]
    fn ignore_patterns() {
        let ignore = Ignore(vec!["drafts".into(), "*.psd".into(), "notes.md".into()]);
        assert!(!ignore.matches("site/blog/y.blog.md"));
        assert!(ignore.matches("drafts/x.blog.md"));
        assert!(ignore.matches("site/art/hero.psd"));
        assert!(ignore.matches("site/notes.md"));
        assert!(!ignore.matches("site/blog/x.blog.md"));
        assert!(glob("a*c", "abc") && glob("*.psd", "x.psd") && !glob("a*c", "abd"));
    }

    #[test]
    fn content_goes_after_what_it_needs() {
        let mut paths = ["site/blog/x.blog.md", "site/blog/hero.png"];
        paths.sort_by_key(|p| order(p));
        assert_eq!(paths, ["site/blog/hero.png", "site/blog/x.blog.md"]);
    }

    #[test]
    fn a_post_names_the_files_that_sync_with_it() {
        let post = "vault/blog/launch/index.blog.md";
        let source = "---\ntitle: Launch\nimage: ./cover.png\n---\n\n![chart](./img/chart.png?w=800)\n\n\
                      [the data](../data.csv) and [a note](../../notes/idea.md) and [site](https://example.com/x.png)\n\n\
                      <img src=\"/shared/logo.svg\"> [next](./next.blog.md) [top](#top)\n";
        let found: Vec<String> = references(post, source).into_iter().collect();
        assert_eq!(
            found,
            [
                "shared/logo.svg",
                "vault/blog/data.csv",
                "vault/blog/launch/cover.png",
                "vault/blog/launch/img/chart.png",
            ]
        );
    }

    #[test]
    fn only_posts_and_what_they_point_at_are_taken() {
        let root = std::env::temp_dir().join(format!("foer-scan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let target = root.join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, text).unwrap();
        };
        write("journal/2027-01-01.md", "private");
        write("journal/secret.png", "private bytes");
        write(
            "blog/a.blog.md",
            "---\ntitle: A\n---\n\n![x](./x.png) ![gone](./gone.png)\n",
        );
        write("blog/x.png", "bytes");
        write("blog/unused.png", "bytes");
        let found: Vec<String> = scan(&root).unwrap().into_keys().collect();
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, ["blog/a.blog.md", "blog/x.png"]);
    }

    #[test]
    fn server_paths_cannot_leave_the_folder() {
        let root = Path::new("/tmp/x");
        assert!(local_path(root, "site/blog/a.blog.md").is_ok());
        for bad in [
            "../a.md",
            ".git/config",
            "a/.env",
            "node_modules/x.js",
            "a//b.md",
            "",
        ] {
            assert!(local_path(root, bad).is_err(), "{bad}");
        }
    }
}
