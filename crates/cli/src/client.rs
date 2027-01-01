//! The HTTP side: JSON-RPC calls and asset bytes.

use anyhow::{anyhow, bail, Context, Result};
use foer_api::Method;
use serde_json::{json, Value};

pub struct Client {
    url: String,
    key: String,
    http: reqwest::blocking::Client,
}

impl Client {
    pub fn new(url: &str, key: &str) -> Result<Self> {
        let http = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .user_agent(concat!("foer-cli/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self {
            url: url.trim_end_matches('/').to_string(),
            key: key.to_string(),
            http,
        })
    }

    /// The server this client talks to, without a trailing slash.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Calls a method by name with raw JSON params.
    pub fn call_raw(&self, method: &str, params: Value) -> Result<Value> {
        let response = self
            .http
            .post(format!("{}/rpc", self.url))
            .bearer_auth(&self.key)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .send()
            .with_context(|| format!("could not reach {}", self.url))?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            bail!(
                "the server refused the API key ({})",
                response.text().unwrap_or_default()
            );
        }
        let body: Value = response
            .json()
            .with_context(|| format!("{method}: the server answered {status} without JSON"))?;
        if let Some(error) = body.get("error").filter(|e| !e.is_null()) {
            bail!(
                "{}",
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error")
            );
        }
        Ok(body.get("result").cloned().unwrap_or(Value::Null))
    }

    /// Calls a typed method.
    pub fn call<M: Method>(&self, input: &M) -> Result<M::Output> {
        let result = self.call_raw(M::NAME, serde_json::to_value(input)?)?;
        serde_json::from_value(result).map_err(|e| anyhow!("{}: unexpected answer: {e}", M::NAME))
    }

    pub fn put_asset(&self, path: &str, content_type: &str, bytes: Vec<u8>) -> Result<()> {
        let response = self
            .http
            .put(format!("{}/api/v1/assets/{path}", self.url))
            .bearer_auth(&self.key)
            .header("content-type", content_type)
            .body(bytes)
            .send()?;
        if !response.status().is_success() {
            bail!(
                "upload of {path} failed: {}",
                strip_html(&response.text().unwrap_or_default())
            );
        }
        Ok(())
    }

    pub fn get_asset(&self, path: &str) -> Result<Vec<u8>> {
        let response = self
            .http
            .get(format!("{}/api/v1/assets/{path}", self.url))
            .bearer_auth(&self.key)
            .send()?;
        if !response.status().is_success() {
            bail!("download of {path} failed: {}", response.status());
        }
        Ok(response.bytes()?.to_vec())
    }
}

/// The server's error pages are HTML; a terminal wants the sentence in them.
fn strip_html(html: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let body = html.split("<body").nth(1).unwrap_or(html);
    for c in body.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}
