//! The pipeline: read → parse → shape → resolve → validate → blueprint →
//! support → effective factory.

use std::collections::BTreeSet;
use std::path::Path;

use crate::blueprint::{self, Context};
use crate::diagnostic::{Diagnostic, Diagnostics};
use crate::digest::Digest;
use crate::model::{Automation, EffectiveFactory, Repository, Trigger, Worker, WorkerId, WorkerRole};
use crate::parse::{self, Parsed};
use crate::read::{Tree, read_tree};
use crate::resolve::{self, ResolvedWorker};
use crate::xaxel::{self, AutomationPolicy, FactoryPolicy, WorkerPolicy};
use crate::{shape, support, validate};

/// The outcome of [`load`].
#[derive(Debug)]
pub struct Loaded {
    /// Present when no diagnostic is an `Error`.
    pub factory: Option<EffectiveFactory>,
    pub diagnostics: Vec<Diagnostic>,
    pub has_errors: bool,
    pub has_unsupported: bool,
}

impl Loaded {
    /// `check`'s exit status: 2 with any error, 1 with any unsupported
    /// declaration and no error, 0 otherwise.
    pub fn exit_code(&self) -> u8 {
        if self.has_errors {
            2
        } else if self.has_unsupported {
            1
        } else {
            0
        }
    }
}

/// Loads the factory tree rooted at `root`.
pub fn load(root: &Path) -> Loaded {
    let mut diagnostics = Diagnostics::default();
    let factory = read_tree(root, &mut diagnostics)
        .ok()
        .and_then(|tree| load_tree(root, &tree, &mut diagnostics));
    let (diagnostics, has_errors, has_unsupported) = diagnostics.finish();
    let factory = if has_errors { None } else { factory };
    assert!(has_errors || factory.is_some(), "a load without errors yields a factory");
    Loaded { factory, diagnostics, has_errors, has_unsupported }
}

fn load_tree(root: &Path, tree: &Tree, diagnostics: &mut Diagnostics) -> Option<EffectiveFactory> {
    let parsed = parse::parse(root, tree, diagnostics)?;
    shape::check(&parsed, diagnostics);
    let policy: FactoryPolicy = xaxel::read(&parsed.factory.ext, "factory.yaml", "", diagnostics);
    xaxel::check_factory(&policy, diagnostics);
    let mut resolved: Vec<ResolvedWorker> = parsed.workers.iter().map(|w| resolve::worker(&parsed, w)).collect();
    resolved.sort_by(|a, b| a.name.cmp(&b.name));
    let stage_names: Option<BTreeSet<String>> = parsed.factory.blueprint.as_ref().map(blueprint::stage_names);
    let known = validate::Known { workers: &resolved, stages: stage_names.as_ref() };
    validate::check(&parsed, &known, diagnostics);
    support::check(&parsed, diagnostics);
    let worker_id = |name: &str| -> Option<WorkerId> {
        let index = resolved.binary_search_by(|w| w.name.as_str().cmp(name)).ok()?;
        Some(WorkerId(u16::try_from(index).ok()?))
    };
    let foreman = resolved.iter().position(|w| w.role == WorkerRole::Foreman).and_then(|i| u16::try_from(i).ok());
    let foreman = foreman.map(WorkerId);
    let context = Context { tree, worker: &worker_id, foreman, limits: &policy.limits };
    let graph = parsed.factory.blueprint.as_ref().and_then(|raw| blueprint::build(raw, &context, diagnostics));
    let workers = workers(&parsed, &resolved, diagnostics);
    let automations = automations(&parsed, &worker_id, diagnostics);
    if diagnostics.has_errors() {
        return None;
    }
    let factory = &parsed.factory;
    let effective = EffectiveFactory {
        name: factory.name.0.clone(),
        handle: policy.handle.clone().unwrap_or_else(|| xaxel::slug(factory.name.as_str())),
        description: factory.description.clone(),
        source_version: parsed.version,
        digest: Digest::of(tree),
        repositories: repositories(&parsed),
        foreman: foreman.expect("the foreman check passed"),
        workers,
        blueprint: graph,
        automations,
        runners: parsed.runners.iter().map(|r| r.name.clone()).collect(),
        shared_skills: parsed.skills.iter().filter(|(w, _)| w.is_none()).map(|(_, s)| s.clone()).collect(),
        scorers: parsed.scorers.iter().map(|s| s.value.name.0.clone()).collect(),
        benchmark_suites: parsed.suites.iter().map(|s| s.value.name.0.clone()).collect(),
        webhooks: parsed.webhooks.iter().map(|w| w.name.clone()).collect(),
        limits: policy.limits,
        autonomy: policy.autonomy,
    };
    assert_eq!(effective.worker(effective.foreman).role, WorkerRole::Foreman, "the foreman id names the foreman");
    assert!(
        effective.blueprint.is_some() == factory.blueprint.is_some() || diagnostics.has_unsupported(),
        "a blueprint is built unless it is unsupported"
    );
    Some(effective)
}

