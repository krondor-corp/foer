# foer

A blog kept as a folder of files, with asset hosting. The folder is the place of work: people and agents
edit files there, and the `foer` CLI syncs and publishes them through the server's JSON-RPC API. See README.md for what it does.

## Commands

```bash
make dev        # services, server and worker on :45050, and examples/blog copied to .dev/blog, synced, published, watched
make clean      # removes the dev containers, their volumes and .dev: the next `make dev` starts from nothing
make services   # Postgres :45001, S3/RustFS :45002, via podman
make check      # fmt --check, clippy -D warnings, tests (story tests need `make services`)
make test       # tests only
bin/services psql    # psql in the dev database;  bin/services reset  drops it, and .dev with it
```

Dev API key: `foer_sk_dev_local_only`. Port band 45000-45099 (`bin/config`).

`.mcp.json` gives a Claude Code session in this repo the `foer-dev` MCP server: `foer mcp` over stdio on
`.dev/blog`, built from this checkout. It needs `make dev` running. Edit posts as files in `.dev/blog`, and use
its tools (`sync`, `publish`, `render`, ...) to try a change the way an agent would. After changing the CLI,
rebuild (`cargo build -p foer-cli`) and reconnect it with `/mcp`.

## Layout

```
crates/api   wire contract: one input struct per method, `method!(In => Out, "name", Access, "description")`
crates/app   server. Subject modules own models + SQL + rules; `server/` is the only HTTP-aware module
  content/     posts: name suffix → kind (rules in `foer_api::paths`), front matter schema (meta.rs), ids, slug
               aliases, asset references (refs.rs), markdown, publish
  assets.rs    asset paths → blobs by sha256 + image variants     jobs.rs   the one apalis queue and its handlers
  server/procedures/   one `impl Procedure for <Input>` per method, grouped by subject; `registry()` lists them
  server/rpc.rs        the transport over the registry    server/public/  unauthenticated routes
crates/cli   `foer`: auth, init, sync, watch, publish, render, search, call, update, and `mcp` (stdio MCP server, mcp.rs)
  context/     the machine's home (`$FOER_HOME`, else `~/.config/foer`, `debug/` under it for a debug build) and
               the one login kept there; `Context::build()` is what a command that talks to the server gets
```

## Rules

- A new capability is a new procedure: add the method in `crates/api`, implement `Procedure` for it, register it
  in `registry()`. It is then on `/rpc` and `foer call` with a schema. No bespoke endpoints.
- Method descriptions and field doc comments are the API's documentation (`rpc.discover`). Write them for a
  reader who has nothing else.
- One login per machine (`foer auth login`), in the home's `config.toml`. A folder holds no server address or
  key, only `.foer/state.json`, which names the server it was synced with; sync refuses any other.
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
- Commits are conventional (`feat:`, `fix:`, `docs:`, `chore:`, `feat!:` for breaking): release-plz reads them
  to version the CLI. Merging its release PR is the release (README, "Releases"). Never tag by hand.
- Tests read as stories (see `crates/app/tests/flow.rs`): real router, real Postgres, `Jobs::manual()`,
  `Storage::memory()`.
