//! The blueprint graph (spec §5.3): stages, nested scopes, edges and gates,
//! checked and then built with integer ids. Names appear only at the edges.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::diagnostic::{DiagnosticCode, Diagnostics};
use crate::limits::{EDGES_PER_STAGE_MAX, GATES_PER_STAGE_MAX, SCOPE_DEPTH_MAX, STAGES_MAX};
use crate::model::WorkerId;
use crate::raw;
use crate::read::{Tree, resolve_inside};
use crate::xaxel::{self, BlueprintPolicy, FactoryLimits, StagePolicy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct StageId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct ScopeId(pub u16);

/// Who picks a stage's outgoing edge when it has more than one (RFD 0011, D2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NextChooser {
    /// The scope's worker, through a typed tool call checked against the graph.
    #[default]
    Agent,
    /// The owner, answering a question that lists the declared edges.
    Owner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "stage", rename_all = "snake_case")]
pub enum EdgeTarget {
    Stage(StageId),
    End,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Edge {
    pub target: EdgeTarget,
    /// The natural-language condition; `None` for an unconditional edge.
    pub when: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Gate {
    pub name: String,
    /// `None`: the gate always opens.
    pub when: Option<String>,
    pub prompt: String,
    pub outputs: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StageBody {
    Leaf { prompt: String, prompt_file: Option<String> },
    Scope { scope: ScopeId },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stage {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub worker: WorkerId,
    /// The scope this stage sits in.
    pub scope: ScopeId,
    pub body: StageBody,
    pub inputs: Option<String>,
    pub outputs: Option<String>,
    pub gates: Vec<Gate>,
    pub to: Vec<Edge>,
    pub next: NextChooser,
    pub visits_max: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scope {
    /// The worker that drives this scope.
    pub worker: WorkerId,
    pub start: Vec<Edge>,
    pub stages: Vec<StageId>,
    /// The stage that wraps this scope; `None` for the root.
    pub wrapper: Option<StageId>,
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Blueprint {
    pub root: ScopeId,
    pub scopes: Vec<Scope>,
    pub stages: Vec<Stage>,
}

impl Blueprint {
    pub fn stage(&self, id: StageId) -> &Stage {
        &self.stages[usize::from(id.0)]
    }

    pub fn scope(&self, id: ScopeId) -> &Scope {
        &self.scopes[usize::from(id.0)]
    }

    pub fn stage_id(&self, name: &str) -> Option<StageId> {
        let index = self.stages.iter().position(|s| s.name == name)?;
        Some(StageId(u16::try_from(index).expect("stages are bounded by STAGES_MAX")))
    }

    /// Whether the stage runs in its scope driver's session (spec §5.3).
    pub fn runs_inline(&self, id: StageId) -> bool {
        let stage = self.stage(id);
        self.scope(stage.scope).worker == stage.worker
    }
}

/// What checking a blueprint needs from the rest of the load.
pub(crate) struct Context<'a> {
    pub tree: &'a Tree,
    pub worker: &'a dyn Fn(&str) -> Option<WorkerId>,
    pub foreman: Option<WorkerId>,
    pub limits: &'a FactoryLimits,
}

const FILE: &str = "factory.yaml";
const RESERVED: [&str; 3] = ["start", "end", "foreman"];

/// Checks the blueprint and builds its graph. `None` when it cannot be built
/// (an error, or `extends`, which is reported as unsupported).
pub(crate) fn build(
    raw: &raw::Blueprint,
    context: &Context,
    diagnostics: &mut Diagnostics,
) -> Option<Blueprint> {
    if raw.extends.is_some() {
        diagnostics.push(DiagnosticCode::Extends, Path::new(FILE), "blueprint.extends", "blueprint");
        return None;
    }
    let policy: BlueprintPolicy = xaxel::read(&raw.ext, FILE, "blueprint", diagnostics);
    let (Some(worker), Some(start), Some(stages)) = (&raw.worker, &raw.start, &raw.stages) else {
        return None; // the schema check reported what is missing
    };
    let mut builder = Builder {
        context,
        next_default: policy.next.unwrap_or_default(),
        blueprint: Blueprint { root: ScopeId(0), scopes: Vec::new(), stages: Vec::new() },
        names: BTreeSet::new(),
        failed: false,
    };
    let root_worker = builder.worker(worker.as_str(), "blueprint.worker", diagnostics);
    if let Some(root_worker) = root_worker
        && Some(root_worker) != context.foreman
    {
        diagnostics.push(DiagnosticCode::RootNotForeman, Path::new(FILE), "blueprint.worker", worker.as_str());
        builder.failed = true;
    }
    let frame = Frame { worker: root_worker?, depth: 1, wrapper: None, pointer: "blueprint".into() };
    let root = builder.scope(start, stages, &frame, &mut Vec::new(), diagnostics)?;
    builder.blueprint.root = root;
    if builder.failed {
        return None;
    }
    assert!(builder.blueprint.stages.len() as u32 <= STAGES_MAX, "stages stay within STAGES_MAX");
    assert_eq!(builder.blueprint.scope(root).wrapper, None, "the root scope has no wrapper");
    Some(builder.blueprint)
}

struct Builder<'a> {
    context: &'a Context<'a>,
    next_default: NextChooser,
    blueprint: Blueprint,
    names: BTreeSet<String>,
    failed: bool,
}

/// Where in the nesting a scope is being built.
struct Frame {
    worker: WorkerId,
    depth: u32,
    wrapper: Option<StageId>,
    pointer: String,
}

impl Builder<'_> {
    fn worker(&mut self, name: &str, pointer: &str, diagnostics: &mut Diagnostics) -> Option<WorkerId> {
        let found = (self.context.worker)(name);
        if found.is_none() {
            diagnostics.push(DiagnosticCode::StageWorkerUnknown, Path::new(FILE), pointer, name);
            self.failed = true;
        }
        found
    }

    /// Builds one scope and, recursively, the scopes nested in it. The
    /// recursion is bounded by `SCOPE_DEPTH_MAX`, checked before descending.
    /// `enclosing` lists the workers driving the scopes around this one.
    fn scope(
        &mut self,
        start: &raw::Start,
        stages: &IndexMap<String, raw::Stage>,
        frame: &Frame,
        enclosing: &mut Vec<WorkerId>,
        diagnostics: &mut Diagnostics,
    ) -> Option<ScopeId> {
        if frame.depth > SCOPE_DEPTH_MAX {
            let subject = format!("SCOPE_DEPTH_MAX = {SCOPE_DEPTH_MAX} ({})", frame.pointer);
            diagnostics.push(DiagnosticCode::LimitExceeded, Path::new(FILE), &frame.pointer, &subject);
            self.failed = true;
            return None;
        }
        let scope_id = ScopeId(u16::try_from(self.blueprint.scopes.len()).ok()?);
        self.blueprint.scopes.push(Scope {
            worker: frame.worker,
            start: Vec::new(),
            stages: Vec::new(),
            wrapper: frame.wrapper,
            depth: frame.depth,
        });
        let local = self.declare(scope_id, stages, frame, diagnostics)?;
        enclosing.push(frame.worker);
        for (name, stage) in stages {
            let id = local[name.as_str()];
            self.fill(id, name, stage, &local, frame, enclosing, diagnostics);
        }
        enclosing.pop();
        let start_pointer = format!("{}.start.to", frame.pointer);
        let start_edges = self.edges(&start.to, &local, &start_pointer, true, diagnostics);
        let scope = &mut self.blueprint.scopes[usize::from(scope_id.0)];
        scope.start = start_edges;
        scope.stages = local.values().copied().collect();
        scope.stages.sort();
        self.check_reachable(scope_id, frame, diagnostics);
        Some(scope_id)
    }

    /// Gives every stage of the scope an id before any edge is read, since an
    /// edge may name a sibling declared further down.
    fn declare(
        &mut self,
        scope: ScopeId,
        stages: &IndexMap<String, raw::Stage>,
        frame: &Frame,
        diagnostics: &mut Diagnostics,
    ) -> Option<HashMap<String, StageId>> {
        let mut local = HashMap::new();
        for name in stages.keys() {
            let pointer = format!("{}.stages.{name}", frame.pointer);
            if !self.names.insert(name.clone()) {
                diagnostics.push(DiagnosticCode::StageNameDuplicate, Path::new(FILE), &pointer, name);
                self.failed = true;
            }
            if self.blueprint.stages.len() as u32 >= STAGES_MAX {
                let subject = format!("STAGES_MAX = {STAGES_MAX}");
                diagnostics.push(DiagnosticCode::LimitExceeded, Path::new(FILE), &pointer, &subject);
                self.failed = true;
                return None;
            }
            let id = StageId(u16::try_from(self.blueprint.stages.len()).ok()?);
            self.blueprint.stages.push(Stage {
                name: name.clone(),
                display_name: None,
                description: None,
                worker: frame.worker,
                scope,
                body: StageBody::Leaf { prompt: String::new(), prompt_file: None },
                inputs: None,
                outputs: None,
                gates: Vec::new(),
                to: Vec::new(),
                next: self.next_default,
                visits_max: None,
            });
            local.insert(name.clone(), id);
        }
        Some(local)
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(
        &mut self,
        id: StageId,
        name: &str,
        raw: &raw::Stage,
        local: &HashMap<String, StageId>,
        frame: &Frame,
        enclosing: &mut Vec<WorkerId>,
        diagnostics: &mut Diagnostics,
    ) {
        let pointer = format!("{}.stages.{name}", frame.pointer);
        if raw.extends.is_some() {
            diagnostics.push(DiagnosticCode::Extends, Path::new(FILE), &format!("{pointer}.extends"), name);
            self.failed = true;
            return;
        }
        let policy: StagePolicy = xaxel::read(&raw.ext, FILE, &pointer, diagnostics);
        xaxel::check_visits(policy.visits_max, self.context.limits, &format!("{pointer}.x-axel.visitsMax"), diagnostics);
        let Some(worker_name) = &raw.worker else { return };
        let Some(worker) = self.worker(worker_name.as_str(), &format!("{pointer}.worker"), diagnostics) else { return };
        if frame.depth > 1 && Some(worker) == self.context.foreman {
            diagnostics.push(DiagnosticCode::ScopeStaffing, Path::new(FILE), &format!("{pointer}.worker"), &pointer);
            self.failed = true;
            return;
        }
        let to = self.edges(&raw.to, local, &format!("{pointer}.to"), false, diagnostics);
        let gates = self.gates(raw, &pointer, diagnostics);
        let body = self.body(id, raw, worker, &pointer, frame, enclosing, diagnostics);
        let stage = &mut self.blueprint.stages[usize::from(id.0)];
        stage.display_name = raw.display_name.as_set().map(|t| t.0.clone());
        stage.description = raw.description.clone();
        stage.worker = worker;
        stage.inputs = raw.inputs.clone();
        stage.outputs = raw.outputs.clone();
        stage.to = to;
        stage.gates = gates;
        stage.next = policy.next.unwrap_or(self.next_default);
        stage.visits_max = policy.visits_max;
        if let Some(body) = body {
            stage.body = body;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn body(
        &mut self,
        id: StageId,
        raw: &raw::Stage,
        worker: WorkerId,
        pointer: &str,
        frame: &Frame,
        enclosing: &mut Vec<WorkerId>,
        diagnostics: &mut Diagnostics,
    ) -> Option<StageBody> {
        if let Some(prompt) = &raw.prompt {
            return self.prompt(prompt, pointer, diagnostics);
        }
        let (Some(start), Some(stages)) = (&raw.start, &raw.stages) else { return None };
        // Spec §5.3: worker containment is acyclic. (The foreman staffed in a
        // nested scope is refused by `fill`, before this.)
        if enclosing.contains(&worker) {
            diagnostics.push(DiagnosticCode::ScopeStaffing, Path::new(FILE), &format!("{pointer}.worker"), pointer);
            self.failed = true;
            return None;
        }
        let nested = Frame { worker, depth: frame.depth + 1, wrapper: Some(id), pointer: pointer.to_string() };
        let scope = self.scope(start, stages, &nested, enclosing, diagnostics)?;
        Some(StageBody::Scope { scope })
    }

    fn prompt(&mut self, prompt: &raw::Prompt, pointer: &str, diagnostics: &mut Diagnostics) -> Option<StageBody> {
        match prompt {
            raw::Prompt::Inline(text) => Some(StageBody::Leaf { prompt: text.0.clone(), prompt_file: None }),
            raw::Prompt::File(file) => {
                let pointer = format!("{pointer}.prompt.file");
                let Some(path) = resolve_inside(file.as_str()) else {
                    diagnostics.push(DiagnosticCode::PathEscapesRoot, Path::new(FILE), &pointer, file.as_str());
                    self.failed = true;
                    return None;
                };
                let Some(text) = self.context.tree.get(&path) else {
                    diagnostics.push(DiagnosticCode::PromptFileMissing, Path::new(FILE), &pointer, file.as_str());
                    self.failed = true;
                    return None;
                };
                Some(StageBody::Leaf { prompt: text.to_string(), prompt_file: Some(path) })
            }
        }
    }

    fn gates(&mut self, raw: &raw::Stage, pointer: &str, diagnostics: &mut Diagnostics) -> Vec<Gate> {
        let Some(gates) = &raw.gates else { return Vec::new() };
        if gates.len() as u32 > GATES_PER_STAGE_MAX {
            let subject = format!("GATES_PER_STAGE_MAX = {GATES_PER_STAGE_MAX}");
            diagnostics.push(DiagnosticCode::LimitExceeded, Path::new(FILE), &format!("{pointer}.gates"), &subject);
            self.failed = true;
        }
        gates
            .iter()
            .map(|(name, gate)| Gate {
                name: name.0.clone(),
                when: gate.when.as_ref().map(|t| t.0.clone()),
                prompt: gate.prompt.0.clone(),
                outputs: gate.outputs.0.clone(),
            })
            .collect()
    }

    fn edges(
        &mut self,
        raw: &raw::Edges,
        local: &HashMap<String, StageId>,
        pointer: &str,
        is_start: bool,
        diagnostics: &mut Diagnostics,
    ) -> Vec<Edge> {
        let pairs: Vec<(&str, Option<String>)> = match raw {
            raw::Edges::One(name) => vec![(name.as_str(), None)],
            raw::Edges::Many(edges) => edges.iter().map(|e| (e.stage.as_str(), Some(e.when.0.clone()))).collect(),
        };
        if pairs.len() as u32 > EDGES_PER_STAGE_MAX {
            let subject = format!("EDGES_PER_STAGE_MAX = {EDGES_PER_STAGE_MAX}");
            diagnostics.push(DiagnosticCode::LimitExceeded, Path::new(FILE), pointer, &subject);
            self.failed = true;
        }
        let mut out = Vec::new();
        for (name, when) in pairs {
            let target = match (name, local.get(name)) {
                ("end", _) if is_start => {
                    diagnostics.push(DiagnosticCode::StartToEnd, Path::new(FILE), pointer, pointer);
                    self.failed = true;
                    continue;
                }
                ("end", _) => EdgeTarget::End,
                (_, Some(id)) => EdgeTarget::Stage(*id),
                (_, None) => {
                    diagnostics.push(DiagnosticCode::EdgeTarget, Path::new(FILE), pointer, name);
                    self.failed = true;
                    continue;
                }
            };
            out.push(Edge { target, when });
        }
        out
    }

    /// Spec §5.3: `end` is reachable from `start` in every scope.
    fn check_reachable(&mut self, scope: ScopeId, frame: &Frame, diagnostics: &mut Diagnostics) {
        let mut seen = BTreeSet::new();
        let mut todo: Vec<EdgeTarget> = self.blueprint.scope(scope).start.iter().map(|e| e.target).collect();
        let mut reached_end = false;
        // Each stage is expanded at most once, so the walk is bounded by STAGES_MAX.
        while let Some(target) = todo.pop() {
            match target {
                EdgeTarget::End => reached_end = true,
                EdgeTarget::Stage(id) => {
                    if seen.insert(id) {
                        todo.extend(self.blueprint.stage(id).to.iter().map(|e| e.target));
                    }
                }
            }
        }
        if !reached_end && !self.failed {
            let name = if frame.pointer == "blueprint" { "blueprint" } else { frame.pointer.as_str() };
            diagnostics.push(DiagnosticCode::EndUnreachable, Path::new(FILE), &frame.pointer, name);
            self.failed = true;
        }
    }
}

/// Every stage name in the raw blueprint, nested scopes included, so other
/// files can be checked against it even when the graph could not be built.
pub(crate) fn stage_names(raw: &raw::Blueprint) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let mut stack: Vec<&IndexMap<String, raw::Stage>> = raw.stages.iter().collect();
    // Bounded: each map is visited once, and the tree is bounded by FILE_BYTES_MAX.
    while let Some(stages) = stack.pop() {
        for (name, stage) in stages {
            names.insert(name.clone());
            if let Some(inner) = &stage.stages {
                stack.push(inner);
            }
        }
    }
    names
}

/// Spec: a stage name is non-empty, has a non-space character, holds no `/`,
/// and is not `start`, `end` or `foreman`.
pub(crate) fn is_valid_stage_name(name: &str) -> bool {
    !name.contains('/') && !name.trim().is_empty() && !RESERVED.contains(&name)
}