fn workers(parsed: &Parsed, resolved: &[ResolvedWorker], diagnostics: &mut Diagnostics) -> Vec<Worker> {
    resolved
        .iter()
        .map(|r| {
            let named = parsed.workers.iter().find(|w| w.name == r.name).expect("resolved from a parsed worker");
            let policy: WorkerPolicy = xaxel::read(&named.value.ext, &named.file, "", diagnostics);
            Worker {
                name: r.name.clone(),
                role: r.role,
                description: named.value.description.clone(),
                harness: r.harness.clone(),
                runner: r.runner.clone(),
                secrets: r.secrets.clone(),
                mcp_servers: r.mcp_servers.clone(),
                required_repos: r.required_repos.clone(),
                skills: r.skills.clone(),
                mode: policy.mode,
                prompt: named.body.trim().to_string(),
            }
        })
        .collect()
}

fn automations(
    parsed: &Parsed,
    worker_id: &dyn Fn(&str) -> Option<WorkerId>,
    diagnostics: &mut Diagnostics,
) -> Vec<Automation> {
    let mut out: Vec<Automation> = parsed
        .automations
        .iter()
        .map(|named| {
            let raw = &named.value;
            let policy: AutomationPolicy = xaxel::read(&raw.ext, &named.file, "", diagnostics);
            xaxel::check_budget(policy.budget_usd, &named.file, diagnostics);
            let worker = match (&raw.stage, &raw.worker) {
                (Some(_), _) => None,
                (None, Some(worker)) => worker_id(worker.as_str()),
                (None, None) => parsed
                    .workers
                    .iter()
                    .find(|w| matches!(w.value.worker_role, crate::raw::Patch::Set(crate::raw::WorkerRole::Foreman)))
                    .and_then(|w| worker_id(&w.name)),
            };
            Automation {
                name: named.name.clone(),
                display_name: raw.display_name.as_set().map(|t| t.0.clone()),
                enabled: raw.enabled.unwrap_or(true),
                worker,
                stage: raw.stage.as_ref().map(|s| s.0.clone()),
                triggers: raw.triggers.iter().map(trigger).collect(),
                budget_usd: policy.budget_usd,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn trigger(raw: &crate::raw::Trigger) -> Trigger {
    match &raw.schedule {
        Some(schedule) => Trigger::Schedule {
            name: schedule.name.clone().filter(|n| !n.trim().is_empty()),
            cron: schedule.cron.0.trim().to_string(),
        },
        None => Trigger::Event { provider: raw.provider.0.clone(), event: raw.event.0.clone() },
    }
}

fn repositories(parsed: &Parsed) -> Vec<Repository> {
    parsed
        .factory
        .repositories
        .iter()
        .map(|r| Repository {
            owner: r.owner.0.clone(),
            name: r.name.0.clone(),
            code_forge: r.code_forge.as_ref().map(|f| f.0.clone()),
            deferred: r.deferred.unwrap_or(false),
        })
        .collect()
}
