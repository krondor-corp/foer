//! What a post may say about itself: the keys of its front matter.
//!
//! The check is strict on purpose. A key the kind does not know is refused
//! with the list of keys it does, so `tittle:` is found when it is typed
//! and not when the post goes out untitled. Anything of the author's own
//! goes under `extra:`.

use chrono::{DateTime, NaiveDate, Utc};
use foer_api::files::FileKind;
use serde_json::{Map, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Type {
    Text,
    /// `2026-12-18` or an RFC 3339 time.
    Date,
    TextList,
    /// Any mapping.
    Map,
}

struct Key {
    name: &'static str,
    kind: Type,
}

const fn key(name: &'static str, kind: Type) -> Key {
    Key { name, kind }
}

const POST: &[Key] = &[
    key("id", Type::Text),
    key("title", Type::Text),
    key("slug", Type::Text),
    key("description", Type::Text),
    key("date", Type::Date),
    key("tags", Type::TextList),
    key("author", Type::Text),
    key("image", Type::Text),
    key("extra", Type::Map),
];

fn keys(kind: FileKind) -> Option<&'static [Key]> {
    match kind {
        FileKind::Post => Some(POST),
    }
}

/// Keys a file of this kind cannot be stored without.
fn required(kind: FileKind) -> &'static [&'static str] {
    match kind {
        FileKind::Post => &["title"],
    }
}

fn name_of(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Post => "A blog post",
    }
}

/// A date as authors write it.
pub fn parse_date(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .map(|d| d.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(raw, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(12, 0, 0))
                .map(|d| d.and_utc())
        })
}

fn is_text(value: &Value) -> bool {
    // YAML reads `title: 2026` as a number; that is still a title.
    matches!(value, Value::String(_) | Value::Number(_))
}

fn check(key: &Key, value: &Value) -> Result<(), String> {
    let name = key.name;
    let ok = match key.kind {
        Type::Text => is_text(value),
        Type::Date => value.as_str().is_some_and(|raw| parse_date(raw).is_some()),
        Type::TextList => value
            .as_array()
            .is_some_and(|items| items.iter().all(is_text)),
        Type::Map => value.is_object(),
    };
    if ok {
        return Ok(());
    }
    Err(match key.kind {
        Type::Text => format!("`{name}` must be text"),
        Type::Date => format!("`{name}` must be a date like 2026-12-18"),
        Type::TextList => format!("`{name}` must be a list, like [a, b]"),
        Type::Map => format!("`{name}` must be a mapping of keys to values"),
    })
}

/// Checks a file's metadata against its kind. The error is the sentence
/// to show the author.
pub fn validate(kind: FileKind, meta: &Map<String, Value>) -> Result<(), String> {
    let Some(known) = keys(kind) else {
        return Ok(());
    };
    for (name, value) in meta {
        let Some(key) = known.iter().find(|k| k.name == name) else {
            let allowed: Vec<&str> = known.iter().map(|k| k.name).collect();
            return Err(format!(
                "unknown key `{name}`. {} allows: {}. Put anything else under `extra:`",
                name_of(kind),
                allowed.join(", ")
            ));
        };
        if value.is_null() {
            continue;
        }
        check(key, value)?;
    }
    for name in required(kind) {
        let present = meta
            .get(*name)
            .is_some_and(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()));
        if !present {
            return Err(format!(
                "{} needs a `{name}`",
                name_of(kind).to_ascii_lowercase()
            ));
        }
    }
    Ok(())
}

/// A text value, with numbers read as their digits.
pub fn text(meta: &Map<String, Value>, key: &str) -> Option<String> {
    match meta.get(key)? {
        Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn a_typo_is_named_with_what_is_allowed() {
        let error = validate(FileKind::Post, &map(json!({ "tittle": "Hi" }))).unwrap_err();
        assert!(error.contains("unknown key `tittle`"), "{error}");
        assert!(error.contains("title, slug, description"), "{error}");
        assert!(error.contains("extra"), "{error}");
    }

    #[test]
    fn types_and_required_keys() {
        let post =
            json!({ "title": "Hi", "tags": ["a", "b"], "date": "2026-12-18", "extra": { "x": 1 } });
        assert!(validate(FileKind::Post, &map(post)).is_ok());
        assert!(validate(FileKind::Post, &map(json!({ "title": 2026 }))).is_ok());
        assert!(validate(FileKind::Post, &map(json!({})))
            .unwrap_err()
            .contains("needs a `title`"));
        assert!(
            validate(FileKind::Post, &map(json!({ "title": "x", "tags": "a" })))
                .unwrap_err()
                .contains("`tags` must be a list")
        );
        assert!(validate(
            FileKind::Post,
            &map(json!({ "title": "x", "date": "soon" }))
        )
        .is_err());
    }
}
