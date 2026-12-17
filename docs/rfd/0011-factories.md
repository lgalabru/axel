# RFD 0011: Factories: Axel as a local runtime for the Open Factory Spec

State: discussion
Authors: Ludo, fable  ·  Started: 2026-12-16

## Problem

The owner wants to run a *software factory*: a declared set of workers, skills,
a staged workflow with human gates, and triggers, kept in a git folder and
reused across repositories. Warp published a file format for exactly that, the
[Open Factory Spec](https://github.com/warpdotdev/open-factory-spec) (v0.2.0,
MIT), with hosted Warp Factories as its only runtime.

Axel already has most of the runtime parts, built one at a time and wired by
hand: agent profiles (ADR 0012), teams with a lead, shared skills and reach
(RFD 0005, shipped), scheduled work (RFD 0006, shipped), a bounded local run
controller (ADR 0013, `axel-swarm`), child threads, and questions that block a
thread until the owner answers. What it lacks is one declaration that ties them
together, and a runner that walks a staged workflow.

The question this RFD asks: **can a factory tree be the source from which
Axel's existing objects are generated, with one new runtime piece (a blueprint
runner), so that Axel is a conforming local runtime for a stated subset of the
spec?** It proposes how, in phases with acceptance gates. Nothing here is built.
Commands, records and types below are proposals until they land in
`CONTRACTS.md`.

### Goals

1. `axel factory check` tells the owner, for any factory tree, what is valid,
   what Axel will honor, and what it refuses, before anything runs.
2. `axel factory apply` turns a tree into profiles, one team, skills and
   schedules, and keeps them in step with the tree on every later apply.
3. `axel factory run` drives a blueprint on a thread: stages, child runs,
   transitions and gates, under finite limits and a spend allowance.
4. Every transition and gate answer is in the signed log, attributable to the
   agent or the owner that made it.
5. No second system: a factory worker *is* an Axel agent profile, a gate *is*
   an Axel question, a scheduled automation *is* an Axel schedule.

### Non-goals

- A cloud runtime, Docker sandboxes, or network egress enforcement.
- Verified code promotion. That stays RFD 0002; a factory run produces work on
  branches and a report, not an accepted integration candidate.
- Running scorers or benchmarks (parsed and validated only).
- Being a Warp-compatible host for `warp/...` shared components in the first
  four phases.
- Replacing `axel team`, `axel schedule` or `axel swarm`. They stay usable by
  hand.

## Sketch

### Vocabulary

| Factory spec | Axel | Exists today |
|---|---|---|
| Factory | a registered factory (new owner record) that owns one team | no |
| Worker (`workers/<name>/worker.md`) | a shared agent profile named by the worker, a member of the factory's team; the factory supplies its settings at launch | profiles yes, per-team settings no |
| Foreman | the team's lead | yes |
| `skills/**`, `workers/<name>/skills/**` | team skills, agent skills | yes |
| `repositories`, `requiredRepos` | clones under `<factory>/repos/`, worktrees under `<factory>/worktrees/` | projects yes, this layout no |
| Blueprint, stage, scope | a factory run on a thread; stage visits; child threads | **no** |
| Child run | a managed session admitted through `axel-swarm` | controller yes, this use no |
| Transition (`to`, `when`) | a typed, validated tool call recorded in the log | **no** |
| Gate | a question (kind 12) only the owner can answer (kind 13) | question path yes |
| Automation, schedule trigger | `axel schedule` (kind 124) | yes, no cron form |
| Automation, event trigger | an entry point an external sender calls | no |
| Runner | a Rex host (`local`, `mini`), chosen in local bindings | hosts yes |
| Secrets, MCP servers | names bound locally; passed at launch through `HostConfig` | yes, not exposed by `LaunchOptions` |
| Scorers, benchmarks, webhooks | validated, not run | no |

### Three layers

```
factory tree (git)          portable, declared by the spec
      │  load → resolve → validate
      ▼
EffectiveFactory + digest   pure value, typed, no I/O after the read
      │
      ├── plan/apply ──▶ profiles (122), team (123), schedules (124), factory record (125)
      │                  the static half; useful with no blueprint
      │
      └── run ─────────▶ blueprint reducer + axel-swarm admission + managed sessions
                         the dynamic half; one controller per run
```

Two inputs are kept apart on purpose:

- **The tree** is portable and may belong to someone else. Axel-specific
  *policy* that should travel with it (limits, runtime mode) goes under the
  spec's extension prefix, `x-axel`.
- **Bindings** are facts about this machine and this owner: which Rex host
  stands in for a runner, which harness and model a Warp model name means,
  where a secret comes from. They live in `<factory>/local/bindings.yaml`,
  which is gitignored and never replicated. Repository paths are not
  bindings: the layout fixes them (see "On disk").

### On disk: one directory per factory

Ruled by the owner on 2026-12-17. Everything a factory needs on a machine
lives under one directory, and every directory under a configured root is a
factory:

```
~/Coding/factories/                  factories_root, set in Axel's config
├── scarce/                          a git repo: the factory definition
│   ├── factory.yaml                 ┐
│   ├── workers/ stages/ skills/     │ committed: the spec tree
│   ├── automations/                 ┘
│   ├── .gitignore                   ignores repos/, worktrees/, local/
│   ├── repos/<name>/                clones of the repositories factory.yaml lists
│   ├── worktrees/<thread>-<agent>/  made by Axel for threads and runs
│   └── local/bindings.yaml          this machine only
└── solana-foundation/               same shape
```

- **Discovery, no registration.** A directory under `factories_root` holding
  a `factory.yaml` is a factory; its directory name is its handle. A new
  factory is `mkdir` plus `factory.yaml`. Loading the root is bounded by
  `FACTORIES_MAX = 32` (equal to `WORKERS_MAX`; a root with more is a mistake).
- **Membership follows from the layout.** A repository belongs to the factory
  whose `repos/` holds it, so it cannot belong to two. `factory.yaml` stays
  the source of truth: `check` flags a clone in `repos/` that `repositories`
  does not list, and a listed repository with no clone. A repository's
  GitHub owner plays no part (`lgalabru/codama-renderers-python` lives in
  `solana-foundation/repos/`).
- **`axel factory sync HANDLE`** clones each listed repository missing from
  `repos/` and writes a `local/bindings.yaml` skeleton naming every unbound
  name. It never deletes a clone.
- **`axel factory adopt DIR HANDLE`** moves an existing checkout into
  `repos/`. It refuses when the checkout has uncommitted changes, stashes,
  unpushed branches or linked worktrees, or when its remote is not listed by
  the factory, so a move never loses work. Each existing duplicate checkout
  (`axel`, `axel-main`, `axel-next`, …) is adopted once and the rest become
  worktrees or are removed by the owner.
- **Worktrees are per factory.** A thread on a factory repository gets its
  worktree under that factory's `worktrees/`. Repositories outside every
  factory keep today's `AXEL_HOME/worktrees/`. Today that path is built in
  three places (`paths::worktrees_dir()` and two hand-built joins in
  `cmd/host.rs`); they become one function of the project.
