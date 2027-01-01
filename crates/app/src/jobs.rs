//! Background work, on apalis with Postgres storage.
//!
//! There is one queue and one job type, an enum: every job names a row and
//! what to do with it, and the handler re-reads that row and checks its
//! state before acting. A job that arrives late, twice, or after the thing
//! was canceled therefore does nothing, which is what makes "schedule a
//! post, then cancel it" safe without deleting anything from the queue.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use apalis::prelude::*;
use apalis_postgres::PostgresStorage;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::content::publish;
use crate::db::Db;
use crate::error::{Error, Result};
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "job", rename_all = "snake_case")]
pub enum Job {
    /// Publish a file that was scheduled for `at`. Skipped when the file is
    /// no longer scheduled for exactly that time.
    PublishScheduled { file_id: Uuid, at: DateTime<Utc> },
}

/// Where jobs go. `Queue` is production; `Manual` keeps them in memory for
/// tests, which run them one by one with [`Jobs::run_pending`].
/// A job waiting in the in-memory queue, and when it is due.
type Queued = (Job, Option<DateTime<Utc>>);

// One of these exists per process, so the size of the queue handle is no cost.
#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum Jobs {
    Queue(PostgresStorage<Job>),
    Manual(Arc<Mutex<Vec<Queued>>>),
}

const QUEUE: &str = "foer";

fn storage(db: &Db) -> PostgresStorage<Job> {
    // The heartbeat is also what makes the worker look for work, so it
    // sets how long a due job waits to start.
    let config = apalis_postgres::Config::default()
        .queue(QUEUE)
        .heartbeat_interval(std::time::Duration::from_secs(1));
    PostgresStorage::new(db).with_config(config)
}

impl Jobs {
    pub fn queue(db: &Db) -> Self {
        Jobs::Queue(storage(db))
    }

    pub fn manual() -> Self {
        Jobs::Manual(Arc::new(Mutex::new(Vec::new())))
    }

    pub async fn push(&self, job: Job) -> Result<()> {
        self.push_at(job, None).await
    }

    /// Queues a job to run at `at`, or now.
    pub async fn push_at(&self, job: Job, at: Option<DateTime<Utc>>) -> Result<()> {
        match self {
            Jobs::Queue(storage) => {
                let mut builder = TaskBuilder::new(job);
                if let Some(at) = at {
                    let delay = (at - Utc::now()).to_std().unwrap_or(Duration::ZERO);
                    builder = builder.run_at_time(SystemTime::now() + delay);
                }
                storage
                    .clone()
                    .push_task(builder.build())
                    .await
                    .map_err(|e| Error::upstream(format!("could not queue job: {e}")))
            }
            Jobs::Manual(pending) => {
                pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((job, at));
                Ok(())
            }
        }
    }

    /// Test helper: runs queued jobs until none are left, including the
    /// jobs those jobs queue. Scheduled jobs run only once `now` has
    /// reached their time. Returns how many ran.
    pub async fn run_pending(&self, state: &AppState, now: DateTime<Utc>) -> Result<usize> {
        let Jobs::Manual(pending) = self else {
            return Ok(0);
        };
        let mut ran = 0;
        loop {
            let due: Vec<Job> = {
                let mut guard = pending.lock().unwrap_or_else(|e| e.into_inner());
                let (due, later): (Vec<_>, Vec<_>) = guard
                    .drain(..)
                    .partition(|(_, at)| at.is_none_or(|at| at <= now));
                *guard = later;
                due.into_iter().map(|(job, _)| job).collect()
            };
            if due.is_empty() {
                return Ok(ran);
            }
            for job in due {
                run(state, job).await?;
                ran += 1;
            }
        }
    }
}

/// Does one job. `Err` means "try again": apalis retries it.
pub async fn run(state: &AppState, job: Job) -> Result<()> {
    match job {
        Job::PublishScheduled { file_id, at } => publish::run_scheduled(state, file_id, at).await,
    }
}

async fn handle(job: Job, state: Data<AppState>) -> std::result::Result<(), BoxDynError> {
    let label = format!("{job:?}");
    run(&state, job).await.map_err(|e| {
        tracing::error!(job = %label, error = %e, "job failed");
        Box::new(e) as BoxDynError
    })
}

/// Runs the worker until `shutdown` resolves.
pub async fn work(
    state: AppState,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    let concurrency = state.config.worker_concurrency.max(1);
    let db = state.db.clone();
    Monitor::new()
        .register(move |_restarts| {
            WorkerBuilder::new("foer-worker")
                .backend(storage(&db))
                .concurrency(concurrency)
                .data(state.clone())
                .build(handle)
        })
        .run_with_signal(async move {
            shutdown.await;
            Ok(())
        })
        .await
        .map_err(|e| anyhow::anyhow!("worker stopped: {e}"))
}
