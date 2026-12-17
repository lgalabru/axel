//! The cross-file rules of spec §5 that do not concern the blueprint graph
//! (that is `blueprint::build`), and the factory-wide limits.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::diagnostic::{DiagnosticCode, Diagnostics};
use crate::limits::{AUTOMATIONS_MAX, AUTOMATION_PROMPT_BYTES_MAX, WORKERS_MAX};
use crate::model::WorkerRole;
use crate::parse::Parsed;
use crate::raw::{self, Patch};
use crate::resolve::{ResolvedWorker, repo_key};

/// What the checks need besides the parsed files.
pub(crate) struct Known<'a> {
    pub workers: &'a [ResolvedWorker],
    /// Every stage name in the blueprint; `None` without a blueprint.
    pub stages: Option<&'a BTreeSet<String>>,
}

pub(crate) fn check(parsed: &Parsed, known: &Known, diagnostics: &mut Diagnostics) {
    counts(parsed, diagnostics);
    foreman(known, diagnostics);
    spawnable_by(parsed, known, diagnostics);
    runners(parsed, diagnostics);
    repositories(parsed, diagnostics);
    automations(parsed, known, diagnostics);
    scorers(parsed, known, diagnostics);
    suites(parsed, known, diagnostics);
    webhooks(parsed, diagnostics);
}

fn counts(parsed: &Parsed, diagnostics: &mut Diagnostics) {
    if parsed.workers.len() as u32 > WORKERS_MAX {
        let subject = format!("WORKERS_MAX = {WORKERS_MAX}");
        diagnostics.push(DiagnosticCode::LimitExceeded, Path::new("workers"), "", &subject);
    }
    if parsed.automations.len() as u32 > AUTOMATIONS_MAX {
        let subject = format!("AUTOMATIONS_MAX = {AUTOMATIONS_MAX}");
        diagnostics.push(DiagnosticCode::LimitExceeded, Path::new("automations"), "", &subject);
    }
}

/// §5.2: at least one worker and exactly one foreman.
fn foreman(known: &Known, diagnostics: &mut Diagnostics) {
    let foremen: Vec<&str> =
        known.workers.iter().filter(|w| w.role == WorkerRole::Foreman).map(|w| w.name.as_str()).collect();
    if foremen.len() != 1 {
        let subject = if foremen.is_empty() { "0".to_string() } else { foremen.join(", ") };
        diagnostics.push(DiagnosticCode::ForemanCount, Path::new("workers"), "", &subject);
    }
}

fn spawnable_by(parsed: &Parsed, known: &Known, diagnostics: &mut Diagnostics) {
    let names: BTreeSet<&str> = known.workers.iter().map(|w| w.name.as_str()).collect();
    for worker in &parsed.workers {
        let Some(list) = &worker.value.spawnable_by else { continue };
        let file = Path::new(&worker.file);
        if parsed.factory.blueprint.is_some() {
            diagnostics.push(DiagnosticCode::SpawnableByWithBlueprint, file, "spawnableBy", &worker.name);
            continue;
        }
        for name in list {
            if !names.contains(name.as_str()) {
                diagnostics.push(DiagnosticCode::SpawnableByUnknown, file, "spawnableBy", name.as_str());
            }
        }
        diagnostics.push(DiagnosticCode::SpawnableBy, file, "spawnableBy", &worker.name);
    }
}

/// §5.2: a named runner has its file (a file that failed to parse counts as
/// present: it was reported already).
fn runners(parsed: &Parsed, diagnostics: &mut Diagnostics) {
    let present: BTreeSet<&str> = parsed
        .runners
        .iter()
        .map(|r| r.name.as_str())
        .chain(parsed.broken.iter().filter_map(|f| f.strip_prefix("runners/")?.strip_suffix(".yaml")))
        .collect();
    let mut check = |runner: &Patch<raw::Text>, file: &str, pointer: &str| {
        if let Patch::Set(name) = runner
            && !present.contains(name.as_str())
        {
            diagnostics.push(DiagnosticCode::RunnerMissing, Path::new(file), pointer, name.as_str());
        }
    };
    check(&parsed.factory.worker_defaults.runner, "factory.yaml", "workerDefaults.runner");
    if let Some(scorer) = &parsed.factory.scorer_defaults {
        check(&scorer.runner, "factory.yaml", "scorerDefaults.runner");
    }
    for worker in &parsed.workers {
        check(&worker.value.runner, &worker.file, "runner");
    }
    for automation in &parsed.automations {
        check(&automation.value.runner, &automation.file, "runner");
    }
    for scorer in &parsed.scorers {
        check(&scorer.value.runner, &scorer.file, "runner");
    }
}

