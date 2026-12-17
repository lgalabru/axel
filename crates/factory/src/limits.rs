//! Every bound the loader enforces. A tree past one is refused with a
//! diagnostic naming it; it is never truncated and loaded.

/// Files read from one tree. Warp's largest example holds 22 files; this
/// bounds a mistaken root such as `~` long before it costs anything.
pub const TREE_FILES_MAX: u32 = 2048;

/// Directory depth below the root. The deepest spec path
/// (`benchmarks/<suite>/tasks/<task>.yaml`) is 4; skills nest a few more.
pub const TREE_DEPTH_MAX: u32 = 8;

/// Bytes in one file. A prompt is prose; anything larger is a mistake.
pub const FILE_BYTES_MAX: u64 = 256 * 1024;

/// Bytes in one automation prompt: equal to the schedules' `PROMPT_BYTES_MAX`
/// (`axel-store`), which will carry it once automations are armed.
pub const AUTOMATION_PROMPT_BYTES_MAX: usize = 64 * 1024;

/// Workers in one factory: equal to `TEAM_MEMBERS_MAX` (`axel-store`),
/// since a factory's workers become one team.
pub const WORKERS_MAX: u32 = 32;

/// Stages in one blueprint, nested scopes included: half of `axel-swarm`'s
/// `TASKS_MAX` (128), leaving room for revisits.
pub const STAGES_MAX: u32 = 64;

/// Nesting of blueprint scopes. Warp's deepest blueprint (`core`) nests 2;
/// 4 leaves room for one imported scope inside each.
pub const SCOPE_DEPTH_MAX: u32 = 4;

/// Outgoing edges of one stage. A model chooses among them; more is unreadable.
pub const EDGES_PER_STAGE_MAX: u32 = 16;

/// Gates on one stage. Each may block the owner.
pub const GATES_PER_STAGE_MAX: u32 = 8;

/// Automations in one factory. Each can spend unattended.
pub const AUTOMATIONS_MAX: u32 = 64;

/// Diagnostics kept for one load; past it, one "and N more" note.
pub const DIAGNOSTICS_MAX: u32 = 256;

/// Bytes in a factory handle: the team name rule (`TEAM_NAME_BYTES_MAX`).
pub const HANDLE_BYTES_MAX: usize = 64;

/// Ceilings for `x-axel.limits`, from `axel-swarm` (`STARTS_MAX`, `TASKS_MAX`).
pub const RUN_STARTS_MAX: u32 = 256;
pub const RUN_TRANSITIONS_MAX: u32 = 128;

/// One week: a run deadline past it is a typo, not a plan.
pub const RUN_DEADLINE_MINUTES_MAX: u32 = 7 * 24 * 60;

/// A spend allowance past this needs a deliberate code change, not a tree edit.
pub const BUDGET_USD_MAX: f64 = 1000.0;
