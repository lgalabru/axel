//! The schema rules a field's Rust type cannot carry: which fields exclude
//! each other, which require each other, unique lists, numeric ranges and
//! string patterns. Each failure is a `Schema` diagnostic, so that together
//! with `raw` this rejects exactly what the upstream JSON Schemas reject.

use std::collections::BTreeSet;
use std::path::Path;

use crate::blueprint::is_valid_stage_name;
use crate::diagnostic::{DiagnosticCode, Diagnostics};
use crate::parse::{Named, Parsed};
use crate::raw::{self, Patch};
use crate::xaxel::join;

/// Checks every parsed file of the tree.
pub(crate) fn check(parsed: &Parsed, diagnostics: &mut Diagnostics) {
    let mut shape = Shape { diagnostics, file: "factory.yaml".into() };
    shape.factory(&parsed.factory);
    for worker in &parsed.workers {
        shape.file = worker.file.clone();
        shape.worker(&worker.value);
    }
    for automation in &parsed.automations {
        shape.file = automation.file.clone();
        shape.automation(&automation.value);
    }
    for runner in &parsed.runners {
        shape.file = runner.file.clone();
        shape.runner(&runner.value);
    }
    for webhook in &parsed.webhooks {
        shape.file = webhook.file.clone();
        shape.webhook(&webhook.value);
    }
    for scorer in &parsed.scorers {
        shape.file = scorer.file.clone();
        shape.scorer(&scorer.value);
    }
    for suite in &parsed.suites {
        shape.file = suite.file.clone();
        shape.suite(&suite.value);
    }
    for (_, task) in &parsed.tasks {
        shape.file = task.file.clone();
        shape.task(task);
    }
}

struct Shape<'a> {
    diagnostics: &'a mut Diagnostics,
    file: String,
}

