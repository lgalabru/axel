//! The effective factory: what a tree means once inheritance is resolved and
//! every rule holds. Plain data; names become ids, closed sets are enums.

use serde::Serialize;

use crate::blueprint::Blueprint;
use crate::digest::Digest;
use crate::xaxel::{Autonomy, FactoryLimits, Mode};

/// Which label the tree declared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceVersion {
    #[serde(rename = "0.2.0")]
    V0_2_0,
    /// Warp's `v1alpha1`, read through the renames of RFD 0011 (D5).
    #[serde(rename = "v1alpha1")]
    WarpV1Alpha1,
}

/// A worker's index in [`EffectiveFactory::workers`], which is sorted by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct WorkerId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerRole {
    Foreman,
    Triage,
    Spec,
    Implement,
    Review,
    Verify,
    Custom,
}

impl WorkerRole {
    pub fn as_str(self) -> &'static str {
        match self {
            WorkerRole::Foreman => "foreman",
            WorkerRole::Triage => "triage",
            WorkerRole::Spec => "spec",
            WorkerRole::Implement => "implement",
            WorkerRole::Review => "review",
            WorkerRole::Verify => "verify",
            WorkerRole::Custom => "custom",
        }
    }
}

/// How a worker runs: which harness, which model (spec §4). `model: <id>`
/// in a tree is the shorthand for the runtime's default harness with that
/// model, so `kind` is `None` there.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Harness {
    /// The spec's harness `type`; `None` selects the runtime's default.
    pub kind: Option<String>,
    /// `None`: the harness's own default model.
    pub model: Option<String>,
    pub reasoning_level: Option<String>,
    /// The secret holding the harness credential, when auth source is `secret`.
    pub secret: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Repository {
    pub owner: String,
    pub name: String,
    pub code_forge: Option<String>,
    pub deferred: bool,
}

impl Repository {
    pub fn key(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Worker {
    pub name: String,
    pub role: WorkerRole,
    pub description: Option<String>,
    pub harness: Harness,
    pub runner: Option<String>,
    pub secrets: Vec<String>,
    pub mcp_servers: Vec<String>,
    /// `owner/name` of each repository prepared for this worker.
    pub required_repos: Vec<String>,
    /// The worker's skills, then the factory's, a worker skill winning on a
    /// name clash (spec §4).
    pub skills: Vec<String>,
    pub mode: Option<Mode>,
    /// The worker's system prompt: its Markdown body.
    pub prompt: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Trigger {
    Schedule { name: Option<String>, cron: String },
    Event { provider: String, event: String },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Automation {
    pub name: String,
    pub display_name: Option<String>,
    pub enabled: bool,
    /// The worker it runs, or `None` when it enters a blueprint stage.
    pub worker: Option<WorkerId>,
    pub stage: Option<String>,
    pub triggers: Vec<Trigger>,
    pub budget_usd: Option<f64>,
}

/// A tree with no error, resolved.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct EffectiveFactory {
    pub name: String,
    /// `x-axel.handle`, else the slugged name.
    pub handle: String,
    pub description: Option<String>,
    pub source_version: SourceVersion,
    pub digest: Digest,
    pub repositories: Vec<Repository>,
    pub workers: Vec<Worker>,
    pub foreman: WorkerId,
    pub blueprint: Option<Blueprint>,
    pub automations: Vec<Automation>,
    pub runners: Vec<String>,
    pub shared_skills: Vec<String>,
    pub scorers: Vec<String>,
    pub benchmark_suites: Vec<String>,
    pub webhooks: Vec<String>,
    pub limits: FactoryLimits,
    pub autonomy: Autonomy,
}

impl EffectiveFactory {
    pub fn worker(&self, id: WorkerId) -> &Worker {
        &self.workers[usize::from(id.0)]
    }

    pub fn worker_id(&self, name: &str) -> Option<WorkerId> {
        let index = self.workers.binary_search_by(|w| w.name.as_str().cmp(name)).ok()?;
        Some(WorkerId(u16::try_from(index).expect("workers are bounded by WORKERS_MAX")))
    }
}
