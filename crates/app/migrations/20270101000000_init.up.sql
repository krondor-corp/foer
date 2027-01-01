-- foer's schema. Every table is scoped by workspace_id, user data is never
-- deleted (archived_at), and ids are UUIDs.

CREATE EXTENSION IF NOT EXISTS pg_trgm;

-- ── Workspaces and keys ────────────────────────────────────────────────

CREATE TABLE workspace (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    slug            text NOT NULL UNIQUE,
    name            text NOT NULL,
    -- Sent by sites that read the public blog API. Not a secret.
    publishable_key text NOT NULL UNIQUE,
    -- Hostnames that serve this workspace's site.
    domains         text[] NOT NULL DEFAULT '{}',
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE api_key (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL REFERENCES workspace(id),
    name         text NOT NULL,
    prefix       text NOT NULL,
    -- sha256 of the key; the key itself is shown once and never stored.
    hash         text NOT NULL UNIQUE,
    scopes       text[] NOT NULL DEFAULT '{}',
    last_used_at timestamptz,
    created_at   timestamptz NOT NULL DEFAULT now(),
    archived_at  timestamptz
);

-- ── Files: posts and the plain text kept beside them ───────────────────

CREATE TABLE file (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id      uuid NOT NULL REFERENCES workspace(id),
    path              text NOT NULL,
    kind              text NOT NULL,
    source            text NOT NULL,
    sha256            text NOT NULL,
    version           integer NOT NULL DEFAULT 1,
    -- The id written in the file itself (`id:` in front matter). It is what
    -- makes a move a move: the same id at a new path is the same file.
    content_id        text,
    -- Derived from source on every write.
    meta              jsonb NOT NULL DEFAULT '{}',
    title             text,
    slug              text,
    rendered_html     text,
    rendered_text     text,
    -- Publishing. The published_* columns are a frozen copy: edits after
    -- publishing do not reach the public site until the next publish.
    status            text NOT NULL DEFAULT 'draft',
    scheduled_for     timestamptz,
    published_at      timestamptz,
    published_version integer,
    published_html    text,
    published_meta    jsonb,
    published_title   text,
    -- Why a scheduled publish did not happen.
    publish_result    jsonb,
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now(),
    archived_at       timestamptz
);
CREATE UNIQUE INDEX file_live_path ON file (workspace_id, path) WHERE archived_at IS NULL;
CREATE UNIQUE INDEX file_live_content_id ON file (workspace_id, content_id)
    WHERE archived_at IS NULL AND content_id IS NOT NULL;
-- What the public site reads: files with a published copy.
CREATE INDEX file_public ON file (workspace_id, kind, slug)
    WHERE archived_at IS NULL AND published_version IS NOT NULL;

-- Slugs a published post used to have. The blog API still finds the post
-- by an old slug, so a site can redirect an old URL.
CREATE TABLE slug_alias (
    workspace_id uuid NOT NULL REFERENCES workspace(id),
    kind         text NOT NULL,
    -- The post's top-level folder: post slugs are unique within it.
    scope        text NOT NULL DEFAULT '',
    slug         text NOT NULL,
    file_id      uuid NOT NULL REFERENCES file(id),
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, kind, scope, slug)
);

-- ── Assets: binary files, bytes in object storage ──────────────────────

CREATE TABLE asset (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL REFERENCES workspace(id),
    path         text NOT NULL,
    content_type text NOT NULL,
    size_bytes   bigint NOT NULL DEFAULT 0,
    sha256       text NOT NULL DEFAULT '',
    width        integer,
    height       integer,
    storage_key  text NOT NULL,
    -- An upload in flight: where its bytes are going and what they claim
    -- to be. The asset keeps serving storage_key until the upload is
    -- confirmed, so replacing an asset never breaks its URL midway.
    pending_key          text,
    pending_content_type text,
    status       text NOT NULL DEFAULT 'pending',
    version      integer NOT NULL DEFAULT 1,
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    archived_at  timestamptz
);
CREATE UNIQUE INDEX asset_live_path ON asset (workspace_id, path) WHERE archived_at IS NULL;

-- Every distinct run of bytes the workspace has stored, by hash. An asset
-- row is a path that points at one. Blobs are kept when an asset is
-- replaced or removed, so `/a/<hash>/<name>` URLs in published posts
-- never break.
CREATE TABLE blob (
    workspace_id uuid NOT NULL REFERENCES workspace(id),
    sha256       text NOT NULL,
    storage_key  text NOT NULL,
    content_type text NOT NULL,
    size_bytes   bigint NOT NULL,
    width        integer,
    height       integer,
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, sha256)
);

-- ── Search ─────────────────────────────────────────────────────────────

-- One row per searchable thing. An index, not user data: rows are replaced
-- on every write and removed when the thing is archived.
CREATE TABLE search_doc (
    workspace_id uuid NOT NULL REFERENCES workspace(id),
    entity_type  text NOT NULL,
    entity_id    uuid NOT NULL,
    -- How to fetch the thing: a path.
    reference    text NOT NULL,
    title        text NOT NULL,
    body         text NOT NULL DEFAULT '',
    tsv          tsvector GENERATED ALWAYS AS (
        setweight(to_tsvector('english', title), 'A') ||
        setweight(to_tsvector('english', left(body, 200000)), 'B')
    ) STORED,
    updated_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (entity_type, entity_id)
);
CREATE INDEX search_doc_tsv ON search_doc USING gin (tsv);
CREATE INDEX search_doc_title_trgm ON search_doc USING gin (title gin_trgm_ops);
CREATE INDEX search_doc_workspace ON search_doc (workspace_id, entity_type);
