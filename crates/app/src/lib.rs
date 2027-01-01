//! foer: a blog you write in a folder. Posts are Markdown files, images
//! sit beside them, and the whole tree is driven over JSON-RPC and MCP.
//!
//! Subject modules own their models, queries and rules. `server` is the
//! only module that knows about HTTP, and nothing imports from it.

pub mod assets;
pub mod config;
pub mod content;
pub mod db;
pub mod error;
pub mod jobs;
pub mod search;
pub mod server;
pub mod state;
pub mod storage;
pub mod workspace;
