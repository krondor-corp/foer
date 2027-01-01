//! Markdown: front matter in, HTML out. Posts are rendered here, in
//! process, on every write.

use std::ops::Range;

use pulldown_cmark::{html, Options, Parser};
use serde_json::{Map, Value};

/// Markdown extensions foer turns on.
fn markdown_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_TASKLISTS
}

/// The byte range of a leading `---` front matter block, fences included.
fn front_matter_range(source: &str) -> Option<Range<usize>> {
    let rest = source.strip_prefix("---")?;
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    let offset = source.len() - rest.len();
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some(0..offset + pos + line.trim_end_matches(['\n', '\r']).len());
        }
        pos += line.len();
    }
    None
}

pub struct Parsed {
    /// Front matter as JSON. Empty when the file has none.
    pub meta: Map<String, Value>,
    /// Set when the front matter is not valid YAML or not a mapping.
    pub meta_error: Option<String>,
    /// The Markdown below the front matter.
    pub body: String,
}

pub fn parse(source: &str) -> Parsed {
    let Some(range) = front_matter_range(source) else {
        return Parsed {
            meta: Map::new(),
            meta_error: None,
            body: source.to_string(),
        };
    };
    let block = &source[range.clone()];
    // Drop the opening and closing `---` lines.
    let yaml = block
        .split_once('\n')
        .map(|(_, rest)| rest)
        .and_then(|rest| rest.rsplit_once("---").map(|(yaml, _)| yaml))
        .unwrap_or("");
    let body = source[range.end..]
        .trim_start_matches(['\n', '\r'])
        .to_string();
    match serde_yaml::from_str::<Value>(yaml) {
        Ok(Value::Object(meta)) => Parsed {
            meta,
            meta_error: None,
            body,
        },
        Ok(Value::Null) => Parsed {
            meta: Map::new(),
            meta_error: None,
            body,
        },
        Ok(_) => Parsed {
            meta: Map::new(),
            meta_error: Some("front matter must be a YAML mapping of keys to values".into()),
            body,
        },
        Err(e) => Parsed {
            meta: Map::new(),
            meta_error: Some(format!("front matter is not valid YAML: {e}")),
            body,
        },
    }
}

/// Markdown to an HTML fragment. Raw HTML passes through: authors hold a
/// write key and are trusted with their own site.
pub fn to_html(body: &str) -> String {
    let mut out = String::with_capacity(body.len() * 3 / 2);
    html::push_html(&mut out, Parser::new_ext(body, markdown_options()));
    out
}

/// Markdown to plain text, for search and social posts: the visible words,
/// one block per line.
pub fn to_text(body: &str) -> String {
    use pulldown_cmark::{Event, TagEnd};
    let mut out = String::new();
    for event in Parser::new_ext(body, markdown_options()) {
        match event {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock,
            ) => out.push('\n'),
            _ => {}
        }
    }
    out.trim().to_string()
}

pub fn str_field<'a>(meta: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    meta.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_is_parsed_and_stripped() {
        let p = parse("---\ntitle: Hello\ntags: [a, b]\n---\n\n# Hi\n");
        assert_eq!(str_field(&p.meta, "title"), Some("Hello"));
        assert_eq!(p.meta["tags"], serde_json::json!(["a", "b"]));
        assert_eq!(p.body, "# Hi\n");
        assert!(to_html(&p.body).contains("<h1>Hi</h1>"));
    }

    #[test]
    fn bad_front_matter_is_reported_not_fatal() {
        let p = parse("---\ntitle: [unclosed\n---\nBody");
        assert!(p.meta_error.is_some());
        assert_eq!(p.body, "Body");
        let p = parse("No front matter\n---\nstill body");
        assert!(p.meta.is_empty() && p.meta_error.is_none());
        assert!(p.body.starts_with("No front matter"));
    }

    #[test]
    fn text_keeps_words_and_drops_markup() {
        assert_eq!(
            to_text("# Title\n\nSome *bold* and `code`.\n\n- a\n- b"),
            "Title\nSome bold and code.\na\nb"
        );
    }
}