impl Shape<'_> {
    fn fail(&mut self, pointer: &str, subject: &str) {
        self.diagnostics.push(DiagnosticCode::Schema, Path::new(&self.file), pointer, subject);
    }

    fn require(&mut self, holds: bool, pointer: &str, subject: &str) {
        if !holds {
            self.fail(pointer, subject);
        }
    }

    fn unique<T: Ord + Clone>(&mut self, items: Option<&Vec<T>>, pointer: &str) {
        let Some(items) = items else { return };
        let distinct: BTreeSet<&T> = items.iter().collect();
        self.require(distinct.len() == items.len(), pointer, "items must be unique");
    }

    fn factory(&mut self, factory: &raw::Factory) {
        self.require(factory.schema_version == crate::SCHEMA_VERSION, "schemaVersion", "must be \"0.2.0\"");
        self.unique(factory.code_forges.as_ref(), "codeForges");
        self.unique(factory.secrets.as_ref(), "secrets");
        let repositories: Vec<_> = factory.repositories.iter().map(|r| format!("{r:?}")).collect();
        self.unique(Some(&repositories), "repositories");
        if let Some(integrations) = &factory.integrations {
            let kinds: Vec<_> = integrations.iter().map(|i| format!("{i:?}")).collect();
            self.unique(Some(&kinds), "integrations");
        }
        self.mcp_servers(factory.mcp_servers.as_ref(), "mcpServers");
        self.hooks(factory.hooks.as_ref(), "hooks");
        let defaults = &factory.worker_defaults;
        let one = defaults.model.is_some() != defaults.harness.is_some();
        self.require(one, "workerDefaults", "declare exactly one of model or harness");
        if let Some(harness) = &defaults.harness {
            self.harness_default(harness, "workerDefaults.harness");
        }
        self.mcp_servers(defaults.mcp_servers.as_ref(), "workerDefaults.mcpServers");
        self.hooks(defaults.hooks.as_ref(), "workerDefaults.hooks");
        if let Some(scorer) = &factory.scorer_defaults {
            self.mcp_servers(scorer.mcp_servers.as_ref(), "scorerDefaults.mcpServers");
        }
        if let Some(blueprint) = &factory.blueprint {
            self.blueprint(blueprint);
        }
    }

    fn harness_default(&mut self, harness: &raw::Harness, pointer: &str) {
        let kind_ok = matches!(&harness.kind, Patch::Set(kind) if !kind.trim().is_empty());
        self.require(kind_ok, &join(pointer, "type"), "a non-empty harness type is required");
        self.require(matches!(harness.model, Patch::Set(_)), &join(pointer, "model"), "a model string is required");
        if let Patch::Set(level) = &harness.reasoning_level {
            self.require(!level.trim().is_empty(), &join(pointer, "reasoningLevel"), "must not be empty");
        }
        self.auth(&harness.auth, &join(pointer, "auth"));
    }

    fn harness_override(&mut self, harness: &raw::Harness, pointer: &str) {
        let any = harness.kind.is_present()
            || matches!(harness.model, Patch::Set(_))
            || harness.reasoning_level.is_present()
            || harness.auth.is_present();
        self.require(any, pointer, "set at least one of type, model, reasoningLevel or auth");
        if let Patch::Set(kind) = &harness.kind {
            self.require(!kind.trim().is_empty(), &join(pointer, "type"), "must not be empty");
        }
        self.auth(&harness.auth, &join(pointer, "auth"));
    }

    fn auth(&mut self, auth: &Patch<raw::HarnessAuth>, pointer: &str) {
        let Patch::Set(auth) = auth else { return };
        match auth.source {
            None => self.fail(pointer, "source is required"),
            Some(raw::AuthSource::Secret) => {
                self.require(auth.secret_name.is_some(), pointer, "source secret needs secretName")
            }
            Some(raw::AuthSource::Environment) => {
                self.require(auth.secret_name.is_none(), pointer, "source environment takes no secretName")
            }
        }
    }

    fn mcp_servers(&mut self, servers: Option<&raw::McpServers>, pointer: &str) {
        let Some(servers) = servers else { return };
        for (name, server) in servers {
            let pointer = join(pointer, name.as_str());
            let exactly_one = server.command.is_some() != server.url.is_some();
            self.require(exactly_one, &pointer, "declare exactly one of command or url");
            if server.command.is_none() {
                self.require(server.args.is_none() && server.env.is_none(), &pointer, "args and env need a command");
            }
            if server.url.is_none() {
                self.require(server.headers.is_none(), &pointer, "headers need a url");
            }
            if let Some(url) = &server.url {
                self.require(is_http_url(url), &join(&pointer, "url"), "must be an http(s) URL with a host");
            }
        }
    }

    fn hooks(&mut self, hooks: Option<&Vec<raw::HookSource>>, pointer: &str) {
        for (index, hook) in hooks.into_iter().flatten().enumerate() {
            if hook.allow_deferred == Some(true) {
                let pointer = format!("{pointer}.{index}");
                self.require(hook.repository.is_some(), &pointer, "allowDeferred needs a repository");
            }
        }
    }

    fn blueprint(&mut self, blueprint: &raw::Blueprint) {
        let pointer = "blueprint";
        if let Some(reference) = &blueprint.extends {
            self.require(is_shared_ref(reference, 1), "blueprint.extends", "must look like warp/<name>@<selector>");
            let inline = blueprint.worker.is_some() || blueprint.start.is_some() || blueprint.stages.is_some();
            self.require(!inline, pointer, "extends excludes worker, start and stages");
            return;
        }
        let imports = blueprint.params.is_some()
            || blueprint.staffing.is_some()
            || blueprint.workers.is_some()
            || blueprint.gate_overrides.is_some();
        self.require(!imports, pointer, "params, staffing, workers and gateOverrides need extends");
        let complete = blueprint.worker.is_some() && blueprint.start.is_some() && blueprint.stages.is_some();
        self.require(complete, pointer, "an inline blueprint needs worker, start and stages");
        if let Some(stages) = &blueprint.stages {
            self.stages(stages, "blueprint.stages");
        }
    }

    fn stages(&mut self, stages: &indexmap::IndexMap<String, raw::Stage>, pointer: &str) {
        self.require(!stages.is_empty(), pointer, "at least one stage is required");
        // Bounded: nesting is limited by the file size, and the graph build
        // refuses depth past SCOPE_DEPTH_MAX.
        for (name, stage) in stages {
            let pointer = join(pointer, name);
            self.require(is_valid_stage_name(name), &pointer, "invalid stage name");
            self.stage(stage, &pointer);
        }
    }

    fn stage(&mut self, stage: &raw::Stage, pointer: &str) {
        if let Some(gates) = &stage.gates {
            self.require(!gates.is_empty(), &join(pointer, "gates"), "at least one gate when present");
        }
        if let Some(reference) = &stage.extends {
            self.require(is_shared_ref(reference, 1), &join(pointer, "extends"), "must look like warp/<name>@<selector>");
            let inline = stage.worker.is_some() || stage.prompt.is_some() || stage.start.is_some() || stage.stages.is_some();
            self.require(!inline, pointer, "extends excludes worker, prompt, start and stages");
            return;
        }
        let imports =
            stage.params.is_some() || stage.staffing.is_some() || stage.workers.is_some() || stage.gate_overrides.is_some();
        self.require(!imports, pointer, "params, staffing, workers and gateOverrides need extends");
        self.require(stage.worker.is_some(), pointer, "worker is required");
        let leaf = stage.prompt.is_some() && stage.start.is_none() && stage.stages.is_none();
        let scope = stage.prompt.is_none() && stage.start.is_some() && stage.stages.is_some();
        self.require(leaf || scope, pointer, "a stage has either a prompt, or start and stages");
        if let Some(stages) = &stage.stages {
            self.stages(stages, &join(pointer, "stages"));
        }
    }

    fn worker(&mut self, worker: &raw::Worker) {
        if let Some(reference) = &worker.extends {
            self.require(is_shared_ref(reference, 2), "extends", "must look like warp/<roster>/<name>@<selector>");
        }
        self.require(worker.params.is_none() || worker.extends.is_some(), "params", "params needs extends");
        let both = worker.model.is_present() && worker.harness.is_some();
        self.require(!both, "", "model and harness exclude each other");
        self.unique(worker.spawnable_by.as_ref(), "spawnableBy");
        if let Some(harness) = &worker.harness {
            self.harness_override(harness, "harness");
        }
        self.mcp_servers(worker.mcp_servers.as_ref(), "mcpServers");
        self.hooks(worker.hooks.as_ref(), "hooks");
    }

    fn automation(&mut self, automation: &raw::Automation) {
        let both = automation.model.is_present() && automation.harness.is_some();
        self.require(!both, "", "model and harness exclude each other");
        if automation.stage.is_some() {
            let overrides = automation.worker.is_some()
                || automation.model.is_present()
                || automation.harness.is_some()
                || automation.runner.is_present()
                || automation.secrets.is_some()
                || automation.mcp_servers.is_some()
                || automation.required_repos.is_some();
            self.require(!overrides, "stage", "a stage target takes no worker or per-run overrides");
        }
        if let Some(harness) = &automation.harness {
            self.harness_override(harness, "harness");
        }
        self.mcp_servers(automation.mcp_servers.as_ref(), "mcpServers");
        self.require(!automation.triggers.is_empty(), "triggers", "at least one trigger is required");
        for (index, trigger) in automation.triggers.iter().enumerate() {
            let pointer = format!("triggers.{index}");
            let scheduled = trigger.provider.as_str() == "schedule" && trigger.event.as_str() == "cron_fired";
            self.require(scheduled == trigger.schedule.is_some(), &pointer, "schedule/cron_fired, and only it, takes a schedule");
            if let Some(schedule) = &trigger.schedule {
                self.require(is_cron(schedule.cron.as_str()), &join(&pointer, "schedule.cron"), "not a cron expression");
            }
        }
    }

    fn runner(&mut self, runner: &raw::Runner) {
        if let Some(shape) = &runner.instance_shape {
            self.require(shape.vcpus >= 1 && shape.memory_gb >= 1, "instanceShape", "vcpus and memoryGb are at least 1");
        }
        let platform = runner.platform.as_ref();
        let os = platform.and_then(|p| p.os).unwrap_or(raw::Os::Linux);
        let linux = platform.is_some_and(|p| p.linux.is_some());
        let mac = platform.is_some_and(|p| p.mac.is_some());
        match os {
            raw::Os::Linux => self.require(linux && !mac, "platform", "a Linux runner needs platform.linux and no platform.mac"),
            raw::Os::Macos => self.require(!linux, "platform", "a macOS runner takes no platform.linux"),
            raw::Os::Windows => self.require(!linux && !mac, "platform", "a Windows runner takes no platform.linux or platform.mac"),
        }
    }

    fn webhook(&mut self, webhook: &raw::Webhook) {
        let signature = webhook.auth_mode == Some(raw::AuthMode::Signature);
        self.require(signature == webhook.signature_scheme.is_some(), "signatureScheme", "required with authMode signature, and only then");
    }

    fn scorer(&mut self, scorer: &raw::Scorer) {
        let targets = [scorer.workers.is_some(), scorer.stages.is_some(), scorer.scope_mode.is_some()];
        self.require(targets.iter().filter(|t| **t).count() == 1, "", "target exactly one of workers, stages or scopeMode");
        for (list, pointer) in [(&scorer.workers, "workers"), (&scorer.stages, "stages")] {
            if let Some(items) = list {
                self.require(!items.is_empty(), pointer, "at least one entry");
                self.unique(Some(items), pointer);
            }
        }
        self.require(scorer.labels.len() >= 2, "labels", "at least two labels");
        for (index, label) in scorer.labels.iter().enumerate() {
            self.require(is_unit(label.score), &format!("labels.{index}.score"), "must be between 0 and 1");
        }
        self.require(is_unit(scorer.passing_score), "passingScore", "must be between 0 and 1");
        if let Some(rate) = scorer.sampling_rate {
            self.require((0.0..=100.0).contains(&rate), "samplingRate", "must be between 0 and 100");
        }
        self.mcp_servers(scorer.mcp_servers.as_ref(), "mcpServers");
    }

    fn suite(&mut self, suite: &raw::Suite) {
        let targets = [suite.worker.is_some(), suite.stage.is_some(), suite.scope_mode.is_some()];
        self.require(targets.iter().filter(|t| **t).count() == 1, "", "target exactly one of worker, stage or scopeMode");
        if let Some(configurations) = &suite.configurations {
            self.require(!configurations.is_empty(), "configurations", "at least one configuration");
            for (index, configuration) in configurations.iter().enumerate() {
                for (inner, worker) in configuration.workers.iter().flatten().enumerate() {
                    let pointer = format!("configurations.{index}.workers.{inner}");
                    let one = worker.model.is_some() != worker.harness.is_some();
                    self.require(one, &pointer, "declare exactly one of model or harness");
                    if let Some(harness) = &worker.harness {
                        self.auth(&harness.auth, &join(&pointer, "harness.auth"));
                    }
                }
            }
        }
        self.unique(suite.tasks.as_ref(), "tasks");
    }

    fn task(&mut self, task: &Named<raw::Task>) {
        for (index, reference) in task.value.starting_repo_refs.iter().flatten().enumerate() {
            let pointer = format!("startingRepoRefs.{index}");
            self.require(is_pinned_ref(reference), &pointer, "must pin a repository to a 40-character commit SHA");
        }
    }
}

