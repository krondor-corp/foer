//! `foer update`: replace this binary with the newest release.
//!
//! Looks up the repo's newest `foer-v*` release, compares it with the
//! running version, downloads this platform's binary
//! (`foer-<os>-<arch>-<version>`, as `.github/workflows/release-cli.yml`
//! uploads it), checks it against the release's `checksums.txt`, and
//! renames it over the current executable.

use std::fs;

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

const REPO: &str = "krondor-corp/foer";
const TAG_PREFIX: &str = "foer-v";
const CHECKSUMS: &str = "checksums.txt";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// `0.2.1` as numbers, so 0.10.0 is newer than 0.9.0.
fn semver(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.split('.').map(|p| p.parse::<u64>().ok());
    let found = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(found)
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (semver(latest), semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => latest != current,
    }
}

/// The release asset for the machine this binary was built for.
fn asset_name(version: &str) -> Result<String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        other => bail!("no released binary for {other}"),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => bail!("no released binary for {other}"),
    };
    Ok(format!("foer-{os}-{arch}-{version}"))
}

fn http() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .user_agent(concat!("foer-cli/", env!("CARGO_PKG_VERSION")))
        .build()?)
}

fn latest_release(http: &reqwest::blocking::Client) -> Result<Option<Release>> {
    let mut request = http.get(format!(
        "https://api.github.com/repos/{REPO}/releases?per_page=20"
    ));
    // For when GitHub's limit on anonymous calls is used up.
    if let Ok(token) = std::env::var("GITHUB_TOKEN").or_else(|_| std::env::var("GH_TOKEN")) {
        request = request.bearer_auth(token);
    }
    let releases: Vec<Release> = request
        .send()
        .context("could not reach GitHub")?
        .error_for_status()
        .context("GitHub refused the release lookup")?
        .json()?;
    Ok(releases
        .into_iter()
        .filter(|r| r.tag_name.starts_with(TAG_PREFIX))
        .max_by_key(|r| semver(r.tag_name.trim_start_matches(TAG_PREFIX))))
}

fn download(http: &reqwest::blocking::Client, asset: &Asset) -> Result<Vec<u8>> {
    Ok(http
        .get(&asset.browser_download_url)
        .send()
        .and_then(|r| r.error_for_status())
        .with_context(|| format!("could not download {}", asset.name))?
        .bytes()?
        .to_vec())
}

/// The hash `checksums.txt` gives for a file: lines of `<sha256>  <path>`.
fn listed_hash(checksums: &str, name: &str) -> Option<String> {
    checksums.lines().find_map(|line| {
        let (hash, path) = line.split_once(char::is_whitespace)?;
        (path.trim().rsplit('/').next() == Some(name)).then(|| hash.to_string())
    })
}

pub fn run(check: bool) -> Result<String> {
    let current = env!("CARGO_PKG_VERSION");
    let http = http()?;
    let Some(release) = latest_release(&http)? else {
        return Ok(format!("foer {current}: no release found\n"));
    };
    let latest = release.tag_name.trim_start_matches(TAG_PREFIX).to_string();
    if !is_newer(&latest, current) {
        return Ok(format!("foer {current} is the newest\n"));
    }
    if check {
        return Ok(format!(
            "foer {latest} is out (this is {current}): run `foer update`\n"
        ));
    }

    let wanted = asset_name(&latest)?;
    let find = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == name)
            .ok_or_else(|| anyhow!("release {latest} has no `{name}`"))
    };
    let bytes = download(&http, find(&wanted)?)?;
    let checksums = String::from_utf8(download(&http, find(CHECKSUMS)?)?)?;
    let expected = listed_hash(&checksums, &wanted)
        .ok_or_else(|| anyhow!("`{CHECKSUMS}` does not list `{wanted}`"))?;
    if hex::encode(Sha256::digest(&bytes)) != expected {
        bail!("`{wanted}` does not match its checksum: nothing was changed");
    }

    // Written beside the binary, so the rename stays on one file system
    // and is atomic. Renaming over a running executable is fine on unix:
    // this process keeps the old file until it exits.
    let exe = std::env::current_exe()?;
    let staging = exe.with_extension("update");
    fs::write(&staging, &bytes)
        .with_context(|| format!("could not write beside {}", exe.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o755))?;
    }
    if let Err(e) = fs::rename(&staging, &exe) {
        let _ = fs::remove_file(&staging);
        return Err(e).with_context(|| format!("could not replace {}", exe.display()));
    }
    Ok(format!(
        "updated foer {current} to {latest} at {}\n",
        exe.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(is_newer("0.2.1", "0.2.0"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
    }

    #[test]
    fn a_checksum_is_found_by_file_name() {
        let checksums = "aaa  ./foer-linux-x64/foer-linux-x64-0.2.1\nbbb  ./foer-darwin-arm64/foer-darwin-arm64-0.2.1\n";
        assert_eq!(
            listed_hash(checksums, "foer-darwin-arm64-0.2.1").as_deref(),
            Some("bbb")
        );
        assert_eq!(listed_hash(checksums, "foer-darwin-x64-0.2.1"), None);
    }
}
