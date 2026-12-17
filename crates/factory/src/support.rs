//! What Axel honors of the spec (RFD 0011's support matrix), as a table the
//! binary prints with `check --json`, and the diagnostics it implies for one
//! tree. The table is the single source: the RFD and the future ADR quote it.
//!
//! The `behaviour` texts are documentation for tools reading `--json`, so
//! they stay English and are not translated.

use std::path::Path;

use serde::Serialize;

use crate::diagnostic::{DiagnosticCode, Diagnostics};
use crate::parse::Parsed;
use crate::raw::{self, Patch};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    /// Checked and acted on.
    Enforced,
    /// Turned into an Axel object or setting.
    Mapped,
    /// Accepted with no effect in a local runtime.
    Note,
    /// Valid, but Axel refuses to apply or run what declares it.
    Unsupported,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct SupportEntry {
    pub field: &'static str,
    pub level: Support,
    pub behaviour: &'static str,
}

const fn entry(field: &'static str, level: Support, behaviour: &'static str) -> SupportEntry {
    SupportEntry { field, level, behaviour }
}

pub const SUPPORT: &[SupportEntry] = &[
    entry("schemaVersion", Support::Enforced, "\"0.2.0\", and Warp's \"v1alpha1\" through its measured renames"),
    entry("name, description", Support::Mapped, "display name; the handle is x-axel.handle or the slugged name"),
    entry("repositories, requiredRepos", Support::Mapped, "clones under the factory's repos/"),
    entry("codeForges, integrations", Support::Note, "no forge or chat integration is contacted"),
    entry("workerDefaults, model, harness", Support::Mapped, "the agent's harness, model and effort"),
    entry("workerRole", Support::Mapped, "foreman becomes the team lead; other roles are roster text"),
    entry("spawnableBy", Support::Unsupported, "team reach cannot express per-worker allowlists yet"),
    entry("skills", Support::Mapped, "team and agent skills; a worker's skill wins on a name clash"),
    entry("secrets", Support::Mapped, "names only, bound on this machine"),
    entry("mcpServers (command)", Support::Mapped, "stdio servers passed to the session"),
    entry("mcpServers (url)", Support::Unsupported, "only stdio servers are passed"),
    entry("networkPolicy", Support::Unsupported, "Axel cannot restrict egress"),
    entry("hooks", Support::Unsupported, "no hook format can be enforced yet"),
    entry("cloudProviders", Support::Note, "sessions use this machine's credentials"),
    entry("runners", Support::Mapped, "each runner is bound to a Rex host"),
    entry("runner platform, instanceShape, setupCommands", Support::Note, "the bound host stands in"),
    entry("runner capabilities.computerUse", Support::Unsupported, "not provided"),
    entry("blueprint (inline)", Support::Mapped, "the blueprint runner"),
    entry("extends", Support::Unsupported, "shared components are not resolved yet"),
    entry("automations (schedule)", Support::Mapped, "Axel schedules"),
    entry("automations (event triggers)", Support::Note, "declared, not armed"),
    entry("webhooks, scorers, benchmarks", Support::Note, "validated, not run"),
    entry("x-axel", Support::Enforced, "Axel's limits, autonomy, mode, next chooser and spend allowance"),
];

/// Reports what this tree declares that Axel cannot honor or ignores.
pub(crate) fn check(parsed: &Parsed, diagnostics: &mut Diagnostics) {
    let factory = &parsed.factory;
    let file = "factory.yaml";
    for (present, field) in [
        (factory.code_forges.is_some(), "codeForges"),
        (factory.integrations.is_some(), "integrations"),
        (factory.cloud_providers.is_some(), "cloudProviders"),
    ] {
        if present {
            diagnostics.push(DiagnosticCode::NotApplied, Path::new(file), field, field);
        }
    }
    hooks(factory.hooks.as_ref(), file, "hooks", diagnostics);
    hooks(factory.worker_defaults.hooks.as_ref(), file, "workerDefaults.hooks", diagnostics);
    network(&factory.network_policy, file, diagnostics);
    mcp(factory.mcp_servers.as_ref(), file, "mcpServers", diagnostics);
    mcp(factory.worker_defaults.mcp_servers.as_ref(), file, "workerDefaults.mcpServers", diagnostics);
    for worker in &parsed.workers {
        let raw = &worker.value;
        if raw.extends.is_some() {
            diagnostics.push(DiagnosticCode::Extends, Path::new(&worker.file), "extends", &worker.name);
        }
        hooks(raw.hooks.as_ref(), &worker.file, "hooks", diagnostics);
        network(&raw.network_policy, &worker.file, diagnostics);
        mcp(raw.mcp_servers.as_ref(), &worker.file, "mcpServers", diagnostics);
    }
    for automation in &parsed.automations {
        mcp(automation.value.mcp_servers.as_ref(), &automation.file, "mcpServers", diagnostics);
        let events = automation.value.triggers.iter().any(|t| t.schedule.is_none());
        if events {
            diagnostics.push(DiagnosticCode::NotApplied, Path::new(&automation.file), "triggers", "event triggers");
        }
    }
    runners(parsed, diagnostics);
    for (count, kind) in [
        (parsed.webhooks.len(), "webhooks/"),
        (parsed.scorers.len(), "scorers/"),
        (parsed.suites.len(), "benchmarks/"),
    ] {
        if count > 0 {
            let subject = format!("{kind} ({count})");
            diagnostics.push(DiagnosticCode::NotApplied, Path::new(""), "", &subject);
        }
    }
}

fn runners(parsed: &Parsed, diagnostics: &mut Diagnostics) {
    for runner in &parsed.runners {
        let raw = &runner.value;
        let file = Path::new(&runner.file);
        if raw.capabilities.as_ref().and_then(|c| c.computer_use) == Some(true) {
            diagnostics.push(DiagnosticCode::ComputerUse, file, "capabilities.computerUse", &runner.name);
        }
        if raw.platform.is_some() || raw.instance_shape.is_some() || raw.setup_commands.is_some() {
            diagnostics.push(DiagnosticCode::NotApplied, file, "", "platform, instanceShape, setupCommands");
        }
    }
}

fn hooks(hooks: Option<&Vec<raw::HookSource>>, file: &str, pointer: &str, diagnostics: &mut Diagnostics) {
    if hooks.is_some_and(|h| !h.is_empty()) {
        diagnostics.push(DiagnosticCode::Hooks, Path::new(file), pointer, pointer);
    }
}

fn network(policy: &Patch<raw::NetworkPolicy>, file: &str, diagnostics: &mut Diagnostics) {
    if matches!(policy, Patch::Set(_)) {
        diagnostics.push(DiagnosticCode::NetworkPolicy, Path::new(file), "networkPolicy", "networkPolicy");
    }
}

fn mcp(servers: Option<&raw::McpServers>, file: &str, pointer: &str, diagnostics: &mut Diagnostics) {
    for (name, server) in servers.into_iter().flatten() {
        if server.url.is_some() {
            let pointer = format!("{pointer}.{name}");
            diagnostics.push(DiagnosticCode::McpUrl, Path::new(file), &pointer, name.as_str());
        }
    }
}