fn is_unit(value: f64) -> bool {
    (0.0..=1.0).contains(&value)
}

/// `^\s*[hH][tT][tT][pP][sS]?://[^/\s]+`
fn is_http_url(url: &str) -> bool {
    let rest = url.trim_start();
    let lower = rest.get(..8).unwrap_or(rest).to_ascii_lowercase();
    let after = if lower.starts_with("https://") {
        &rest[8..]
    } else if lower.starts_with("http://") {
        &rest[7..]
    } else {
        return false;
    };
    after.chars().next().is_some_and(|c| c != '/' && !c.is_whitespace())
}

/// `warp/<name>@<selector>` (depth 1) or `warp/<roster>/<name>@<selector>` (depth 2).
fn is_shared_ref(reference: &str, depth: usize) -> bool {
    let Some(rest) = reference.strip_prefix("warp/") else { return false };
    let Some((path, selector)) = rest.split_once('@') else { return false };
    let names: Vec<&str> = path.split('/').collect();
    let name_ok = |n: &str| {
        n.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    };
    let selector_ok = selector.chars().next().is_some_and(|c| !c.is_whitespace())
        && !selector.contains(['@', '\r', '\n']);
    names.len() == depth && names.iter().all(|n| name_ok(n)) && selector_ok
}

/// The spec's cron pattern: a macro, `@every <duration>`, or five fields.
fn is_cron(cron: &str) -> bool {
    let cron = cron.trim();
    const MACROS: [&str; 7] = ["@annually", "@yearly", "@monthly", "@weekly", "@daily", "@midnight", "@hourly"];
    if MACROS.contains(&cron) {
        return true;
    }
    if let Some(rest) = cron.strip_prefix("@every") {
        return rest.starts_with(char::is_whitespace) && rest.split_whitespace().count() == 1;
    }
    cron.split_whitespace().count() == 5
}