- **The tree is always where its repositories are.** Any machine that can work
  on a factory repository has the factory checkout around it, so launch reads
  worker settings and skills from disk and no device needs the effective
  factory replicated.
- **The loader skips `repos/`, `worktrees/` and `local/` by name**, before
  counting files against `TREE_FILES_MAX`; one clone alone would exceed it.

Repositories are not modified: Axel writes nothing into them. A repository
may override factory settings in its `AXEL.md` frontmatter (see "Layering").

### The loader: `axel-factory` (new crate, pure)

Depends on `serde`, `serde_norway` (already in the workspace for `AXEL.md`),
`serde_json`, `thiserror`, and `sha2` (SHA-256, as `axel-inbox` hashes envelope ids). It does not
depend on `axel-store`, `axel-acp` or `axel`. It makes no network or model
call and starts no process.

Pipeline, each step a function with a typed input and output:

1. **Read** the tree under a root, bounded (limits below), skipping
   `repos/`, `worktrees/` and `local/`. Symlinks are not followed. Files outside the spec's layout (§2) are ignored, except that an
   unknown file directly under a known resource directory is a note.
2. **Parse** YAML files and Markdown frontmatter into raw types that mirror the
   0.2.0 schemas: unknown keys rejected, `x-*` keys kept, duplicate mapping
   keys rejected (spec §3). `serde_norway` rejects a duplicate only for a
   known struct field or when the target is its own `Mapping`; a repeated
   `x-*` key or a key inside a free map passes. So parse each file to a
   `serde_norway::Mapping` first (which refuses duplicates at every level),
   then deserialize the typed value from it, and test both paths. Reuse `axel-config`'s frontmatter split
   rather than writing a second one; move it to a shared place if the
   dependency direction requires.
3. **Resolve** inheritance (§4): `workerDefaults` → worker → automation;
   `null` inherits or clears per field; lists and maps replace; `requiredRepos`
   on an automation adds; `model` and `harness` are exclusive. Shared
   components (`extends`) are refused in phases 1 to 4 (see the support matrix).
4. **Validate** the cross-file rules of §5. The complete list is the test plan:
   one effective foreman; root scope staffed by it; stage names globally
   unique and not `start`, `end` or `foreman`; `start.to` targets siblings and
   never `end`; `to` targets siblings or `end`; `end` reachable from `start` in
   every scope; worker containment across nested scopes acyclic; the foreman
   not staffed in a nested scope; `spawnableBy` absent when a blueprint exists
   and naming existing workers otherwise; every `requiredRepos` entry declared;
   every `runner` has its file; automation targets exist and stage targets
   carry no overrides; one unnamed inline schedule at most; stage prompt files
   exist inside the root; scorer and benchmark rules of §5.7 and §5.8.
5. **Emit** an `EffectiveFactory` and a list of diagnostics. The digest is the
   hash of a canonical encoding of the effective factory, including the bytes
   of every prompt and every file under the skill directories, so that any
   change that could alter behaviour changes the digest.

Closed sets are enums from the first parse onward: `WorkerRole`, `EdgeTarget
{ Stage(StageId), End }`, `StageBody { Leaf, Scope }`, `TriggerSource
{ Schedule, Event }`, `Severity`, `DiagnosticCode`, `Support`. Stage and worker
names become small integer ids once resolved; strings appear only at the edges.

Hand-written serde types are the implementation. The upstream JSON Schemas are
the oracle: a test validates every fixture against them with a JSON Schema
crate as a **dev-dependency only**, and fails when our types accept what the
schema rejects or the reverse. This keeps the shipped binary free of the
dependency while catching drift.

Limits, each a named constant with its reason in a comment:

| Constant | Value | Where it comes from |
|---|---|---|
| `TREE_FILES_MAX` | 2048 | Warp's largest example is far below; bounds a mistaken root such as `~` |
| `TREE_DEPTH_MAX` | 8 | deepest spec path is 4; skills nest a few more |
| `FILE_BYTES_MAX` | 262 144 | a prompt is prose; anything larger is a mistake |
| `AUTOMATION_PROMPT_BYTES_MAX` | 65 536 | equals `PROMPT_BYTES_MAX` of schedules, which carry it |
| `WORKERS_MAX` | 32 | equals `TEAM_MEMBERS_MAX`, since workers become one team |
| `STAGES_MAX` | 64 | half of `axel-swarm`'s `TASKS_MAX` (128), leaving room for revisits |
| `SCOPE_DEPTH_MAX` | 4 | Warp's deepest blueprint nests 2 scopes (`core`: root, `work`); 4 leaves room for one imported scope inside each. `axel-swarm` has no nesting bound to borrow: its CLI fixes `depth_max` at 1 |
| `EDGES_PER_STAGE_MAX` | 16 | a model chooses among them; more is unreadable |
| `GATES_PER_STAGE_MAX` | 8 | each may block the owner |
| `AUTOMATIONS_MAX` | 64 | each can spend unattended |
| `DIAGNOSTICS_MAX` | 256 | then one "and N more" entry |

A tree past a limit is refused with a diagnostic naming the limit; it is never
truncated and loaded.

#### Diagnostics

```rust
pub enum Severity { Error, Unsupported, Note }
pub struct Diagnostic { pub severity: Severity, pub code: DiagnosticCode,
    pub file: PathBuf, pub pointer: String /* YAML path, "" for the file */, pub message: String }
```

- **Error**: the tree violates the spec. Nothing can be applied or run.
- **Unsupported**: valid, but Axel cannot honor it. The affected worker,
  automation or the whole factory (when declared at the root) cannot be applied
  or run. Never downgraded by a flag.
- **Note**: valid, has no effect in a local runtime, and skipping it cannot make
  a run less safe than the owner's ordinary Axel sessions.

`DiagnosticCode` is one closed enum; each code has one test that triggers it.
Exit status of `check`: 0 with no Error and no Unsupported, 1 with any
Unsupported and no Error, 2 with any Error.

#### Support matrix (spec 0.2.0)

| Field | Level | Behaviour |
|---|---|---|
| `schemaVersion` | enforced | `"0.2.0"` only. Anything else is an Error naming the versions we read |
| `name`, `description` | mapped | display name; the handle is `x-axel.handle` or the slugged name |
| `repositories`, `deferred`, `requiredRepos` | mapped | bound to local directories; deferred ones attach only when required |
| `codeForges`, `integrations` | note | no forge or chat integration is contacted by Axel |
| `workerDefaults`, worker `model`/`harness` | mapped | to profile harness, model and effort through bindings |
| `harness.auth` | mapped | `environment` is the default; `secret` needs a bound secret |
| `workerRole` | mapped | `foreman` becomes the lead; every other role is roster text |
| `spawnableBy` omitted | mapped | team reach `lead` |
| `spawnableBy` present | unsupported | needs per-instance reach lists; add when a real factory needs it |
| `skills/**`, worker skills | mapped | team and agent skill sources; the worker's wins on a name clash |
| `secrets` | mapped | names only; each must be bound, else Unsupported for that worker |
| `mcpServers` | mapped | `HostConfig.mcp_servers` already carries per-session stdio servers; `LaunchOptions` must gain a field to pass them. Non-stdio transports are Unsupported |
| `networkPolicy` non-null | unsupported | Axel cannot restrict egress; the spec forbids pretending |
| `hooks` | unsupported | spec §4 requires rejecting formats a runtime cannot enforce |
| `cloudProviders` | note | no federation; sessions use this machine's ambient credentials |
| `runners/*.yaml` | mapped | each used runner must be bound to a Rex host |
| runner `dockerImage`, `instanceShape`, `setupCommands` | note | not applied; the bound host stands in |
| runner `platform.os`/`arch` | enforced | mismatch with the bound host, when known, is Unsupported |
| runner `capabilities.computerUse: true` | unsupported | |
| `blueprint` inline | mapped | the runner below |
| `blueprint.extends`, stage `extends`, worker `extends` | unsupported | until phase 5 |
| automation, `schedule` trigger | mapped | cron subset below; the rest Unsupported |
| automation, other triggers | note until phase 5 | declared, not armed |
| `webhooks`, `scorers`, `benchmarks` | note | validated against §5.6 to §5.8, not run |

