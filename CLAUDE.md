# foer

A blog kept as a folder of files, with asset hosting. The folder is the place of work: people and agents
edit files there, and the `foer` CLI syncs and publishes them through the server's JSON-RPC API. See README.md for what it does.

## Commands

```bash
make services   # Postgres :45001, S3/RustFS :45002, via podman
make dev        # services + server and worker on :45050
make check      # fmt --check, clippy -D warnings, tests (story tests need `make services`)
make test       # tests only
bin/services psql    # psql in the dev database;  bin/services reset  drops it
```

Dev API key: `foer_sk_dev_local_only`. Port band 45000-45099 (`bin/config`).

## Layout

```
crates/api   wire contract: one input struct per method, `method!(In => Out, "name", Access, "description")`
crates/app   server. Subject modules own models + SQL + rules; `server/` is the only HTTP-aware module
  content/     posts: name suffix → kind (rules in `foer_api::paths`), front matter schema (meta.rs), ids, slug
               aliases, asset references (refs.rs), markdown, publish
  assets.rs    asset paths → blobs by sha256 + image variants     jobs.rs   the one apalis queue and its handlers
  server/procedures/   one `impl Procedure for <Input>` per method, grouped by subject; `registry()` lists them
  server/rpc.rs        the transport over the registry    server/public/  unauthenticated routes
crates/cli   `foer`: init, sync, watch, publish, render, search, call, and `mcp` (stdio MCP server, mcp.rs)
```

## Rules

- A new capability is a new procedure: add the method in `crates/api`, implement `Procedure` for it, register it
  in `registry()`. It is then on `/rpc` and `foer call` with a schema. No bespoke endpoints.
- Method descriptions and field doc comments are the API's documentation (`rpc.discover`). Write them for a
  reader who has nothing else.
- MCP is stdio only, in the CLI (`foer mcp`), and has no read or edit tools: an agent edits files in the
  folder. There is no `/mcp` endpoint and no block-level editing on the server.
- `foer sync` takes only `*.blog.md` files and the files they reference (`references()` in the CLI's sync.rs).
  The folder may be a vault of private notes: nothing else may ever be read into a request.
- Access (`Read`/`Write`/`Admin`) is declared on the method and enforced in one place (`Shim::invoke`).
- A file's kind comes from its name (`*.blog.md` is a post), never its folder. The server stores posts and
  assets only; any other text file is refused.
- Front matter is validated per kind in `content/meta.rs`: an unknown key is refused on write. A new key is
  added there and to the method descriptions.
- Asset references stay as paths in source and are resolved to `/a/<hash>/<name>` only at the point of use
  (publish, `render_file`) by `content/refs.rs`. Blobs are never deleted.
- Everything is scoped by `workspace_id`. Soft delete with `archived_at`.
- SQL is runtime-checked `sqlx::query_as` (sqlx 0.9; dynamic strings need `AssertSqlSafe`). Migrations are
  forward-only `.up.sql`. apalis keeps its own tables in the `apalis` schema.
- Search: every searchable entity writes its `search_doc` row in the same transaction as the entity.
- Job handlers re-read state and must be safe to run twice.
- Public routes authorize by Host or publishable key only, and never return workspace data beyond published
  content.
- No `println!`/`dbg!`/`unwrap()` on production paths; errors are `crate::error::Error`.
- Tests read as stories (see `crates/app/tests/flow.rs`): real router, real Postgres, `Jobs::manual()`,
  `Storage::memory()`.
