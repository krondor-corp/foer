//! What a workspace path is. The server and `foer sync` both have to agree
//! on this, so the rules live here, with the wire shapes.
//!
//! A file's kind comes from the end of its name. Folders mean nothing to
//! foer and nest freely:
//!
//!   `*.blog.md`       a blog post
//!   anything else     an asset, when a post points at it
//!
//! Nothing else is content: a workspace can live inside a folder of notes
//! and only its posts and their images are foer's business.

use crate::files::FileKind;

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn extension(path: &str) -> &str {
    file_name(path).rsplit_once('.').map_or("", |(_, ext)| ext)
}

/// The folder a path sits in, without a trailing slash. Empty at the root.
pub fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// The first folder of a path. Empty for a file at the root. Post slugs
/// are unique within it, which makes it the unit a site loads.
pub fn top_folder(path: &str) -> &str {
    path.split_once('/').map_or("", |(top, _)| top)
}

/// True when the path is content (a `file`); anything else is an `asset`.
pub fn is_content(path: &str) -> bool {
    kind_of(path).is_some()
}

const KIND_SUFFIXES: &[(&str, FileKind)] = &[(".blog.md", FileKind::Post)];

/// What a content file is, from the end of its name. `None` for anything
/// that is not content.
pub fn kind_of(path: &str) -> Option<FileKind> {
    let name = file_name(path);
    KIND_SUFFIXES
        .iter()
        .find(|(suffix, _)| name.len() > suffix.len() && name.ends_with(suffix))
        .map(|(_, kind)| *kind)
}

/// The name without its kind suffix: `launch` for `launch.blog.md`. For a
/// file named `index` it is the folder's name, so a post can be a folder
/// with its images beside it. Empty for an `index` at the root.
pub fn stem(path: &str) -> &str {
    let name = file_name(path);
    let bare = KIND_SUFFIXES
        .iter()
        .find(|(suffix, _)| name.len() > suffix.len() && name.ends_with(suffix))
        .map(|(suffix, _)| &name[..name.len() - suffix.len()])
        .unwrap_or_else(|| name.rsplit_once('.').map_or(name, |(stem, _)| stem));
    if bare == "index" {
        file_name(parent(path))
    } else {
        bare
    }
}

/// True when `id` could be a content id: 6 to 32 lowercase letters and digits.
pub fn is_id(id: &str) -> bool {
    (6..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

fn unquote(value: &str) -> &str {
    let value = value.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|v| v.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

/// The lines of a leading `---` front matter block, fences excluded, and
/// the byte offset just past the opening fence.
fn front_matter(source: &str) -> Option<(&str, usize)> {
    let rest = source.strip_prefix("---")?;
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    let start = source.len() - rest.len();
    let mut pos = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some((&rest[..pos], start));
        }
        pos += line.len();
    }
    None
}

/// The `id` a post carries: `id: abc123` in its front matter.
pub fn find_id(path: &str, source: &str) -> Option<String> {
    kind_of(path)?;
    let (block, _) = front_matter(source)?;
    let id = block.lines().find_map(|line| {
        line.strip_prefix("id:")
            .map(|value| unquote(value).to_string())
    })?;
    (!id.is_empty()).then_some(id)
}

/// `source` with `id` written into its front matter, where `find_id` will
/// read it back. A file with no front matter gets one.
pub fn insert_id(source: &str, id: &str) -> String {
    match front_matter(source) {
        Some((_, start)) => format!("{}id: {id}\n{}", &source[..start], &source[start..]),
        None => format!("---\nid: {id}\n---\n\n{source}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_decides_the_kind_wherever_the_file_sits() {
        assert_eq!(
            kind_of("krondor-org/blog/hello.blog.md"),
            Some(FileKind::Post)
        );
        assert_eq!(kind_of("hello.blog.md"), Some(FileKind::Post));
        assert_eq!(kind_of("blog/notes.md"), None);
        assert_eq!(kind_of("blog/photo.png"), None);
        // A bare suffix names nothing.
        assert_eq!(kind_of("blog/.blog.md"), None);
        assert!(is_content("a/x.blog.md") && !is_content("a/notes.md"));
    }

    #[test]
    fn stems_and_folders() {
        assert_eq!(stem("blog/launch.blog.md"), "launch");
        assert_eq!(stem("blog/more-in-depth/index.blog.md"), "more-in-depth");
        assert_eq!(stem("index.blog.md"), "");
        assert_eq!(stem("notes/todo.md"), "todo");
        assert_eq!(top_folder("krondor-org/blog/x.blog.md"), "krondor-org");
        assert_eq!(top_folder("x.blog.md"), "");
        assert_eq!(parent("a/b/c.md"), "a/b");
    }

    #[test]
    fn ids_in_front_matter() {
        let path = "blog/x.blog.md";
        assert_eq!(find_id(path, "---\ntitle: X\n---\n\nBody"), None);
        assert_eq!(find_id(path, "No front matter"), None);
        let with = insert_id("---\ntitle: X\n---\n\nBody", "abc123def4");
        assert_eq!(with, "---\nid: abc123def4\ntitle: X\n---\n\nBody");
        assert_eq!(find_id(path, &with).as_deref(), Some("abc123def4"));
        let made = insert_id("# Hi\n", "abc123def4");
        assert_eq!(made, "---\nid: abc123def4\n---\n\n# Hi\n");
        assert_eq!(find_id(path, &made).as_deref(), Some("abc123def4"));
        assert_eq!(
            find_id(path, "---\nid: \"q1w2e3r4\"\n---\n").as_deref(),
            Some("q1w2e3r4")
        );
        // Only content carries an id.
        assert_eq!(find_id("blog/notes.md", "---\nid: abc123def4\n---\n"), None);
        assert!(is_id("abc123def4") && !is_id("ABC") && !is_id("a-b-c-d-e"));
    }
}