`check` prints one fixed line first: Axel runs harnesses as the owner's user
and is not a sandbox (the same statement RFD 0002 makes). The matrix lives in
the owning ADR once adopted and is generated from the code's own table in
`check --json`, so the document and the binary cannot disagree.

#### `x-axel` (portable Axel policy inside the tree)

Strict: an unknown key under `x-axel` is an Error, so a typo cannot silently
drop a limit.

```yaml
# factory.yaml
x-axel:
  handle: acme                 # letters, digits, - and _; at most 64 bytes (team name rule)
  autonomy: propose            # or dispatch; see "Foreman autonomy"
  limits:
    workersActiveMax: 2        # concurrent sessions that are not waiting
    startsMax: 32              # sessions started over the whole run
    stageVisitsMax: 3          # entries into any one stage
    transitionsMax: 64         # edges followed over the whole run
    deadlineMinutes: 1440
```

```yaml
# worker.md frontmatter            # a blueprint stage                # automation.md frontmatter
x-axel:                            x-axel:                            x-axel:
  mode: <an Axel runtime mode>       visitsMax: 5                       budgetUsd: 5
                                     next: owner
```

`next` says who picks a stage's outgoing edge when it has more than one:
`agent` (the scope's worker, through `stage_transition`) or `owner` (a
question listing the declared edges, with the worker's recommendation and
reason). It is a closed enum, `NextChooser { Agent, Owner }`. The blueprint
root's `x-axel.next` sets the default for every stage (default `agent`); a
stage's own value wins; a project may override either (D6). An unconditional
edge needs no choice and ignores `next`.

Defaults are the values shown. Hard ceilings are `axel-swarm`'s (`STARTS_MAX`
256, `TASKS_MAX` 128). A spend allowance has no default anywhere: a run or an
armed automation without one is refused.

#### Bindings (this machine, never replicated)

```yaml
# ~/Coding/factories/acme/local/bindings.yaml
harnessDefault: claude            # what the `model:` shorthand selects
harnesses: { claude-code: claude } # spec harness type → Axel HarnessKind
models:    { auto: "", gpt-6-1-sol-high: <a model this owner can use> }   # "" = harness default
runners:   { linux-standard: local, macos-build: mini }
secrets:   { GITHUB_TOKEN: env:GITHUB_TOKEN }
```

`axel factory sync` writes a skeleton listing every name the tree uses, each
unbound. `check` needs no bindings. `apply` needs every harness and model the
effective workers use. `run` needs the repositories cloned under `repos/`,
and the runners and secrets of the workers it can reach. A missing binding is reported by name; nothing is guessed.
A model name absent from `models` is passed through unchanged.

### Apply: the static half

`plan` is a pure function `(EffectiveFactory, Bindings, current store state) →
Vec<Change>`; `apply` executes the changes and signs them. `Change` is an enum:
`CreateProfile`, `UpdateProfile`, `ArchiveProfile`, `CreateTeam`, `UpdateTeam`,
`AddSchedule`, `CancelSchedule`, `RecordFactory`.

- **Profiles are shared agents (D3).** Worker `<w>` maps to the profile named
  `<w>`: `workers/foreman/` in both `scarce` and `solana-foundation` is the one
  `@foreman`, with one key and one history. Apply creates the profile when it
  does not exist and never rewrites an existing one. What differs per factory
  (prompt body, model, harness, effort, worker skills, `x-axel.mode`) is not
  stored on the profile: launch reads it from the factory of the thread's
  project and applies it over the profile's own settings for that session.
  A worker that truly differs gets a different directory name, and so a
  different agent.
- **Team.** One team named `<h>`: every worker a member with its `workerRole`
  as role text, the foreman as lead, the tree's `skills/` as its skill source,
  reach `lead`. Axel still never routes by role. A profile may be a member of
  several factory teams; launch installs the skills of **only** the team whose
  factory owns the thread's project. Today `install_skills` merges every team
  of the profile, which would leak one factory's skills into the other; that
  changes in phase 2.
- **Schedules.** One `ScheduleSpec` per supported schedule trigger of an
  enabled automation: recipient the target worker's instance (the foreman by
  default), a new thread per run titled with the automation's display name, the
  body as prompt, this machine as firing device. Phase 2 arms schedules only
  for factories without a blueprint; see "Automations".
- **Factory record.** New owner record, kind 125 `factory`, tag
  `["d", factory_id]`, latest `(created_at, id)` wins, signed like kinds 122 to
  124. Content: `{factory_id, handle, name, digest, schema_version, applied_at,
  team_id, workers: [{worker, profile_id}], schedules: [{automation, trigger,
  schedule_id}], archived}`. This record is the one place that says which
  objects a factory owns; profiles and teams gain no new field.

Rules the implementation must hold:

- **Idempotent.** Applying an unchanged tree produces zero changes and signs
  nothing. Assert it in a test by applying twice and comparing the log length.
- **Tree wins for what the factory owns:** its team, schedules and record.
  The next apply overwrites hand edits to them; `plan` shows them as drift
  first, and `axel team edit` on an owned team prints which factory owns it.
  Shared profiles are not owned by any factory and are never overwritten.
- **Renames are path moves** (spec §2). A worker directory that disappears
  removes that member from the team; a new one adds a member, creating the
  profile if needed. Apply never guesses that one became the other.
- **No orphan.** `axel factory rm` archives the team, cancels the schedules
  and marks the record archived; profiles stay, since other factories or
  plain threads may use them. It refuses while a run is active, and it never
  touches `repos/` or `worktrees/`.
- **All or nothing per apply.** Compute every change, check every limit and
  binding, then write. A failure part-way leaves the previous record in place
  and reports which changes landed; the next apply converges.
- Applying needs the owner key, as `axel team` and `axel schedule` do. An agent
  cannot apply a factory.

### Run: the blueprint runner

`axel factory run start HANDLE "request" --budget-usd N [--project DIR]… [--stage S]`
creates an ordinary thread whose first participant is the foreman, pins the
run to the factory digest, this machine as controller environment, the limits
and the allowance, and starts a detached controller, in the way
`axel swarm start` does. A run is an execution record that belongs to a thread
(ADR 0006); it is not a new primitive beside threads.

