//! Turning the paths an author writes into the URLs readers get.
//!
//! A post says `![](./assets/1.png)`; an email says `asset("./hero.png")`.
//! Those are paths in the workspace, relative to the file. Just before
//! HTML leaves foer (a post is published, an email is frozen for sending,
//! a render is returned) each one that names an asset becomes that
//! asset's permanent URL, built from the hash of its bytes:
//! `/a/<hash>/<name>`. The same bytes give the same URL wherever the file
//! sits, and replacing the file later does not change what was sent.
//!
//! What gets rewritten, in `src`, `href` and `poster` attributes:
//!   - `foer-asset:/<path>`: what `asset()` from the `foer` module emits.
//!     It must name an asset.
//!   - `./x.png`, `../x.png`: relative on purpose. In `src` it must name
//!     an asset; in `href` it is rewritten when it does and left when not.
//!   - `x/y.png`, `/x/y.png`: rewritten when it names an asset. Otherwise
//!     it is left alone: it may be a path on the reader's site.
//!   - anything with a scheme, `//host`, `#frag`, `{{merge tags}}`: left.

use std::collections::HashMap;

/// Marks a URL made by `asset()` in the `foer` module.
pub const MARKER: &str = "foer-asset:";

/// Assets by workspace path: the hash of their bytes.
pub type Assets = HashMap<String, String>;

/// The permanent URL of bytes, named `name`.
pub fn hash_url(public_url: &str, sha256: &str, name: &str) -> String {
    let short = sha256.get(..HASH_LEN).unwrap_or(sha256);
    format!("{public_url}/a/{short}/{name}")
}

/// How much of the hash goes in a URL: 64 bits, as hex.
pub const HASH_LEN: usize = 16;

/// `base` joined with `relative`, with `.` and `..` worked out. `None`
/// when the path climbs out of the workspace.
pub fn join(base_dir: &str, relative: &str) -> Option<String> {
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

fn has_scheme(value: &str) -> bool {
    let Some((scheme, _)) = value.split_once(':') else {
        return false;
    };
    !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
}

enum Outcome {
    Url(String),
    Leave,
    Missing(String),
}

fn resolve_one(
    value: &str,
    attribute: &str,
    base_dir: &str,
    public_url: &str,
    assets: &Assets,
) -> Outcome {
    let (must, target) = if let Some(rest) = value.strip_prefix(MARKER) {
        (true, rest)
    } else if value.is_empty()
        || value.starts_with("//")
        || value.starts_with('#')
        || value.starts_with('?')
        || value.starts_with("{{")
        || has_scheme(value)
    {
        return Outcome::Leave;
    } else {
        let explicit = value.starts_with("./") || value.starts_with("../");
        (explicit && attribute != "href", value)
    };
    let cut = target.find(['?', '#']).unwrap_or(target.len());
    let (path, tail) = target.split_at(cut);
    let found = join(base_dir, path).and_then(|full| {
        assets.get(&full).map(|sha| {
            let name = full.rsplit('/').next().unwrap_or(&full).to_string();
            hash_url(public_url, sha, &name)
        })
    });
    match found {
        Some(url) => Outcome::Url(format!("{url}{tail}")),
        None if must => Outcome::Missing(path.to_string()),
        None => Outcome::Leave,
    }
}

/// Rewrites asset references in `html`. `file_path` is the file the HTML
/// was rendered from: relative paths start at its folder. `Err` lists the
/// references that had to name an asset and do not.
pub fn resolve(
    html: &str,
    file_path: &str,
    public_url: &str,
    assets: &Assets,
) -> Result<String, Vec<String>> {
    let base_dir = foer_api::paths::parent(file_path);
    let mut out = String::with_capacity(html.len() + 256);
    let mut missing = Vec::new();
    let mut rest = html;
    'scan: loop {
        // The next ` src="`, ` href="` or ` poster="`, whichever is first.
        let mut next: Option<(usize, &str, char)> = None;
        for attribute in ["src", "href", "poster"] {
            for quote in ['"', '\''] {
                let needle = format!("{attribute}={quote}");
                let mut from = 0;
                while let Some(found) = rest[from..].find(&needle) {
                    let at = from + found;
                    // A whole attribute name: `data-src=` is not `src=`.
                    let boundary = rest[..at]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_whitespace());
                    if boundary {
                        if next.is_none_or(|(best, _, _)| at < best) {
                            next = Some((at, attribute, quote));
                        }
                        break;
                    }
                    from = at + needle.len();
                }
            }
        }
        let Some((at, attribute, quote)) = next else {
            out.push_str(rest);
            break 'scan;
        };
        let value_start = at + attribute.len() + 2;
        let Some(length) = rest[value_start..].find(quote) else {
            out.push_str(rest);
            break 'scan;
        };
        let value = &rest[value_start..value_start + length];
        out.push_str(&rest[..value_start]);
        match resolve_one(value, attribute, base_dir, public_url, assets) {
            Outcome::Url(url) => out.push_str(&url),
            Outcome::Leave => out.push_str(value),
            Outcome::Missing(path) => {
                missing.push(path);
                out.push_str(value);
            }
        }
        rest = &rest[value_start + length..];
    }
    if missing.is_empty() {
        Ok(out)
    } else {
        missing.sort();
        missing.dedup();
        Err(missing)
    }
}

