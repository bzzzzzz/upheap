//! The scheduled tick: one entry point that a scheduler calls (or the server's own timer), which runs every job of
//! [`Services::run_tick`]'s list that no other tick is running.
//!
//! A job is taken with one conditional update of its row in `tick_jobs`, whose lease lasts the job's budget and a
//! minute more, so a process killed mid-job frees it by itself. A job that wants to run less often than the tick
//! decides that itself.

use std::time::Duration;

use store::StoreError;

use crate::Services;
use crate::auth::sha256_hex;
use crate::jira::CheckError;
use crate::jira_push::{PushError, PushSummary};

/// How long past its budget a job's lease lasts.
const LEASE_MARGIN: domain::Duration = domain::Duration::from_minutes(1);

/// The scheduler's access to the tick, from the operator's configuration (configuration.md).
#[derive(Clone)]
pub struct TickSettings {
    /// SHA-256 of the token in lowercase hex: the token itself isn't kept.
    token_hash: String,
}

impl TickSettings {
    pub fn new(token: &str) -> Self {
        Self {
            token_hash: sha256_hex(token),
        }
    }
}

impl std::fmt::Debug for TickSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TickSettings")
            .field("token_hash", &"<redacted>")
            .finish()
    }
}

/// Why a tick's token was refused.
#[derive(Debug, thiserror::Error)]
#[error("the bearer token is missing or wrong")]
pub struct TickUnauthorized;

/// What a tick did with one job.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobOutcome {
    Ran,
    Failed,
    /// Another tick holds the job's lease.
    Busy,
}

/// How one run of a job went.
#[derive(Debug)]
pub(crate) struct JobRun {
    pub outcome: JobOutcome,
    pub error: Option<String>,
    /// What the Jira push did; zeros when the job didn't run.
    pub pushed: PushSummary,
}

#[derive(Clone, Debug)]
pub struct JobReport {
    pub name: &'static str,
    pub outcome: JobOutcome,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TickReport {
    pub jobs: Vec<JobReport>,
}

/// The jobs a tick can run.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Job {
    /// Checks the Jira account (`jira.rs`), then pushes the items that changed (`jira_push.rs`).
    Jira,
}

impl Job {
    /// The job's key in `tick_jobs`.
    const fn name(self) -> &'static str {
        match self {
            Self::Jira => "jira",
        }
    }

    /// How long a run may take before it is cut off.
    const fn budget(self) -> Duration {
        match self {
            Self::Jira => Duration::from_secs(20),
        }
    }
}

/// Why a job didn't finish its work.
#[derive(Debug, thiserror::Error)]
enum JobError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Jira(#[from] CheckError),
    #[error(transparent)]
    Push(#[from] PushError),
    #[error("ran over its budget of {} s", .0.as_secs())]
    OverBudget(Duration),
}

impl Services {
    /// Checks the bearer token of a tick request: [`TickUnauthorized`] unless it is the operator's. The SHA-256
    /// digests are compared, not the tokens.
    pub fn tick_authenticate(&self, presented: Option<&str>) -> Result<(), TickUnauthorized> {
        match (&self.settings.tick, presented) {
            (Some(settings), Some(token)) if sha256_hex(token) == settings.token_hash => Ok(()),
            _ => Err(TickUnauthorized),
        }
    }

    /// Whether the server takes tick requests: the operator set a token.
    pub fn tick_enabled(&self) -> bool {
        self.settings.tick.is_some()
    }

    /// The jobs this server runs, in order: those whose settings the operator gave.
    fn tick_jobs(&self) -> Vec<Job> {
        let mut jobs = Vec::new();
        if self.settings.jira.is_some() {
            jobs.push(Job::Jira);
        }
        jobs
    }

    /// Runs every job of the list that no other tick holds, one after the other. A job that fails doesn't stop the
    /// next one. Logs each job's outcome.
    pub async fn run_tick(&self) -> TickReport {
        let mut jobs = Vec::new();
        for job in self.tick_jobs() {
            let JobRun { outcome, error, .. } = self.run_job(job).await;
            match &error {
                None if outcome == JobOutcome::Busy => tracing::info!(job = job.name(), ?outcome, "tick job skipped"),
                None => tracing::info!(job = job.name(), ?outcome, "tick job finished"),
                Some(error) => tracing::warn!(job = job.name(), ?outcome, %error, "tick job failed"),
            }
            jobs.push(JobReport {
                name: job.name(),
                outcome,
                error,
            });
        }
        TickReport { jobs }
    }

    pub(crate) async fn run_job(&self, job: Job) -> JobRun {
        let run = |outcome, error| JobRun {
            outcome,
            error,
            pushed: PushSummary::default(),
        };
        let budget = job.budget();
        let budget_millis = i64::try_from(budget.as_millis()).unwrap_or(i64::MAX);
        let lease = domain::Duration::from_millis(budget_millis.saturating_add(LEASE_MARGIN.as_millis()));
        match store::tick_jobs::take_lease(&self.db, job.name(), self.now(), lease).await {
            Ok(true) => {}
            Ok(false) => return run(JobOutcome::Busy, None),
            Err(error) => return run(JobOutcome::Failed, Some(JobError::from(error).to_string())),
        }
        let result = match tokio::time::timeout(budget, self.do_job(job)).await {
            Ok(result) => result,
            Err(_) => {
                let error = JobError::OverBudget(budget);
                self.record_cut_off(job, &error.to_string()).await;
                Err(error)
            }
        };
        if let Err(error) = store::tick_jobs::release_lease(&self.db, job.name()).await {
            tracing::warn!(
                job = job.name(),
                ?error,
                "can't release a tick job's lease; it ends by itself"
            );
        }
        match result {
            Ok(pushed) => JobRun {
                pushed,
                ..run(JobOutcome::Ran, None)
            },
            Err(error) => run(JobOutcome::Failed, Some(error.to_string())),
        }
    }

    /// Stores that `job` was cut off, where the job keeps an outcome others read; a failure to store is only logged,
    /// since the tick reports the cut-off itself.
    async fn record_cut_off(&self, job: Job, message: &str) {
        let stored = match job {
            Job::Jira => self.record_jira_check_cut_off(message).await,
        };
        if let Err(error) = stored {
            tracing::warn!(job = job.name(), ?error, "can't store that a tick job was cut off");
        }
    }

    async fn do_job(&self, job: Job) -> Result<PushSummary, JobError> {
        match job {
            Job::Jira => {
                self.check_jira_account().await?;
                Ok(self.push_to_jira().await?)
            }
        }
    }
}