Factory runs need the managed (ACP) runtime, asked for as a capability (ADR
0007). A worker whose harness has no ACP adapter makes `run start` refuse,
naming the worker. Nothing is typed into a terminal.

#### Who decides what

The spec has the scope's worker judge natural-language conditions. ADR 0013
keeps topology in prompts, RFD 0005 forbids routing by role, and RFD 0002
keeps model calls out of scheduling code. The design that holds all three:
**the worker proposes, the controller disposes.** The model picks among edges
the tree declared, through a typed tool; code checks the pick against the graph
and the limits, then records it. The controller never reads prose to decide
anything, and a worker's chat message never moves a run.

| Decision | Made by | Enforced by the controller |
|---|---|---|
| Which entry edge of a scope | the scope's worker | target is a declared `start.to` stage |
| Is the stage's work done, with what outputs | the stage's worker | a report exists; every gate has a verdict |
| Does a conditional gate open | the stage's worker | verdict present for each declared gate |
| A gate's answer | **the owner only** | signer resolves to the owner principal, never an agent |
| Which outgoing edge | the scope's worker, or the owner where the stage sets `next: owner` | target is a declared `to` of that stage; an owner choice is accepted only from the owner principal; limits remain |
| Unconditional edge (`to: name`) | nobody | followed by code, no model turn |
| Forcing a transition, retry, cancel | **the owner only** | typed owner command |

#### The stage protocol (three MCP tools)

The Axel MCP server offers these only to a session that belongs to a factory
run, and each call is checked against the caller's session identity.

```
stage_report     { outputs: string, gates: [{ gate: string, opens: bool, reason: string }] }
stage_gate       { gate: string, summary: string }            # open a gate before the work is done
stage_transition { to: string /* stage name or "end" */, reason: string, inputs?: string }
```

- `stage_report` ends a stage visit. `gates` must carry exactly one verdict per
  *conditional* gate declared on the stage; unconditional gates open without
  one. A report with a missing or unknown gate is refused.
- `stage_gate` covers gates whose `when` holds before the work finishes (Warp's
  `scoping` gate). The gate must be declared on the caller's current stage.
- `stage_transition` is accepted only from the worker of the enclosing scope,
  only when the stage is reported and all its opened gates are answered. `to`
  must be one of the stage's declared edges. `inputs` is what the scope's worker
  hands the next stage; it is required when the target declares `inputs` and
  runs as a child.
- Text fields are bounded: 16 KiB each (`REQUEST_BYTES_MAX` of `axel-swarm`).
  Longer results go in the thread and are referenced.
- A refused call returns the reason and the valid choices. After
  `REFUSALS_MAX = 3` refusals for one decision the run parks.
- A turn that ends without the call the protocol is waiting for gets a
  reminder prompt, at most `NUDGES_MAX = 2` per decision, then the run parks.

#### Execution model

- **Scope driver.** The root scope's worker (the foreman) has one session on
  the run's thread for the whole run. A nested scope whose worker differs gets
  its own child thread and one driver session for the life of that scope.
- **Inline stage** (stage worker = scope worker): the controller sends the
  stage prompt as the next turn of the driver's session.
- **Child stage** (stage worker differs): the controller admits an attempt
  through `axel-swarm` (post, admit with a reservation, begin launch), then
  starts a managed session for that worker on a child thread of the scope's
  thread. One child thread per stage; a revisit is a new session on the same
  thread, so the thread's catch-up carries the earlier visit. The session is
  stopped after its report is recorded, and the attempt is accepted only after
  a confirmed exit. While a child works, the driver's attempt is `waiting` and
  holds no active slot.
- **Brief.** A stage's first prompt is assembled by code, in a fixed order: the
  request; the stage prompt; the declared `inputs` and `outputs` text; the
  `inputs` the scope's worker passed; references to earlier outputs. Excerpts
  are bounded (16 KiB each, 64 KiB in total); the rest is by reference.
- **Scope end.** A nested scope that reaches `end` makes its driver report for
  the wrapping stage; the parent scope's worker then chooses the wrapper's
  edge. The root reaching `end` completes the run.
- **Entry at a stage** (`--stage`, and stage-targeted automations) starts the
  scopes that enclose that stage and enters it directly, as §5.3 allows for
  disconnected stages.

#### Gates

Today's code does not provide this yet, and phase 3 builds it. Pane sessions
post questions as kind 12 through hooks (`cmd/hook.rs` `ask_owner`), but
`wait_for_reply` takes the first reply without checking who signed it. Managed
ACP sessions do not post kind 12 at all: a question is a local pending item
answered over the session's socket (`acp/src/host.rs` `on_permission`,
`answer`), with no signer. The controller therefore posts gate questions as
signed kind 12 envelopes itself, and the answer path checks the signer with
`Store::principal` before it accepts.

Opening a gate posts a question (kind 12) on the run's thread addressed to the
owner, carrying the gate's `prompt`, its `outputs` vocabulary and the worker's
summary. It blocks the thread the way questions already do, so it shows in
every Rex app. The answer (kind 13) is free text and is accepted only when its
signer resolves to the owner principal; an answer signed by any agent instance
is refused and logged. The answer is given verbatim to the scope's worker with
the next transition prompt. A gate has no timeout of its own; the run's
deadline applies.

#### State (a deterministic reducer in `axel-factory`)

```rust
pub enum RunPhase { Active, AtGate, Parked(ParkReason), Paused, Cancelling, Cancelled, Completed }
pub enum ParkReason { VisitLimit, TransitionLimit, StartsLimit, Budget, Deadline,
    Refusals, NoReport, WorkerExited, UnknownOutcome }
pub enum VisitPhase { Entered, Working, Reported, GateOpen(GateId), AwaitingTransition, Left(EdgeTarget) }
pub enum BlueprintEvent { ScopeEntered, StageEntered, GateOpened, GateAnswered, StageReported,
    TransitionChosen, TransitionForced /* owner */, Parked, Resumed, Completed }
```

`apply(graph, state, event) -> Result<state, Refusal>` is pure, total over the
enums, and carries the assertions: a stage is entered only through a declared
edge; visits never exceed the limit; a transition never precedes its report; a
report never precedes an open gate's answer; a completed run accepts nothing.
It is tested exhaustively on small graphs with a fixed seed, not by sleeping.

Storage follows ADR 0013: control state is local, history is signed.

- Blueprint events are journaled in the run's local SQLite file with the same
  discipline as `axel-swarm` commands: one immediate transaction, a request key
  per event, the original receipt on a duplicate, replay bounded by
  `transitionsMax` and `startsMax`. Whether this is a table beside the swarm
  journal or a method family on `RunStore` is settled in `CONTRACTS.md` first.
- Each event that the owner would want to audit (stage entered, gate opened and
  answered, transition chosen or forced, parked, completed) is then appended to
  the thread as a signed event tagged with run, stage and visit. Persist the
  journal entry before the side effect; the signed append is idempotent on the
  request key.
- After a controller restart: reconcile known sessions first, mark ambiguous
  launches unknown, never start a second session for a visit whose outcome is
  unknown. This is `axel swarm`'s rule, unchanged.

