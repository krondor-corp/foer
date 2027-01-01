//! End-to-end stories, through the real router and a real Postgres, with
//! jobs run by hand and assets in memory.
//!
//! Needs the dev database: `make services`, then `make test`. Without
//! `DATABASE_URL` in the environment these tests pass without running.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use chrono::{DateTime, Duration, Utc};
use foer_app::config::Config;
use foer_app::jobs::Jobs;
use foer_app::state::AppState;
use foer_app::storage::Storage;
use foer_app::workspace::{ApiKey, Workspace};
use foer_app::{db, server};
use serde_json::{json, Value};
use tower::ServiceExt;

struct World {
    state: AppState,
    key: String,
    publishable_key: String,
}

/// A fresh workspace of its own, so stories do not see each other's data.
async fn world() -> Option<World> {
    let config = Config::from_env().ok()?;
    let pool = db::connect(&config.database_url).await.ok()?;
    db::migrate(&pool).await.expect("migrations apply");
    let state = AppState::assemble(config, pool, Storage::memory(), Jobs::manual());
    let slug = format!("test-{}", uuid::Uuid::new_v4().simple());
    let ws = Workspace::ensure(&state.db, &slug, "Test")
        .await
        .expect("workspace");
    let scopes = ["write".to_string(), "admin".to_string()];
    let (_, key) = ApiKey::create(&state.db, ws.id, "test", &scopes)
        .await
        .expect("key");
    Some(World {
        state,
        key,
        publishable_key: ws.publishable_key,
    })
}

impl World {
    async fn send(&self, request: Request<Body>) -> (StatusCode, String) {
        let response = server::router(self.state.clone())
            .oneshot(request)
            .await
            .expect("router answers");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .expect("body");
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn rpc_as(&self, key: &str, method: &str, params: Value) -> Value {
        let request = Request::post("/rpc")
            .header("authorization", format!("Bearer {key}"))
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
                    .to_string(),
            ))
            .expect("request");
        let (status, body) = self.send(request).await;
        assert_eq!(status, StatusCode::OK, "{method}: {body}");
        serde_json::from_str(&body).expect("json")
    }

    /// Calls a method that is expected to work, and returns its result.
    async fn call(&self, method: &str, params: Value) -> Value {
        let answer = self.rpc_as(&self.key, method, params).await;
        assert!(answer.get("error").is_none(), "{method} failed: {answer}");
        answer["result"].clone()
    }

    /// Runs the jobs that are due at `now`.
    async fn work_at(&self, now: DateTime<Utc>) {
        self.state
            .jobs
            .run_pending(&self.state, now)
            .await
            .expect("jobs run");
    }

    /// Points a host of its own at this workspace and returns it.
    async fn host(&self) -> String {
        let host = format!("{}.example", uuid::Uuid::new_v4().simple());
        self.call("update_workspace", json!({ "domains": [host] }))
            .await;
        host
    }

    /// Calls a method that is expected to be refused, and returns why.
    async fn refused(&self, method: &str, params: Value) -> String {
        let answer = self.rpc_as(&self.key, method, params).await;
        answer["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{method} should have been refused: {answer}"))
            .to_string()
    }

    /// Uploads bytes as the asset at `path`, the way `foer sync` does.
    async fn upload(&self, path: &str, bytes: &'static [u8]) -> Value {
        let request = Request::put(format!("/api/v1/assets/{path}"))
            .header("authorization", format!("Bearer {}", self.key))
            .header("content-type", "image/png")
            .body(Body::from(bytes))
            .expect("request");
        let (status, body) = self.send(request).await;
        assert_eq!(status, StatusCode::OK, "upload {path}: {body}");
        serde_json::from_str(&body).expect("json")
    }

    /// A request to the workspace's own site, by its domain.
    async fn get_from(&self, host: &str, uri: &str) -> (StatusCode, String) {
        let request = Request::get(uri).header("host", host).body(Body::empty());
        self.send(request.expect("request")).await
    }

    async fn get(&self, uri: &str) -> (StatusCode, String) {
        self.send(Request::get(uri).body(Body::empty()).expect("request"))
            .await
    }
}

