//! The plain HTML foer wraps around the blog it serves itself.
//! Deliberately small: a site that wants a design reads posts from the
//! JSON API and renders them itself.

use html_escape::{encode_double_quoted_attribute as attr, encode_text as text};

const STYLE: &str = "body{font:16px/1.6 system-ui,-apple-system,sans-serif;color:#1a1a1a;background:#fff;margin:0}\
main{max-width:42rem;margin:0 auto;padding:3rem 1.25rem}\
h1,h2,h3{line-height:1.25}a{color:inherit}img{max-width:100%;height:auto}\
pre{background:#f5f5f4;padding:1rem;overflow:auto;border-radius:6px}code{font-size:.9em}\
blockquote{margin:0;padding-left:1rem;border-left:3px solid #d6d3d1;color:#57534e}\
.meta{color:#78716c;font-size:.9rem}.posts{list-style:none;padding:0}.posts li{margin:0 0 1.5rem}\
@media(prefers-color-scheme:dark){body{background:#1c1917;color:#e7e5e4}pre{background:#292524}.meta{color:#a8a29e}}";

/// A whole HTML document around a fragment.
pub fn document(title: &str, description: Option<&str>, head_extra: &str, body: &str) -> String {
    let description = description
        .map(|d| format!("<meta name=\"description\" content=\"{}\"/>", attr(d)))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"/>\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>\
         <title>{}</title>{description}{head_extra}<style>{STYLE}</style></head>\
         <body><main>{body}</main></body></html>",
        text(title)
    )
}

pub struct PostSummary<'a> {
    pub title: &'a str,
    pub slug: &'a str,
    pub description: Option<&'a str>,
    pub date: String,
}

pub fn blog_index(site: &str, posts: &[PostSummary<'_>]) -> String {
    let mut body = format!("<h1>{}</h1>", text(site));
    if posts.is_empty() {
        body.push_str("<p class=\"meta\">Nothing published yet.</p>");
    }
    body.push_str("<ul class=\"posts\">");
    for post in posts {
        body.push_str(&format!(
            "<li><a href=\"/blog/{}\"><strong>{}</strong></a><div class=\"meta\">{}</div>{}</li>",
            attr(post.slug),
            text(post.title),
            text(&post.date),
            post.description
                .map(|d| format!("<div>{}</div>", text(d)))
                .unwrap_or_default(),
        ));
    }
    body.push_str("</ul>");
    let feed = "<link rel=\"alternate\" type=\"application/rss+xml\" href=\"/blog/feed.xml\"/>";
    document(site, None, feed, &body)
}

pub fn post(title: &str, description: Option<&str>, date: &str, html: &str) -> String {
    let body = format!(
        "<article><p class=\"meta\"><a href=\"/blog\">Blog</a> · {}</p><h1>{}</h1>{html}</article>",
        text(date),
        text(title)
    );
    document(title, description, "", &body)
}

/// A page that says one thing: "Not found".
pub fn message(title: &str, body_html: &str) -> String {
    document(
        title,
        None,
        "<meta name=\"robots\" content=\"noindex\"/>",
        &format!("<h1>{}</h1>{body_html}", text(title)),
    )
}

pub fn rss(site: &str, base: &str, items: &[(String, String, String, String)]) -> String {
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><rss version=\"2.0\"><channel><title>{}</title><link>{}/blog</link><description>{}</description>",
        text(site),
        text(base),
        text(site)
    );
    for (title, slug, date_rfc2822, description) in items {
        out.push_str(&format!(
            "<item><title>{}</title><link>{base}/blog/{slug}</link><guid>{base}/blog/{slug}</guid><pubDate>{date_rfc2822}</pubDate><description>{}</description></item>",
            text(title),
            text(description),
            base = text(base),
            slug = text(slug),
        ));
    }
    out.push_str("</channel></rss>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_escaped() {
        assert!(document("<b>&", None, "", "").contains("<title>&lt;b&gt;&amp;</title>"));
    }
}