A parked run waits for the owner: `axel factory run advance RUN --to STAGE`
(any declared edge of the current stage), `retry`, `resume` (after raising a
limit) or `cancel`. All four are owner-only typed commands; an agent's message
saying the owner agreed is never one.

### Automations

- **Cron.** Measured on Warp's examples: 3 of 44 automations are scheduled,
  as `0 9 * * 1` (twice) and `0 9 1 * *`. Weekly and monthly forms, so the
  daily-only subset below would arm none of them; `ScheduleWhen::Cron` should
  move into phase 2. The other 41 are GitHub, Slack, Linear or Jira events,
  so event triggers matter more than this sketch's phase 5 implies.
  `ScheduleWhen` has `once`, `every`, `daily`. Phases 2 to 3
  translate the exact forms that fit: `M H * * *`, `@daily` and `@midnight`
  become `daily` at UTC; `@every <duration>` becomes `every`. Every other
  expression is Unsupported for that automation, with the expression quoted.
  Phase 4 adds `ScheduleWhen::Cron` (five fields as bit sets, UTC, hand-rolled
  as `daily` was) to RFD 0006's contract, after which the spec's cron pattern is
  covered.
- **What a firing starts.** For a factory without a blueprint: a message to the
  target worker on a new thread, exactly today's schedule. For a factory with a
  blueprint: a factory run, so the firing obeys the graph. That needs a
  schedule to carry "start a run" rather than "send a note", which is a
  contract change to kind 124; it lands in phase 4. Until then `apply` does not
  arm schedules of a blueprint factory and says so.
- **Unattended spend.** An automation is armed only when it declares
  `x-axel.budgetUsd`. Each firing is a run with that allowance. A firing while
  the previous run of the same automation is active is skipped, as schedules
  already do.
- **Event triggers** (phase 5). Axel opens no port. `axel factory trigger
  HANDLE AUTOMATION --payload FILE` is the entry point a webhook receiver or a
  poller calls; the automation's `filter` is evaluated by code against the
  payload; a delivery id makes a repeat a no-op.

### Commands

```
axel factory check [PATH] [--json]         validate; print diagnostics and the support report
axel factory ls | show HANDLE              factories under factories_root; workers, team, repos, drift, unbound names
axel factory sync HANDLE                   clone missing repositories into repos/; write the bindings skeleton
axel factory adopt DIR HANDLE              move an existing checkout into repos/, refusing if work could be lost
axel factory plan HANDLE                   the changes apply would make
axel factory apply HANDLE                  make them (owner key)
axel factory rm HANDLE                     archive what it owns
axel factory run start HANDLE REQUEST --budget-usd N [--project DIR]… [--stage S] [--no-watch]
axel factory run status|watch|pause|resume|cancel|retry RUN
axel factory run advance RUN --to STAGE
axel factory new [DIR]                     phase 5: the dialoguer scaffold, checked by `check` before it exits
axel factory trigger HANDLE AUTOMATION --payload FILE      phase 5
```

There is one way to start a run. `axel thread new` gains no `--factory` flag.

### The floor: a display for running factories

Asked for by the owner on 2026-12-17. Running factories is a different
mindset from working in one thread: a high-level view of who is doing what,
what waits on the owner, and what is ready to review. It gets its own
display, built in step 1 as `axel factory open [PATH]`.

**Three panes.** Inside Rex the floor is a window of three panes: the floor
on the left, and on the right, 48 columns wide (about 350 px), the existing
conversation pane above the existing composer pane. Picking a worker, a
thread or a question on the floor points both at its thread; they are the
same pane programs a thread window runs, in a mode that follows a focus file
(`AXEL_HOME/floor/<factory>-<hash>/focus`, written whole then renamed) and
reprint when it changes. Outside Rex, the floor alone.

```
┌ ◆ solana-foundation  ✓ ready ─────────────────────┬ conversation (existing) ─┐
│ NEEDS YOU  1                                      │ …                        │
│ ▸ ? @implementer  keep the old flag?              │                          │
│ QUEUE / WORK                                      │                          │
│   ⠸ rate limiting        implementer              │                          │
│ WORKERS                                           ├ composer (existing) ─────┤
│   ★ foreman      · idle                  ▁▂█▄     │ > …                      │
│     implementer  ⠸ working rate limiting ▃▅▇▆     │                          │
│ BLUEPRINT (the check drawing; ◐ on running steps) │                          │
└───────────────────────────────────────────────────┴──────────────────────────┘
```

**Live, in surfpool's pattern.** Producer threads send events on a channel:
one reads the store every 500 ms, one loads the factory tree every second and
sends it when its digest or diagnostics change, so the drawing follows edits
to `factory.yaml` and an edit that breaks the tree keeps the last good
version on screen. The loop drains at most 64 events a frame, draws, and
polls keys for one 50 ms frame; it never waits on the store or the disk.
Spinners advance with the frame. The state is a pure reducer, tested with
scripted events.

Sections, in step 1: what waits on the owner in the factory's threads, the
threads where an agent is working or blocked (quiet ones counted), each
worker with a live spinner, state, thread and spend spark, or "elsewhere"
when its agent is busy on another factory's thread, and the blueprint. A
thread is the factory's by its repositories: a worker is a shared agent
(D3), so who is on a thread says nothing about which factory it serves. Later steps add the work queue (below), runs
with progress against their allowance, and "ready to review" (branches and
PRs whose run passed its own review stage; `d` opens the existing diff
reader, ADR 0010). Answering a gate in place sends the same signed owner
answer the thread view sends.

#### The blueprint, live