/// §5.1: forges on repositories, and every `requiredRepos` entry declared.
fn repositories(parsed: &Parsed, diagnostics: &mut Diagnostics) {
    let factory = &parsed.factory;
    let many_forges = factory.code_forges.as_ref().is_some_and(|f| f.len() > 1);
    let mut forges_by_key: BTreeMap<String, BTreeSet<Option<String>>> = BTreeMap::new();
    for (index, repository) in factory.repositories.iter().enumerate() {
        let key = format!("{}/{}", repository.owner, repository.name);
        if many_forges && repository.code_forge.is_none() {
            let pointer = format!("repositories.{index}");
            diagnostics.push(DiagnosticCode::CodeForgeRequired, Path::new("factory.yaml"), &pointer, &key);
        }
        forges_by_key.entry(key).or_default().insert(repository.code_forge.as_ref().map(|f| f.0.clone()));
    }
    let mut check = |reference: &raw::RepoRef, file: &str, pointer: &str| {
        let key = repo_key(reference);
        let Some(forges) = forges_by_key.get(&key) else {
            diagnostics.push(DiagnosticCode::RepositoryUndeclared, Path::new(file), pointer, &key);
            return;
        };
        match &reference.code_forge {
            None if forges.len() > 1 => {
                diagnostics.push(DiagnosticCode::CodeForgeRequired, Path::new(file), pointer, &key);
            }
            Some(forge) if !forges.contains(&Some(forge.0.clone())) && !forges.contains(&None) => {
                diagnostics.push(DiagnosticCode::RepositoryUndeclared, Path::new(file), pointer, &key);
            }
            _ => {}
        }
    };
    for worker in &parsed.workers {
        for (index, reference) in worker.value.required_repos.iter().flatten().enumerate() {
            check(reference, &worker.file, &format!("requiredRepos.{index}"));
        }
    }
    for automation in &parsed.automations {
        for (index, reference) in automation.value.required_repos.iter().flatten().enumerate() {
            check(reference, &automation.file, &format!("requiredRepos.{index}"));
        }
    }
}

/// §5.4: targets exist; stage targets need a blueprint; schedules.
fn automations(parsed: &Parsed, known: &Known, diagnostics: &mut Diagnostics) {
    let workers: BTreeSet<&str> = known.workers.iter().map(|w| w.name.as_str()).collect();
    for automation in &parsed.automations {
        let file = Path::new(&automation.file);
        let raw = &automation.value;
        if let Some(stage) = &raw.stage {
            match known.stages {
                None => diagnostics.push(DiagnosticCode::AutomationStageWithoutBlueprint, file, "stage", stage.as_str()),
                Some(stages) if !stages.contains(stage.as_str()) => {
                    diagnostics.push(DiagnosticCode::AutomationTarget, file, "stage", stage.as_str())
                }
                Some(_) => {}
            }
        }
        if let Some(worker) = &raw.worker
            && !workers.contains(worker.as_str())
        {
            diagnostics.push(DiagnosticCode::AutomationTarget, file, "worker", worker.as_str());
        }
        let unnamed = raw
            .triggers
            .iter()
            .filter_map(|t| t.schedule.as_ref())
            .filter(|s| s.name.as_deref().is_none_or(|n| n.trim().is_empty()))
            .count();
        if unnamed > 1 {
            diagnostics.push(DiagnosticCode::ScheduleUnnamed, file, "triggers", &automation.name);
        }
        if automation.body.len() > AUTOMATION_PROMPT_BYTES_MAX {
            let subject = format!("AUTOMATION_PROMPT_BYTES_MAX = {AUTOMATION_PROMPT_BYTES_MAX}");
            diagnostics.push(DiagnosticCode::LimitExceeded, file, "", &subject);
        }
    }
}

/// §5.7.
fn scorers(parsed: &Parsed, known: &Known, diagnostics: &mut Diagnostics) {
    let workers: BTreeSet<&str> = known.workers.iter().map(|w| w.name.as_str()).collect();
    let mut names = BTreeSet::new();
    for scorer in &parsed.scorers {
        let file = Path::new(&scorer.file);
        let raw = &scorer.value;
        if !names.insert(raw.name.0.clone()) {
            diagnostics.push(DiagnosticCode::ScorerNameDuplicate, file, "name", raw.name.as_str());
        }
        if scorer.body.trim().is_empty() {
            diagnostics.push(DiagnosticCode::ScorerRubric, file, "", raw.name.as_str());
        }
        for worker in raw.workers.iter().flatten() {
            if !workers.contains(worker.as_str()) {
                diagnostics.push(DiagnosticCode::ScorerTarget, file, "workers", worker.as_str());
            }
        }
        for stage in raw.stages.iter().flatten() {
            if !known.stages.is_some_and(|s| s.contains(stage.as_str())) {
                diagnostics.push(DiagnosticCode::ScorerTarget, file, "stages", stage.as_str());
            }
        }
        let values: BTreeSet<&str> = raw.labels.iter().map(|l| l.value.as_str()).collect();
        if values.len() != raw.labels.len() {
            diagnostics.push(DiagnosticCode::ScorerLabels, file, "labels", "values must be unique");
        }
        let passing = raw.labels.iter().any(|l| l.score >= raw.passing_score);
        let failing = raw.labels.iter().any(|l| l.score < raw.passing_score);
        if !(passing && failing) {
            let subject = "at least one label must pass and one must fail the passingScore";
            diagnostics.push(DiagnosticCode::ScorerLabels, file, "labels", subject);
        }
    }
}

