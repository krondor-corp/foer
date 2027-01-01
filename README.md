# foer

A blog you write in a folder.

Posts are Markdown files with YAML front matter, and their images sit
beside them. A small Rust server stores them, publishes them and serves
them; a CLI keeps a local folder in sync with it, so you write in the
editor you already use. The folder is where the work happens, for you and
for an agent: both edit files, then sync and publish.

## What it does

- **Posts.** Any file named `<slug>.blog.md`, in any folder. Front matter:
  `title` (required), `slug`, `description`, `date`, `tags`, `author`,
  `image`, and `extra:` for anything of your own. A key foer does not know
  is refused when the file is written, so a typo is found then.
- **Publishing.** `publish` freezes the current version as the public one.
  Later edits stay private until the next publish. `schedule` publishes at
  a time, `unpublish` takes a post down.
- **Assets.** Images and fonts live beside the posts and are referred to by
  relative path: `![chart](./chart.png)`. On publish each becomes a
  permanent URL built from the hash of its bytes (`/a/<hash>/<name>`), so a
  published post keeps its images whatever happens to the files later.
  `?w=`, `?h=` and `?fm=webp|png|jpg` resize and convert. No video, audio or
  PDF; 25 MiB at most.
- **Sync.** `foer sync` is a three-way merge by whole file. A file changed
  on both sides is a conflict: yours is kept, the server's copy is written
  beside it as `<name>.remote`. A moved file is moved, not deleted and
  recreated: each post carries an `id` the server writes into its front
  matter.
- **Only posts leave the folder.** The folder can be a vault of notes. Sync
  takes `*.blog.md` files and the files they point at (images in the body,
  `image:` in front matter), and nothing else. Other Markdown and text
  files are never uploaded, even when a post links to them. An image no
  post points at any more is removed from the server.
- **A public blog.** `/blog`, `/blog/<slug>`, `/blog/feed.xml`, and a JSON
  API for sites that render posts themselves:
  `GET /api/v1/blog/posts?key=<publishable key>&prefix=<folder>&tag=<tag>`
  and `GET /api/v1/blog/posts/<slug>?key=...`. A slug a post used to have
  still finds it, with `redirected_from` in the answer.
- **Search** over posts and assets.

Not here yet: email, contacts, landing pages, social posts, analytics.

## Run it

Needs Rust and podman (or `CONTAINER=docker`).

```bash
make dev     # everything: Postgres, S3, the server on :45050, and a folder of example posts
make clean   # back to nothing: the containers, their data and the folder
```

`make dev` copies `examples/blog` to `.dev/blog`, syncs it, publishes the
posts under `blog/` and keeps watching the folder. Open
http://localhost:45050/blog, then edit a post in `.dev/blog`: it syncs as
you save, and goes live when you publish it.

```bash
target/debug/foer --dir .dev/blog publish drafts/not-yet.blog.md
```

The dev API key is `foer_sk_dev_local_only`. For a folder of your own:

```bash
cargo install --path crates/cli   # or the released binary: see "Install" below
foer auth login --url http://localhost:45050 --key foer_sk_dev_local_only
foer init
foer sync
foer publish blog/hello-world.blog.md
```

`foer auth login` is once per machine: the server and key are kept in
`~/.config/foer/config.toml` (or `$FOER_HOME`), and every folder on the
machine syncs with that server. A folder holds no key. A debug build keeps
its login apart, in `~/.config/foer/debug`, so the one `make dev` makes for
the local server never replaces a real one.

`foer watch` syncs as you save. `foer methods` lists every procedure the
server has and `foer call <method> '<json>'` calls one.

## Install

The CLI, from the latest release, into `~/.local/bin`:

```bash
curl -fsSL https://raw.githubusercontent.com/krondor-corp/foer/main/install.sh | sh
```

`foer update` replaces it with the newest release, and `foer update
--check` only says whether there is one.

The server is the image `ghcr.io/krondor-corp/foer-app` (`latest` follows
`main`, `sha-<commit>` and release versions are pinned). It needs Postgres
and somewhere to keep assets: see "Configuration". With no
`BOOTSTRAP_API_KEY`, its first start makes an admin key and logs it once.

## Releases

One train, run by [release-plz](https://release-plz.dev) (`release-plz.toml`,
`.github/workflows/release-plz.yml`). Commits are
[conventional](https://www.conventionalcommits.org/) (`feat:`, `fix:`,
`feat!:` ...), and they decide the version.

```
merge to main ──► release-plz refreshes the standing release PR
                  (version bump + changelog, nothing released)

merge that PR ──► release-plz tags foer-v<version>
                        │
                        ├─► release-cli.yml   CLI binaries + GitHub Release
                        └─► images.yml        ghcr.io/krondor-corp/foer-app:<version>
```

`foer-cli` and `foer-api` share a version. `foer-app` is never versioned:
its image is published as `latest` and `sha-<commit>` on every push to
`main`. The workflows need a `RELEASE_PAT` repository secret: a tag pushed
with the default token starts no other workflow.

## For agents

An agent works in the folder, like you do: it reads and edits posts with
its own file tools. `foer mcp` is an MCP server over stdio that gives it
the rest: `sync`, `status`, `list_posts`, `publish`, `schedule`,
`unpublish`, `render` and `search`. Run it in the workspace folder:

```json
{ "mcpServers": { "foer": { "command": "foer", "args": ["mcp", "--dir", "/path/to/folder"] } } }
```

In this repository `.mcp.json` already does that for the dev folder: a
Claude Code session started here gets `foer-dev`, the checkout's own build
on `.dev/blog`, once `make dev` is running.

An agent with a shell can run the `foer` commands instead. There is no
remote MCP endpoint.

The server's own API is JSON-RPC 2.0 at `POST /rpc` with
`Authorization: Bearer <api key>`; it is what the CLI talks to.
`rpc.discover` lists the methods with their schemas. A key with no scopes
is read-only, `write` may edit and publish, `admin` may manage keys and
settings.

## Configuration

Read from the environment (see `bin/config` for the dev values):

| Variable | Meaning |
|---|---|
| `DATABASE_URL` | Postgres. Required. Migrations run at startup. |
| `STORAGE_URL` | `s3://bucket`, `file:///abs/dir` or `memory://` |
| `S3_ENDPOINT`, `S3_REGION`, `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY` | For `s3://` |
| `LISTEN_ADDRESS` | Default `127.0.0.1:45050` |
| `PUBLIC_URL` | Where the blog and assets are reachable from outside |
| `BOOTSTRAP_API_KEY` | If set, an admin key with this value exists after startup. Unset, the first start creates one and logs it once. |
| `ROLE` | `all` (default), `server` or `worker` |
| `DEFAULT_WORKSPACE` | Slug of the workspace that serves hosts no workspace claims |

## Tests

```bash
make services
make check   # fmt, clippy, unit tests, and story tests against the dev database
```