/// `forge:owner/repo@sha` or `{ codeForge, owner, repo, ref }`.
fn is_pinned_ref(reference: &serde_norway::Value) -> bool {
    let is_sha = |s: &str| s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit());
    let plain = |s: &str| !s.is_empty() && !s.contains(|c: char| c.is_whitespace() || "/:@".contains(c));
    match reference {
        serde_norway::Value::String(text) => {
            let Some((head, sha)) = text.rsplit_once('@') else { return false };
            let Some((forge, path)) = head.split_once(':') else { return false };
            let parts: Vec<&str> = path.split('/').collect();
            is_sha(sha) && plain(forge) && parts.len() >= 2 && parts.iter().all(|p| plain(p))
        }
        serde_norway::Value::Mapping(map) => {
            let field = |key: &str| map.get(key).and_then(|v| v.as_str());
            let known = ["codeForge", "owner", "repo", "ref"];
            let keys_ok = map.keys().all(|k| k.as_str().is_some_and(|k| known.contains(&k) || k.starts_with("x-")));
            let owner_ok = field("owner").is_some_and(|o| o.split('/').all(plain));
            keys_ok
                && field("codeForge").is_some_and(|f| !f.trim().is_empty())
                && owner_ok
                && field("repo").is_some_and(plain)
                && field("ref").is_some_and(is_sha)
        }
        _ => false,
    }
}
