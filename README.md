# foer

A blog you write in a folder.

Posts are Markdown files with YAML front matter. A small Rust server
stores them, publishes them and serves them; a CLI keeps a local folder in
sync with it, so you write in the editor you already use. Every operation
is also available over JSON-RPC and MCP, so an agent can read and edit a
post one section at a time.

Status: starting. Nothing here runs yet.

## Scope

- Blog posts: write, edit by block, publish, schedule, unpublish
- Two-way sync between a local folder and the server
- A public site, RSS feed and JSON API for the published posts
- Search

Not in scope for now: email, contacts, landing pages, social, analytics.
