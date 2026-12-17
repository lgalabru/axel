//! Spec §4: execution settings cascade `workerDefaults` → worker → automation.
//! An omitted field inherits; `null` inherits or clears, per field; lists and
//! maps replace; an automation's `requiredRepos` add to its worker's.

use crate::model::{Harness, WorkerRole};
use crate::parse::{Named, Parsed};
use crate::raw::{self, Patch};

/// A worker's resolved settings, before ids are assigned.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResolvedWorker {
    pub name: String,
    pub role: WorkerRole,
    pub harness: Harness,
    pub runner: Option<String>,
    pub secrets: Vec<String>,
    pub mcp_servers: Vec<String>,
    pub required_repos: Vec<String>,
    pub skills: Vec<String>,
}

/// The harness `workerDefaults` selects.
pub(crate) fn default_harness(defaults: &raw::WorkerDefaults) -> Harness {
    match (&defaults.model, &defaults.harness) {
        (Some(model), _) => Harness { model: Some(model.0.clone()), ..Harness::default() },
        (None, Some(harness)) => overlay(&Harness::default(), harness),
        (None, None) => Harness::default(), // refused by the schema check
    }
}

/// Applies a level's `model` or `harness` over the inherited harness.
pub(crate) fn apply(base: &Harness, model: &Patch<raw::Text>, harness: Option<&raw::Harness>) -> Harness {
    if let Patch::Set(model) = model {
        // "Setting model replaces the base's harness" (spec §4, §5.2).
        return Harness { model: Some(model.0.clone()), ..Harness::default() };
    }
    match harness {
        Some(harness) => overlay(base, harness),
        None => base.clone(),
    }
}

/// Field-by-field: `type` null inherits; `model`, `reasoningLevel` and `auth`
/// null clear.
fn overlay(base: &Harness, harness: &raw::Harness) -> Harness {
    let mut out = base.clone();
    if let Patch::Set(kind) = &harness.kind {
        out.kind = Some(kind.clone());
    }
    match &harness.model {
        Patch::Set(model) if model.is_empty() => out.model = None,
        Patch::Set(model) => out.model = Some(model.clone()),
        Patch::Null => out.model = None,
        Patch::Absent => {}
    }
    match &harness.reasoning_level {
        Patch::Set(level) => out.reasoning_level = Some(level.clone()),
        Patch::Null => out.reasoning_level = None,
        Patch::Absent => {}
    }
    match &harness.auth {
        Patch::Set(auth) => out.secret = auth.secret_name.as_ref().map(|s| s.0.clone()),
        Patch::Null => out.secret = None,
        Patch::Absent => {}
    }
    out
}

fn texts(list: &[raw::Text]) -> Vec<String> {
    list.iter().map(|t| t.0.clone()).collect()
}

fn server_names(servers: &raw::McpServers) -> Vec<String> {
    servers.keys().map(|k| k.0.clone()).collect()
}

pub(crate) fn repo_key(repo: &raw::RepoRef) -> String {
    format!("{}/{}", repo.owner, repo.name)
}

/// Resolves one worker against the factory's defaults.
pub(crate) fn worker(parsed: &Parsed, worker: &Named<raw::Worker>) -> ResolvedWorker {
    let defaults = &parsed.factory.worker_defaults;
    let raw = &worker.value;
    let role = match raw.worker_role {
        Patch::Set(role) => role_of(role),
        Patch::Null | Patch::Absent => WorkerRole::Custom,
    };
    let runner = match &raw.runner {
        Patch::Set(runner) => Some(runner.0.clone()),
        Patch::Null | Patch::Absent => defaults.runner.as_set().map(|r| r.0.clone()),
    };
    let secrets = raw.secrets.as_deref().or(defaults.secrets.as_deref()).map(texts).unwrap_or_default();
    let mcp_servers = raw.mcp_servers.as_ref().or(defaults.mcp_servers.as_ref()).map(server_names).unwrap_or_default();
    let required_repos = raw.required_repos.iter().flatten().map(repo_key).collect();
    ResolvedWorker {
        name: worker.name.clone(),
        role,
        harness: apply(&default_harness(defaults), &raw.model, raw.harness.as_ref()),
        runner,
        secrets,
        mcp_servers,
        required_repos,
        skills: skills(parsed, &worker.name),
    }
}

/// The worker's own skills first, then the factory's, a worker skill winning
/// on a name clash (spec §4, "Skills Precedence").
fn skills(parsed: &Parsed, worker: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let own = parsed.skills.iter().filter(|(w, _)| w.as_deref() == Some(worker));
    let shared = parsed.skills.iter().filter(|(w, _)| w.is_none());
    for (_, name) in own.chain(shared) {
        if !out.contains(name) {
            out.push(name.clone());
        }
    }
    out
}

fn role_of(role: raw::WorkerRole) -> WorkerRole {
    match role {
        raw::WorkerRole::Foreman => WorkerRole::Foreman,
        raw::WorkerRole::Triage => WorkerRole::Triage,
        raw::WorkerRole::Spec => WorkerRole::Spec,
        raw::WorkerRole::Implement => WorkerRole::Implement,
        raw::WorkerRole::Review => WorkerRole::Review,
        raw::WorkerRole::Verify => WorkerRole::Verify,
        raw::WorkerRole::Custom => WorkerRole::Custom,
    }
}