/// Swaps `foer-asset:` markers in plain text (an email's text part) for
/// URLs. A marker that names no asset is left: the HTML part, checked by
/// [`resolve`], has already refused it.
pub fn resolve_text(text: &str, public_url: &str, assets: &Assets) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(MARKER) {
        out.push_str(&rest[..at]);
        let after = &rest[at..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\'' | '>'))
            .unwrap_or(after.len());
        let value = &after[..end];
        match resolve_one(value, "src", "", public_url, assets) {
            Outcome::Url(url) => out.push_str(&url),
            _ => out.push_str(value),
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// One path from front matter (`image:`, `media:`), as a URL. A full URL
/// passes through; a workspace path must name an asset.
pub fn resolve_path(
    value: &str,
    file_path: &str,
    public_url: &str,
    assets: &Assets,
) -> Result<String, String> {
    if has_scheme(value) || value.starts_with("//") {
        return Ok(value.to_string());
    }
    let base_dir = foer_api::paths::parent(file_path);
    join(base_dir, value)
        .and_then(|full| {
            assets.get(&full).map(|sha| {
                let name = full.rsplit('/').next().unwrap_or(&full).to_string();
                hash_url(public_url, sha, &name)
            })
        })
        .ok_or_else(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "3f9c2e0011223344556677889900aabbccddeeff00112233445566778899aabb";

    fn assets() -> Assets {
        [
            ("site/blog/launch/assets/1.png", SHA),
            ("shared/logo.svg", SHA),
        ]
        .into_iter()
        .map(|(path, sha)| (path.to_string(), sha.to_string()))
        .collect()
    }

    fn run(html: &str) -> Result<String, Vec<String>> {
        resolve(
            html,
            "site/blog/launch/index.blog.md",
            "https://f.example",
            &assets(),
        )
    }

    #[test]
    fn relative_paths_become_hash_urls() {
        assert_eq!(
            run(r#"<img src="./assets/1.png" alt="" />"#).unwrap(),
            r#"<img src="https://f.example/a/3f9c2e0011223344/1.png" alt="" />"#
        );
        // Bare and root paths too, with a query kept.
        assert_eq!(
            run(r#"<img src="assets/1.png?w=800"><img src='/shared/logo.svg'>"#).unwrap(),
            r#"<img src="https://f.example/a/3f9c2e0011223344/1.png?w=800"><img src='https://f.example/a/3f9c2e0011223344/logo.svg'>"#
        );
        // Up and over.
        assert_eq!(
            run(r#"<a href="../../../shared/logo.svg">logo</a>"#).unwrap(),
            r#"<a href="https://f.example/a/3f9c2e0011223344/logo.svg">logo</a>"#
        );
    }

    #[test]
    fn what_is_not_an_asset_is_left_alone() {
        for html in [
            r#"<a href="https://example.com/x.png">x</a>"#,
            r#"<a href="/blog/other-post">x</a>"#,
            r##"<a href="#top">x</a>"##,
            r#"<a href="{{unsubscribe_url}}">x</a>"#,
            r#"<a href="mailto:a@example.com">x</a>"#,
            r#"<a href="./sibling-page">x</a>"#,
            r#"<img src="/images/on-the-site.png">"#,
            r#"<img data-src="./assets/1.png">"#,
        ] {
            assert_eq!(run(html).unwrap(), html);
        }
    }

    #[test]
    fn a_missing_asset_is_an_error_where_one_was_meant() {
        assert_eq!(
            run(r#"<img src="./assets/nope.png">"#).unwrap_err(),
            vec!["./assets/nope.png".to_string()]
        );
        assert_eq!(
            run(r#"<a href="foer-asset:/shared/nope.pdf">x</a>"#).unwrap_err(),
            vec!["/shared/nope.pdf".to_string()]
        );
        assert_eq!(
            run(r#"<img src="foer-asset:/shared/logo.svg?w=40">"#).unwrap(),
            r#"<img src="https://f.example/a/3f9c2e0011223344/logo.svg?w=40">"#
        );
        // Out of the workspace.
        assert!(run(r#"<img src="../../../../etc/passwd">"#).is_err());
    }

    #[test]
    fn markers_in_plain_text() {
        assert_eq!(
            resolve_text(
                "See foer-asset:/shared/logo.svg now",
                "https://f.example",
                &assets()
            ),
            "See https://f.example/a/3f9c2e0011223344/logo.svg now"
        );
    }

    #[test]
    fn front_matter_paths() {
        let a = assets();
        let file = "site/blog/launch/index.blog.md";
        assert_eq!(
            resolve_path("./assets/1.png", file, "https://f.example", &a).unwrap(),
            "https://f.example/a/3f9c2e0011223344/1.png"
        );
        assert_eq!(
            resolve_path("https://cdn.example/x.png", file, "", &a).unwrap(),
            "https://cdn.example/x.png"
        );
        assert!(resolve_path("./nope.png", file, "", &a).is_err());
    }
}
