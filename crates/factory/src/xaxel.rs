//! `x-axel`: Axel's own policy inside a tree (RFD 0011). Strict: an unknown
//! key is an error, so a typo cannot silently drop a limit.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::blueprint::NextChooser;
use crate::diagnostic::{DiagnosticCode, Diagnostics};
use crate::limits::{BUDGET_USD_MAX, HANDLE_BYTES_MAX, RUN_DEADLINE_MINUTES_MAX, RUN_STARTS_MAX, RUN_TRANSITIONS_MAX};
use crate::raw::Extensions;

/// How much an agent may do unattended. The same set as `axel-store`'s
/// `RuntimeMode`; the binary's tests hold the two equal, since this crate
/// does not depend on the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Autopilot,
    Edits,
    Supervised,
    Plan,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Autopilot, Mode::Edits, Mode::Supervised, Mode::Plan];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Autopilot => "autopilot",
            Mode::Edits => "edits",
            Mode::Supervised => "supervised",
            Mode::Plan => "plan",
        }
    }
}

/// Limits for one run of the factory's blueprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct FactoryLimits {
    /// Sessions working at once (not waiting).
    pub workers_active_max: u32,
    /// Sessions started over the whole run.
    pub starts_max: u32,
    /// Entries into any one stage.
    pub stage_visits_max: u32,
    /// Edges followed over the whole run.
    pub transitions_max: u32,
    pub deadline_minutes: u32,
}

impl Default for FactoryLimits {
    fn default() -> Self {
        FactoryLimits { workers_active_max: 2, starts_max: 32, stage_visits_max: 3, transitions_max: 64, deadline_minutes: 1440 }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FactoryPolicy {
    pub handle: Option<String>,
    #[serde(default)]
    pub limits: FactoryLimits,
    #[serde(default)]
    pub autonomy: Autonomy,
}

/// How far the foreman may go with follow-up work it finds while reading
/// workers' reports (RFD 0011, "Foreman autonomy").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Autonomy {
    /// It proposes follow-up work items; each starts only once the owner
    /// accepts it.
    #[default]
    Propose,
    /// It writes and dispatches follow-up work items itself, within the
    /// factory's limits and allowance. Gates still stop for the owner.
    Dispatch,
}

impl Autonomy {
    pub fn as_str(self) -> &'static str {
        match self {
            Autonomy::Propose => "propose",
            Autonomy::Dispatch => "dispatch",
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WorkerPolicy {
    pub mode: Option<Mode>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BlueprintPolicy {
    pub next: Option<NextChooser>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StagePolicy {
    pub visits_max: Option<u32>,
    pub next: Option<NextChooser>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AutomationPolicy {
    pub budget_usd: Option<f64>,
}

/// Reads `x-axel` from an object's extensions; the default when absent.
pub(crate) fn read<T: Default + for<'de> Deserialize<'de>>(
    ext: &Extensions,
    file: &str,
    pointer: &str,
    diagnostics: &mut Diagnostics,
) -> T {
    let Some(value) = ext.get("x-axel") else { return T::default() };
    match serde_norway::from_value::<T>(value.clone()) {
        Ok(policy) => policy,
        Err(error) => {
            let pointer = join(pointer, "x-axel");
            diagnostics.push(DiagnosticCode::XAxel, Path::new(file), &pointer, &error.to_string());
            T::default()
        }
    }
}

/// Checks the bounds `serde` cannot express.
pub(crate) fn check_factory(policy: &FactoryPolicy, diagnostics: &mut Diagnostics) {
    let file = Path::new("factory.yaml");
    if let Some(handle) = &policy.handle
        && !is_valid_handle(handle)
    {
        let subject = format!("handle {handle:?}: letters, digits, - and _, at most {HANDLE_BYTES_MAX} bytes");
        diagnostics.push(DiagnosticCode::XAxel, file, "x-axel.handle", &subject);
    }
    let limits = &policy.limits;
    let checks = [
        ("workersActiveMax", limits.workers_active_max, limits.starts_max),
        ("startsMax", limits.starts_max, RUN_STARTS_MAX),
        ("stageVisitsMax", limits.stage_visits_max, limits.transitions_max),
        ("transitionsMax", limits.transitions_max, RUN_TRANSITIONS_MAX),
        ("deadlineMinutes", limits.deadline_minutes, RUN_DEADLINE_MINUTES_MAX),
    ];
    for (name, value, ceiling) in checks {
        if value == 0 || value > ceiling {
            let subject = format!("limits.{name} = {value}: must be between 1 and {ceiling}");
            diagnostics.push(DiagnosticCode::XAxel, file, &format!("x-axel.limits.{name}"), &subject);
        }
    }
}

pub(crate) fn check_budget(budget: Option<f64>, file: &str, diagnostics: &mut Diagnostics) {
    if let Some(budget) = budget
        && !(budget > 0.0 && budget <= BUDGET_USD_MAX)
    {
        let subject = format!("budgetUsd = {budget}: must be above 0 and at most {BUDGET_USD_MAX}");
        diagnostics.push(DiagnosticCode::XAxel, Path::new(file), "x-axel.budgetUsd", &subject);
    }
}

pub(crate) fn check_visits(visits: Option<u32>, limits: &FactoryLimits, pointer: &str, diagnostics: &mut Diagnostics) {
    if let Some(visits) = visits
        && (visits == 0 || visits > limits.transitions_max)
    {
        let subject = format!("visitsMax = {visits}: must be between 1 and {}", limits.transitions_max);
        diagnostics.push(DiagnosticCode::XAxel, Path::new("factory.yaml"), pointer, &subject);
    }
}

/// The team-name rule: letters, digits, `-` and `_`, at most 64 bytes.
pub fn is_valid_handle(handle: &str) -> bool {
    !handle.is_empty()
        && handle.len() <= HANDLE_BYTES_MAX
        && handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A handle from a display name: lower case, runs of other characters as `-`.
pub(crate) fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut slug = out.trim_end_matches('-').to_string();
    slug.truncate(HANDLE_BYTES_MAX);
    if slug.is_empty() { "factory".to_string() } else { slug }
}

pub(crate) fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() { key.to_string() } else { format!("{prefix}.{key}") }
}