The blueprint lights the stages the open asks are on (see "The assembly
line"): spinning while running, ⏸ waiting on the owner, ✗ when the ask's
thread failed, ✓ done and not yet closed; the most urgent mark wins when
several asks share a stage. Everything else stays dim.

#### Starting work from the floor

`n` on the floor starts a new ask: type it, Tab picks the factory's
repository, Enter creates a thread in that repository's local checkout and
hands it to the foreman, and the conversation panes switch to it. Until the
runner exists, the foreman follows the blueprint because its first message
tells it to (the factory's path, follow the blueprint, stop at gates); the
runner will make the same key start a run. Built in floor step 1.

#### Chatting with a worker

Picking a worker shows its conversation and composer beside the floor. The
owner may talk to any worker directly, bypassing the foreman.

The foreman must know, and must not answer. The mechanism exists for one
thread: `axel-acp`'s catch-up puts what an agent missed in front of its next
prompt, without summoning it (`crates/acp/src/catchup.rs`). A factory run
extends it across the run's threads: the foreman's catch-up on the run thread
includes the owner's messages on the run's child threads and the workers'
replies, marked as owner-to-worker exchanges it was not asked to answer.

- Nothing is delivered to the foreman as a prompt and it is never summoned by
  such a message; it reads them at its next turn, which the run starts anyway.
- Catch-up is bounded (`MAX_ENTRIES = 8` today). Past the bound the foreman
  gets a count and a reference to the child thread, not a silent cut.
- A chat message never moves a run, in either direction (see "Who decides
  what"). If the owner tells a worker "skip review", the foreman and the
  worker may propose that edge; only a declared edge, chosen as the stage's
  `next` setting says, or an owner command moves the run.

### Foreman autonomy

Ruled by the owner on 2026-12-17: a setting, `x-axel.autonomy` in
`factory.yaml`. Reading workers' reports, the foreman finds follow-up work.

- `propose` (default): it adds the follow-ups to the queue as proposals;
  each starts only once the owner accepts it.
- `dispatch`: it writes and starts follow-ups itself, as an operator who
  says "you have my permission to write future handoffs and dispatches as
  needed" would. Limits, the spend allowance and every gate still apply.

The loader reads and shows it (built); the runner honours it (phase 3).

### Runner requirements from a hand-run factory

The owner shared the prompts Mitchell Hashimoto uses to run parallel
handoffs by hand in Rex. They describe what the runner should do, so they
are requirements for phase 3, not only prompt text:

- One run per handoff, started in parallel when the queue allows, each in a
  Rex tab of its own.
- Beside each run, a pane showing the hunk diff of the run's worktree,
  waiting for the worktree to exist.
- Workers leave their changes unstaged; nothing is committed until the owner
  approves the handoff (a gate before a commit step).
- On approval: take the handoff report (written to a file), commit as the
  handoff says, following the factory's commit skill, and close the run's
  tab. No push.
- Follow-ups go to the queue under the factory's autonomy setting.

### Starter prompts

Factories start from a small library of prompts in that style (plain
instructions, "we want to avoid" lists, permission to find nothing, hard
boundaries stated flatly, a report at the end): a `simplify` stage, an
adversarial review stage, and `commit-style` and `commit-shaping` skills.
The commit skill keeps the owner's Conventional Commits header and writes
the body in plain words. `axel factory new` (phase 5) scaffolds them.

### The assembly line: a ledger of asks

Built on 2026-12-17, after asks felt lost: each lived only as a thread and
a foreman session's memory, so no one could say where any of them stood.
An ask is now a record that code keeps, in one ledger per factory
(`crates/line`, `AXEL_HOME/line/<handle>/ledger.db`).

- **The record.** Each ask has its number, the owner's words verbatim, its
  repository, its status (queued, running, waiting, done, closed, dropped),
  its stage, its threads and its recent notes.
- **Who moves what, in a pure reducer.** The owner creates, closes, drops
  and reopens. The foreman moves an ask through stages and reports it done,
  and a foreman session may move only the ask its own thread belongs to.
  Only a done ask closes or reopens; a closed or dropped ask accepts
  nothing; a thread belongs to one ask; every text and count is bounded. A
  refused command changes nothing.
- **One foreman, many sessions, one ledger.** `send` reaches only agents on
  the caller's thread, so each ask keeps its own thread and foreman session;
  the ledger is what makes them one foreman. Every session reads every ask
  with `ask_list` and records its own with `ask_update`, which check that
  the caller is the factory's foreman (its public key, recorded by the owner
  when the floor opens).
- **The journal.** Commands are journaled with request keys in SQLite, as
  `axel-swarm` does: an immediate transaction, catch-up with other writers,
  apply, commit. Replay re-applies each command and checks its receipt
  against the one recorded at acceptance, so a tampered journal is reported.
  Replay does not re-check the factory's stages and repositories, so a
  renamed stage does not make an old journal unreadable.
- **On the floor.** ASKS lists every open ask by what needs the owner first
  (waiting, done, running, queued); `c` closes, `r` reopens, `x` twice
  drops. NOT TRACKED lists the factory's threads no ask accounts for, and
  `t` tracks one. A new ask from `n` is recorded before the foreman is
  summoned, and its kickoff names its number and the tools.

Not yet: dependencies between asks (the DAG below) and a controller that
starts them; the foreman still routes by its kickoff.

### The work queue: a DAG of work items

Asked for by the owner on 2026-12-17. Two graphs, kept apart:

| | Blueprint | Work queue |
|---|---|---|
| Nodes | stages | work items ("rate limiting", "fix CVE-2291") |
| Edges | what comes next | B cannot start before A is done |
| Cycles | allowed (revision loops) | never |
| Scope | inside one run | across the factory |

Each work item, once started, is one blueprint run; the queue decides what
starts and in what order. It reuses `axel-swarm`'s task model, where a task
may depend only on tasks that already exist, so the graph is acyclic by
construction (RFD 0002 proposed the same graph).

The foreman proposes, code disposes. The foreman (a model) does the
dependency analysis and records items through a typed tool,
`queue_add { title, after: [items], touches: [paths] }`. Code refuses a
dependency on an item that does not exist, never runs two items whose
`touches` overlap at once (the foreman's "never two workers on one branch",
enforced), and orders the queue: ready items first, by priority then age;
blocked items say what they wait on. The owner may reorder and add or remove
dependencies, each signed as theirs; an agent's change is a proposal until
the owner or code accepts it.

```
QUEUE
  ▸ ● rate-limiting        running · implement            $1.20/5
    ◌ config-refactor      ready                          ↑ unblocks 2
    ⧗ quote-cache          waits on config-refactor
    ⊘ fix-cve-2291         touches src/quote.rs (rate-limiting)
```

The queue needs the runner to start items (phase 3); the floor can show the
foreman's proposed plan before that.

### Where the code goes

| Crate | Gains |
|---|---|
| `axel-factory` (new) | loader, resolver, validator, `EffectiveFactory`, digest, `plan`, blueprint graph and reducer. Pure. |
| `axel-inbox` | kind 125 `factory`; the tag for run/stage events |
| `axel-store` | factory records and projection; one migration that keeps existing data (ADR 0011) |
| `axel-swarm` | nothing in phases 1 to 2; in phase 3 only what the contract discussion decides for the blueprint journal |
| `axel-mcp` | `stage_report`, `stage_gate`, `stage_transition`, offered to run sessions only |
| `axel-acp` | catch-up that spans a run's threads, so the foreman reads owner-to-worker exchanges without being prompted |
| `axel` (bin) | `cmd/factory/`: check, discovery, sync, adopt, plan/apply, the run controller, the panel; worktrees placed per factory; launch applies the thread's factory settings and installs only that team's skills |
| `axel-tui` | the floor (`floor::{Floor, FloorEvent, run, producers}`, step 1 built), the blueprint drawing shared with `check`, following modes of the conversation and composer panes; later the queue and run columns |

## Delivery plan and acceptance gates

One pull request per phase at most; smaller is fine. Each phase changes
`CONTRACTS.md` before code, adds its section to `DESIGN.md`, and ends with the
workspace building and testing offline with no warnings. No test calls a model
or the network: workers are fake ACP hosts, time is a fake clock.

| Phase | Deliverable | Gate: all must hold before the next phase |
|---|---|---|
| **0. Evidence** | This RFD reviewed. Fixtures chosen and their licence checked, provenance in `docs/IMPORTS.md`. The spec version question (below) answered with a measured report. | The owner has ruled on decisions D1 to D6. |
| **1. Check** | `axel-factory` loader and `axel factory check`. | Every §5 rule has a passing and a failing fixture. Every `DiagnosticCode` is triggered by a test. Our types agree with the upstream schemas on all fixtures. Each limit has a test at the limit and one past it. Duplicate keys, a missing closing fence, a symlink and a path escaping the root are refused. `check --json` is stable and documented. |
| **2. Apply** | Registry, bindings, `plan`, `apply`, `rm`, kind 125. | A blueprint-free example applies to a foreman, a team and (where translatable) a schedule that `axel agent ls`, `axel team show` and `axel schedule ls` display. Second apply signs nothing. A hand edit shows as drift and is overwritten. Removing a worker archives its profile. A missing binding refuses with its name. A second device receives the record and the objects. `rm` leaves no live owned object. |
| **3. Run** | Reducer, controller, three MCP tools, gates, the panel, on one machine. | With fake hosts: a linear blueprint completes; a conditional edge is followed and an undeclared one refused; a revision loop stops at `stageVisitsMax` and parks; a gate blocks until the owner answers and refuses an agent's answer; a nested scope runs on its own child thread; a killed controller resumes without starting a duplicate session, at each launch boundary; cancel leaves no reservation; spend past the allowance parks. Then one real run of a two-stage blueprint with a gate, recorded in "What we learned" with elapsed time, spend and owner interventions. |
| **4. Triggers** | `ScheduleWhen::Cron`; schedules that start runs; stage-targeted automations. | A cron fixture set matches expected fire times across a year boundary and a leap day. A schedule firing starts exactly one run per due time on a fake clock. An automation without `budgetUsd` is never armed. |
| **5. Reach** | `axel factory new`; event triggers; `extends` for Warp components; a first hook format if a real factory needs it. | Each is scoped by its own short RFD update before it starts. |

When phase 3's gate holds, the decision moves to a new ADR ("Factories are
declared trees applied onto Axel objects", the next free number), the support
matrix moves with it, and this RFD is marked adopted.

### What "done" means for any change under this RFD

- Invariants asserted, with the negative case; every loop, read and retry
  bounded by a named constant that says where its number came from.
- No closed set as a string past the parse; no function much past 70 lines.
- Errors handled or visibly, deliberately ignored; no `unwrap` on anything that
  can fail at run time.
- Tests cover the failure paths and boundaries, deterministically.
- Docs: `CONTRACTS.md` and `DESIGN.md` updated in the same change; this RFD's
  "What we learned" gets a dated entry per phase, including what turned out
  wrong here.
- Conventional Commits, one type per commit, no AI attribution; the pull
  request description is the TL;DR and trajectory form.

## Decisions for the owner

All six were ruled by the owner on 2026-12-17.

| | Decision | Status |
|---|---|---|
| D1 | Does a factory generate a team, or become a concept beside teams? | **Ruled: generate a team.** The team stays the runtime object; the factory is its source. |
| D2 | May a model choose transitions when confined to declared edges and checked by code? | **Ruled: configurable per stage.** `x-axel.next: agent | owner`, defaulting to `agent` at the blueprint root; either way only declared edges are accepted. See "`x-axel`". |
| D3 | Profile names for workers | **Ruled: shared agents.** A worker maps to the profile of its name (`@foreman`), shared across factories; per-factory settings come from the thread's factory at launch. See "Apply". |
| D4 | Two inputs: `x-axel` in the tree for portable policy, a local bindings file for machine facts | **Ruled with the layout:** bindings live in the factory's gitignored `local/`, and repository paths are fixed by `repos/`. See "On disk". |
| D5 | Trees that declare `schemaVersion: v1alpha1` | **Ruled: accept.** Read as an alias through the five measured renames only (see "What we learned"), each reported as a note; anything else in a `v1alpha1` tree is an Error. |
| D6 | Factory defaults with project overrides, and how a repository joins a factory | **Ruled**: any number of factories; a project may override any field. See "Layering: factory, project, run". |

## Open questions

| Question | What settles it |
|---|---|
| ~~What is `v1alpha1`?~~ | Answered 2026-12-17: five mechanical renames; see "What we learned" and D5. |
| ~~Can a controller post an owner-only question?~~ | Answered 2026-12-17: it can post kind 12, but no answer path checks the signer today; see "Gates". The fake-host test still comes before the controller. |
| ~~Per-session MCP servers and secrets?~~ | Answered 2026-12-17: `HostConfig` has `mcp_servers` and `env`; `LaunchOptions` passes neither. Exposing them is phase 2 work. Offering the three stage tools to run sessions only needs a per-session tool router in `axel-mcp`, which has none today. |
| ~~Agent skill over team skill?~~ | Answered 2026-12-17: no. `install_skills` lets a team skill win over a project or global one (`launch.rs`), and a profile holds skill names, not sources. D6 needs project over factory and the spec needs worker over factory, so the order changes in phase 2. |
| ~~Skill directories on another device~~ | Answered 2026-12-17 by the layout: a machine with a factory repository has the factory checkout around it. |
| ~~Embed the effective factory in the record?~~ | No longer needed: the tree is on disk wherever its repositories are. The record carries the digest only. |
| A factory relies on the owner's global skills (TigerStyle's `coding-style`, `conventional-commits`) without carrying them, so it is not self-contained. Copying them would give each fact two homes. | In phase 2, let a factory name a skill by source, as `AXEL.md` does or as a git source pinned by commit, and record it in the factory's digest. |
| How much to reserve per child start, and what to charge when usage is missing | Reuse the swarm rule (equal share, missing usage charges the reservation) for the first real run and record the overshoot. |
| Does a gate that waits overnight consume the deadline? | Count the owner's wait from the first real runs; if gates dominate, make the deadline cover active time only. |
| How do shared components carry several versions (tags, history, a registry)? Their files use `agent.md` and `agentType`, not the open spec's `worker.md`. | Read `factory-components`' maintaining guide and catalog before scoping phase 5. |
| Is a resumed session better than a fresh one for a revisited child stage? | Compare on the revision-loop example once phase 3 runs for real. |

## Layering: factory, project, run

Ruled by the owner on 2026-12-17 (D6). The owner may register any number of
factories; the first two are `scarce` and `solana-foundation`. Some
Foundation repositories are staged under a personal GitHub account. So:

```
factory   scarce/, solana-foundation/  defaults: skills, workers, blueprint, gates, limits
  project   the repository's AXEL.md   per-repository overrides
    run       flags on `factory run`    this run only
```

- **Membership is declared, never inferred from the GitHub owner.** A
  repository belongs to the factory whose `repositories` lists it and whose
  `repos/` holds its clone; `lgalabru/foo` can sit in `solana-foundation`.
- **Project overrides live in the repository's `AXEL.md` frontmatter**,
  versioned with it, so they move when the repository moves.
- **A project may override any field** the factory sets: skills, per-worker
  instructions, model, harness, effort, limits, the spend allowance, gates
  and blueprint edges. The resolution order is factory, then project, then
  run flags, with the spec's own rules (§4) for each field: an omitted field
  inherits, lists and maps replace.
- Because a project can change what a run does, `check` and `plan` show the
  effective value of every overridden field and which layer set it, and the
  run's digest covers the project overrides as well as the tree.

Open: the frontmatter shape. It reuses the factory's own field names under one
key (for example `factory: { workers: { implementer: { model: … } } }`), so
nothing is spelled twice; settled in `CONTRACTS.md` in phase 2.

## Risks

- **A factory becomes the workflow engine RFD 0005 warned about.** The guard is
  structural: the controller acts only on declared edges, typed tool calls and
  owner commands; it has no code path that reads role or prose.
- **A partial runtime that looks complete.** Warp's format assumes a sandboxed
  cloud runner. Axel is not one. The Unsupported level, which no flag lowers,
  and the fixed first line of `check` keep that visible.
- **Following a moving spec.** It is a week old and already at its second
  version, with examples on a third label. Pin one version, keep the schemas as
  a test oracle, and treat a new version as an explicit change.
- **Unattended spend.** Automations start runs with nobody watching. No
  allowance means not armed; one firing device; limits on every run.
- **Model-chosen transitions loop or stall.** Visit and transition limits,
  bounded refusals and reminders, then a parked run with an owner command to
  move it.
- **Ownership surprises.** Apply overwrites hand edits to owned profiles by
  design. `plan` shows drift first, and the edit commands warn.
- **Two controllers.** A factory run reuses `axel-swarm`'s admission rather
  than growing its own; if the blueprint journal cannot share its discipline,
  stop and revisit ADR 0013 instead of forking it.

## What we learned

- 2026-12-17 (assembly line, opus): A single foreman session cannot run
  several asks: `send` reaches only agents on the caller's thread and
  replies come back there. So "one foreman" is one agent whose sessions
  share a ledger, not one session. The ledger also replaced reading stages
  out of handoff prompts: the floor now lights stages from recorded state.

- 2026-12-17 (floor, opus): Asks went missing in two ways. A failed ask's
  error was cleared by the next store refresh and its text dropped, so it
  vanished; it now reopens with its text and the reason until dismissed. A
  finished ask counted as quiet and left the list; asks that went quiet in
  the last day now stay listed. And each ask is its own thread with its own
  foreman session, so a foreman knows only its ask: the owner expected one
  foreman holding all of them. That is the work queue's job (one queue, one
  controller), and the strongest reason to build it next.