#[tokio::test]
async fn a_write_based_on_an_old_version_is_refused_not_merged() {
    let Some(w) = world().await else { return };
    let post = "site/blog/launch.blog.md";
    let source = "---\ntitle: Launch\n---\n\n# Launch\n\nOld price.\n";
    let written = w
        .call("write_file", json!({ "path": post, "content": source }))
        .await;
    assert_eq!(written["file"]["version"], 1);

    // The server gave the post an id, and wrote it into the file.
    let stored = w.call("read_file", json!({ "path": post })).await;
    let stored = stored["content"].as_str().unwrap().to_string();
    assert!(stored.starts_with("---\nid: "), "{stored}");
    assert_eq!(
        written["file"]["sha256"],
        w.call("read_file", json!({ "path": post })).await["file"]["sha256"]
    );

    // Someone edits it, from the version they read.
    let edited = stored.replace("Old price.", "New price.");
    let change = w
        .call(
            "write_file",
            json!({ "path": post, "content": edited, "base_version": 1 }),
        )
        .await;
    assert_eq!(change["file"]["version"], 2);
    // Sending the same text again changes nothing.
    let again = w
        .call("write_file", json!({ "path": post, "content": edited }))
        .await;
    assert_eq!(again["changed"], false);

    // Someone else, still on version 1, is told so.
    let stale = w
        .rpc_as(
            &w.key,
            "write_file",
            json!({ "path": post, "content": stored, "base_version": 1 }),
        )
        .await;
    assert_eq!(stale["error"]["code"], -32000);

    // Search finds the post by its new text.
    let found = w.call("search", json!({ "query": "new price" })).await;
    assert_eq!(found["hits"][0]["reference"], post);
}