/// §5.8.
fn suites(parsed: &Parsed, known: &Known, diagnostics: &mut Diagnostics) {
    let workers: BTreeSet<&str> = known.workers.iter().map(|w| w.name.as_str()).collect();
    let mut names = BTreeSet::new();
    for suite in &parsed.suites {
        let file = Path::new(&suite.file);
        let raw = &suite.value;
        if !names.insert(raw.name.0.clone()) {
            diagnostics.push(DiagnosticCode::SuiteNameDuplicate, file, "name", raw.name.as_str());
        }
        if let Some(worker) = &raw.worker
            && !workers.contains(worker.as_str())
        {
            diagnostics.push(DiagnosticCode::SuiteTarget, file, "worker", worker.as_str());
        }
        if let Some(stage) = &raw.stage
            && !known.stages.is_some_and(|s| s.contains(stage.as_str()))
        {
            diagnostics.push(DiagnosticCode::SuiteTarget, file, "stage", stage.as_str());
        }
        suite_tasks(parsed, &suite.name, raw, file, diagnostics);
        let mut configurations = BTreeSet::new();
        for (index, configuration) in raw.configurations.iter().flatten().enumerate() {
            let pointer = format!("configurations.{index}");
            if !configurations.insert(configuration.name.as_str()) {
                let subject = format!("name {} is used more than once", configuration.name);
                diagnostics.push(DiagnosticCode::SuiteConfiguration, file, &pointer, &subject);
            }
            for worker in configuration.workers.iter().flatten() {
                if !workers.contains(worker.worker.as_str()) {
                    let subject = format!("worker {} does not exist", worker.worker);
                    diagnostics.push(DiagnosticCode::SuiteConfiguration, file, &pointer, &subject);
                }
            }
        }
    }
}

/// Every listed task has a file, and every task file is listed exactly once.
fn suite_tasks(parsed: &Parsed, slug: &str, raw: &raw::Suite, file: &Path, diagnostics: &mut Diagnostics) {
    let listed: Vec<&str> = raw.tasks.iter().flatten().map(|t| t.as_str()).collect();
    let prefix = format!("benchmarks/{slug}/tasks/");
    let on_disk: BTreeSet<&str> = parsed
        .tasks
        .iter()
        .filter(|(s, _)| s == slug)
        .map(|(_, t)| t.name.as_str())
        .chain(parsed.broken.iter().filter_map(|f| f.strip_prefix(prefix.as_str())?.strip_suffix(".yaml")))
        .collect();
    for task in &listed {
        if !on_disk.contains(task) {
            let subject = format!("{task} is listed but tasks/{task}.yaml does not exist");
            diagnostics.push(DiagnosticCode::SuiteTasks, file, "tasks", &subject);
        }
    }
    for task in &on_disk {
        if !listed.contains(task) {
            let subject = format!("tasks/{task}.yaml is not listed in tasks");
            diagnostics.push(DiagnosticCode::SuiteTasks, file, "tasks", &subject);
        }
    }
}

/// §5.6: `deliveryIdHeader` is an HTTP token and not a credential header.
fn webhooks(parsed: &Parsed, diagnostics: &mut Diagnostics) {
    const CREDENTIAL_HEADERS: [&str; 5] = ["authorization", "proxy-authorization", "cookie", "set-cookie", "x-api-key"];
    for webhook in &parsed.webhooks {
        let Some(header) = &webhook.value.delivery_id_header else { continue };
        let token = header.as_str().chars().all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c));
        let credential = CREDENTIAL_HEADERS.contains(&header.as_str().to_ascii_lowercase().as_str());
        if !token || credential {
            let file = Path::new(&webhook.file);
            diagnostics.push(DiagnosticCode::WebhookHeader, file, "deliveryIdHeader", header.as_str());
        }
    }
}