- 2026-12-17 (floor, opus): The first floor took a thread to be the
  factory's when one of its workers was on it. With shared agents that
  matched all 69 of the owner's open threads. Threads now belong by
  repository, and only the ones with an agent working or blocked are listed;
  on the owner's store that is the handful of live machine-trading and luthor
  threads out of about 25 open ones.

- 2026-12-17 (floor step 1, opus): The floor reuses the conversation and
  composer panes rather than drawing its own chat. Restarting them as child
  processes would have run their hang-up handlers, which undock the thread
  window, so both gained a mode that follows a focus file in-process and
  reprints on change. The store is read through the dashboard's own loader,
  so the floor and the dashboard agree on states and sparks.

- 2026-12-17 (phase 1, opus): `axel-factory` and `axel factory check` are
  built. Parsing to a `serde_norway::Value` first refuses duplicate keys at
  every level, `x-*` keys included (tested); typed structs then refuse unknown
  keys through a flattened extension map, which is how spec §1's strict core
  is enforced without `deny_unknown_fields`. The vendored 0.2.0 schemas agree
  with our checks on every test tree (the base and one per diagnostic code);
  Warp's 22 examples all load and draw. Readings worth recording: "the foreman
  is never staffed inside a nested scope" is applied to leaf stages too, and a
  nested scope driven by any enclosing driver is refused; `axel-config`'s
  frontmatter split tolerates blank lines before the opening fence, which the
  spec's "MUST begin with" does not; an empty harness `model` string means the
  harness default. Phase 1's gate holds except the `extends` import fields,
  whose inner shape stays unchecked until phase 5.