#[tokio::test]
async fn a_published_post_stays_as_published_until_it_is_published_again() {
    let Some(w) = world().await else { return };
    let post = "site/blog/note.blog.md";
    w.call(
        "write_file",
        json!({ "path": post, "content": "---\ntitle: Note\ntags: [news]\n---\n\nFirst words.\n\n![A chart](./chart.png)\n" }),
    )
    .await;

    // The picture it points at is not there yet: nothing goes out broken.
    let why = w.refused("publish", json!({ "path": post })).await;
    assert!(why.contains("./chart.png"), "{why}");

    // The picture goes next to the post, in the same folder.
    let chart = w.upload("site/blog/chart.png", b"first chart").await;
    let permanent = chart["url"].as_str().unwrap().to_string();
    assert!(permanent.contains("/a/") && permanent.ends_with("/chart.png"));
    let file = w.call("publish", json!({ "path": post })).await;
    assert_eq!(file["status"], "published");

    // Afterwards the draft changes and the picture is replaced.
    w.call(
        "write_file",
        json!({ "path": post, "content": "---\ntitle: Note\ntags: [news]\n---\n\nDraft words.\n\n![A chart](./chart.png)\n" }),
    )
    .await;
    let replaced = w.upload("site/blog/chart.png", b"second chart").await;
    assert_ne!(replaced["url"], chart["url"]);
    let listed = w
        .call("list_files", json!({ "prefix": "site/blog/" }))
        .await;
    assert_eq!(listed["files"][0]["unpublished_changes"], true);

    // The public API serves the frozen copy, with the picture it was
    // published with.
    let pk = &w.publishable_key;
    let (status, body) = w.get(&format!("/api/v1/blog/posts/note?key={pk}")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("First words"), "{body}");
    assert!(!body.contains("Draft words"));
    assert!(body.contains(&permanent), "{body}");

    // That URL still serves the first bytes; the path serves the new ones.
    let host = w.host().await;
    let hash_path = permanent.split_once("/a/").unwrap().1.to_string();
    assert_eq!(
        w.get_from(&host, &format!("/a/{hash_path}")).await,
        (StatusCode::OK, "first chart".to_string())
    );
    assert_eq!(
        w.get_from(&host, "/a/site/blog/chart.png").await,
        (StatusCode::OK, "second chart".to_string())
    );
    // The post's own source is not downloadable.
    assert_eq!(
        w.get_from(&host, &format!("/a/{post}")).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_post_keeps_its_identity_when_it_moves() {
    let Some(w) = world().await else { return };
    let pk = &w.publishable_key;
    let written = w
        .call(
            "write_file",
            json!({ "path": "blog/sync.blog.md", "content": "---\ntitle: Sync is here\n---\n\nHello.\n" }),
        )
        .await;
    let id = written["file"]["id"].as_str().unwrap().to_string();
    w.call("publish", json!({ "path": "blog/sync.blog.md" }))
        .await;

    // Into a site's folder, any depth: same file, still published.
    let moved = w
        .call(
            "move_file",
            json!({ "from": "blog/sync.blog.md", "to": "krondor-org/blog/2026/sync/index.blog.md" }),
        )
        .await;
    assert_eq!(moved["file"]["id"], id.as_str());
    assert_eq!(moved["file"]["status"], "published");
    assert_eq!(moved["file"]["slug"], "sync");

    // Another site has a post with the same slug. Each site loads its own
    // folder, so they do not collide.
    w.call(
        "write_file",
        json!({ "path": "confit/blog/sync.blog.md", "content": "---\ntitle: Confit sync\ntags: [release]\n---\n\nFor confit.\n" }),
    )
    .await;
    w.call("publish", json!({ "path": "confit/blog/sync.blog.md" }))
        .await;
    let (_, mine) = w
        .get(&format!("/api/v1/blog/posts?key={pk}&prefix=krondor-org"))
        .await;
    assert!(
        mine.contains("Sync is here") && !mine.contains("Confit sync"),
        "{mine}"
    );
    let (_, tagged) = w
        .get(&format!("/api/v1/blog/posts?key={pk}&tag=release"))
        .await;
    assert!(
        tagged.contains("Confit sync") && !tagged.contains("Sync is here"),
        "{tagged}"
    );

    // A copy of the file is not the file: the id is taken.
    let source = w
        .call(
            "read_file",
            json!({ "path": "krondor-org/blog/2026/sync/index.blog.md" }),
        )
        .await;
    let why = w
        .refused(
            "write_file",
            json!({ "path": "krondor-org/blog/copy.blog.md", "content": source["content"] }),
        )
        .await;
    assert!(why.contains(&id), "{why}");

    // Renamed in front matter and republished: the old address still
    // finds it, and says so.
    let renamed = source["content"].as_str().unwrap().replace(
        "title: Sync is here",
        "title: Sync is here\nslug: sync-launch",
    );
    w.call(
        "write_file",
        json!({ "path": "krondor-org/blog/2026/sync/index.blog.md", "content": renamed }),
    )
    .await;
    w.call(
        "publish",
        json!({ "path": "krondor-org/blog/2026/sync/index.blog.md" }),
    )
    .await;
    let (_, old) = w
        .get(&format!(
            "/api/v1/blog/posts/sync?key={pk}&prefix=krondor-org"
        ))
        .await;
    let old: Value = serde_json::from_str(&old).unwrap();
    assert_eq!(old["slug"], "sync-launch");
    assert_eq!(old["redirected_from"], "sync");
    assert_eq!(old["id"], id.as_str());
}

#[tokio::test]
async fn front_matter_that_foer_does_not_know_is_refused() {
    let Some(w) = world().await else { return };
    let why = w
        .refused(
            "write_file",
            json!({ "path": "blog/typo.blog.md", "content": "---\ntitle: Typo\ndescripton: Oops\n---\n" }),
        )
        .await;
    assert!(why.contains("unknown key `descripton`"), "{why}");
    assert!(
        why.contains("description"),
        "it lists what is allowed: {why}"
    );
    assert!(why.contains("extra"), "{why}");

    // Nothing was stored, and what the author wants to keep goes in `extra`.
    let listed = w.call("list_files", json!({})).await;
    assert_eq!(listed["files"].as_array().unwrap().len(), 0);
    w.call(
        "write_file",
        json!({ "path": "blog/typo.blog.md", "content": "---\ntitle: Typo\nextra:\n  reading_time: 4\n---\n" }),
    )
    .await;

    // Only posts are content: a note is not foer's to store.
    let why = w
        .refused(
            "write_file",
            json!({ "path": "notes/ideas.md", "content": "private" }),
        )
        .await;
    assert!(why.contains(".blog.md"), "{why}");
}

#[tokio::test]
async fn a_scheduled_post_goes_live_at_its_time_and_not_before() {
    let Some(w) = world().await else { return };
    let host = w.host().await;
    let post = "blog/soon.blog.md";
    w.call(
        "write_file",
        json!({ "path": post, "content": "---\ntitle: Soon\ndescription: Not yet.\n---\n\nWait for it.\n" }),
    )
    .await;
    let at = Utc::now() + Duration::hours(1);
    let file = w.call("schedule", json!({ "path": post, "at": at })).await;
    assert_eq!(file["status"], "scheduled");

    // Before its time nothing is public, on the blog or in the feed.
    w.work_at(Utc::now()).await;
    assert_eq!(
        w.get_from(&host, "/blog/soon").await.0,
        StatusCode::NOT_FOUND
    );

    // At its time it is on the hosted blog, its index and its feed.
    w.work_at(at + Duration::seconds(1)).await;
    let (status, page) = w.get_from(&host, "/blog/soon").await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Wait for it."), "{page}");
    let (_, index) = w.get_from(&host, "/blog").await;
    assert!(index.contains("/blog/soon") && index.contains("Not yet."));
    let (_, feed) = w.get_from(&host, "/blog/feed.xml").await;
    assert!(feed.contains("<title>Soon</title>"), "{feed}");

    // Unpublished, it is gone again; a canceled schedule never fires.
    w.call("unpublish", json!({ "path": post })).await;
    assert_eq!(
        w.get_from(&host, "/blog/soon").await.0,
        StatusCode::NOT_FOUND
    );
    let later = Utc::now() + Duration::hours(2);
    w.call("schedule", json!({ "path": post, "at": later }))
        .await;
    w.call("schedule", json!({ "path": post })).await;
    w.work_at(later + Duration::seconds(1)).await;
    assert_eq!(
        w.get_from(&host, "/blog/soon").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_key_can_do_only_what_its_scopes_allow() {
    let Some(w) = world().await else { return };
    let made = w
        .call("create_api_key", json!({ "name": "reader", "scopes": [] }))
        .await;
    let reader = made["key"].as_str().unwrap().to_string();

    // A key with no scopes reads, and is told which methods it may call.
    let answer = w.rpc_as(&reader, "list_files", json!({})).await;
    assert!(answer.get("error").is_none(), "{answer}");
    let found = w.rpc_as(&reader, "rpc.discover", json!({})).await;
    let allowed = |name: &str| {
        found["result"]["methods"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == name)
            .map(|m| m["allowed"].clone())
    };
    assert_eq!(allowed("read_file"), Some(json!(true)));
    assert_eq!(allowed("publish"), Some(json!(false)));
    assert_eq!(allowed("patch_file"), None);

    // It cannot write, publish or make keys.
    for (method, params) in [
        (
            "write_file",
            json!({ "path": "blog/x.blog.md", "content": "---\ntitle: X\n---\n" }),
        ),
        ("publish", json!({ "path": "blog/x.blog.md" })),
        ("create_api_key", json!({ "name": "more" })),
    ] {
        let answer = w.rpc_as(&reader, method, params).await;
        assert_eq!(answer["error"]["code"], -32001, "{method}: {answer}");
    }

    // No key at all gets nothing.
    let request = Request::post("/rpc")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "whoami" }).to_string(),
        ))
        .expect("request");
    assert_eq!(w.send(request).await.0, StatusCode::UNAUTHORIZED);
}