- 2026-12-17: The owner ruled D3 (shared agents) and the layout: one
  directory per factory holding its spec tree, its clones and its worktrees.
  The layout settles membership, removes repository-path bindings, and
  removes the need to replicate the tree. In ~/Coding, 93 checkouts have a
  `solana-foundation/` or `lgalabru/` remote, several of them duplicates of
  one repository (seven of `lgalabru/axel`), which `adopt` collapses; others,
  such as `scarce-studio`, live on a non-GitHub forge that `codeForges` must
  declare.

- 2026-12-17 (phase 0, opus): Validated all 22 examples (162 files) against
  the 0.2.0 schemas with `schemaVersion` rewritten in memory: 0 pass. The
  rejections are five renames: upper-case `workerRole` (`FOREMAN`); unprefixed
  `alias`, `credentialStrategy`, `workerHost`, `github`; scorer
  `selfImprovement`; scorer `name` missing (2 files); auth `managedSecret` for
  `secret`. With those mapped (unknown keys under `x-warp`, roles lower-cased,
  a missing scorer name taken from its slug), all 22 pass the schemas and a §5
  subset: one foreman, root worker, stage names, edge targets, `end`
  reachable, prompt files, runners, automation targets, `requiredRepos`. All
  12 blueprints are clean as written.
- 2026-12-17: `open-factory-spec` and `warp-factory-examples` are MIT and can
  be vendored with provenance in `docs/IMPORTS.md`. `factory-components`
  carries no licence; nothing from it is copied.
- 2026-12-17: Corrections from reading the code: the gate path needs building
  (no signer check anywhere, managed sessions do not use kind 12); team skills
  beat project skills today; `axel-swarm` has no nesting bound of 4; per-session
  MCP servers and environment exist in `HostConfig`; kind 125 sits inside the
  owner-record range 120 to 129, so it replicates to every device with no
  extra code.

- 2026-12-16: Read the spec at `b1eb020` (v0.2.0), Warp's examples at `3d3bc5d`
  and shared components at `40b73f6`. The 22 examples use no `extends`, `hooks`
  or `networkPolicy`, so refusing those costs no fixture. All 22 declare
  `schemaVersion: v1alpha1`, which the 0.2.0 schema rejects; the shared
  components use a different worker file (`agent.md`, `agentType`). The format
  the open spec publishes and the one Warp's own material uses are not yet the
  same thing.
- 2026-12-16: Axel already has the static half as separate commands: profiles,
  a team with a lead, team skills, reach `lead`, schedules. The workspace
  already has a YAML parser (`serde_norway`). The missing centre is the
  blueprint runner and the record that says which objects a tree owns.

## References

- [Open Factory Spec](https://github.com/warpdotdev/open-factory-spec):
  `SPEC.md` §2 to §5, `schemas/`.
- [RFD 0002](0002-verified-agent-graphs.md) (verification stays there),
  [RFD 0005](0005-teams.md), [RFD 0006](0006-scheduled-work.md),
  [RFD 0010](0010-bounded-swarms.md).
- [ADR 0006](../adr/0006-threads-are-the-primitive.md),
  [ADR 0007](../adr/0007-capabilities-not-harness-names.md),
  [ADR 0011](../adr/0011-schema-upgrades-never-lose-data.md),
  [ADR 0012](../adr/0012-agents-are-profiles-with-instances-per-machine.md),
  [ADR 0013](../adr/0013-local-swarm-controller.md).
- [Design](../DESIGN.md) "Teams", "Scheduled work", "Local swarm admission and
  replay"; [contracts](../CONTRACTS.md) for `axel-store` and `axel-swarm`.
