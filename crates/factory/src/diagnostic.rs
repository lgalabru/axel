//! What a load found: each finding has a fixed code, and each code a fixed
//! severity and category, so a test can name every one and a consumer of
//! `check --json` can rely on them.

use std::path::{Path, PathBuf};

use axel_i18n::t;
use serde::Serialize;

use crate::limits::DIAGNOSTICS_MAX;

/// How much a finding matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Valid, and has no effect in a local runtime; skipping it cannot make a
    /// run less safe than the owner's ordinary sessions.
    Note,
    /// Valid, but Axel cannot honor it. Never lowered by a flag.
    Unsupported,
    /// The tree violates the spec. Nothing can be applied or run.
    Error,
}

/// Which stage of the load found it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Reading the tree from disk.
    Read,
    /// A bound from `limits`.
    Limit,
    /// The declared spec revision.
    Version,
    /// What the upstream JSON Schemas reject, one file at a time.
    Schema,
    /// Axel's own `x-axel` extension.
    Policy,
    /// A cross-file rule of spec §5.
    Spec,
    /// What Axel can honor (the support matrix).
    Support,
}

macro_rules! codes {
    ($($code:ident: $severity:ident, $category:ident;)+) => {
        /// Every finding the loader can report.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
        #[serde(rename_all = "snake_case")]
        pub enum DiagnosticCode { $($code),+ }

        impl DiagnosticCode {
            pub const ALL: &'static [DiagnosticCode] = &[$(DiagnosticCode::$code),+];

            pub fn severity(self) -> Severity {
                match self { $(DiagnosticCode::$code => Severity::$severity),+ }
            }

            pub fn category(self) -> Category {
                match self { $(DiagnosticCode::$code => Category::$category),+ }
            }
        }
    };
}

codes! {
    MissingFactory: Error, Read;
    Symlink: Error, Read;
    PathEscapesRoot: Error, Read;
    NotUtf8: Error, Read;
    Unreadable: Error, Read;
    UnknownFile: Note, Read;
    LimitExceeded: Error, Limit;
    UnsupportedVersion: Error, Version;
    WarpAlphaRename: Note, Version;
    YamlSyntax: Error, Schema;
    Frontmatter: Error, Schema;
    Schema: Error, Schema;
    XAxel: Error, Policy;
    ForemanCount: Error, Spec;
    SpawnableByWithBlueprint: Error, Spec;
    SpawnableByUnknown: Error, Spec;
    RunnerMissing: Error, Spec;
    RepositoryUndeclared: Error, Spec;
    CodeForgeRequired: Error, Spec;
    RootNotForeman: Error, Spec;
    StageNameDuplicate: Error, Spec;
    StageWorkerUnknown: Error, Spec;
    EdgeTarget: Error, Spec;
    StartToEnd: Error, Spec;
    EndUnreachable: Error, Spec;
    ScopeStaffing: Error, Spec;
    PromptFileMissing: Error, Spec;
    AutomationTarget: Error, Spec;
    AutomationStageWithoutBlueprint: Error, Spec;
    ScheduleUnnamed: Error, Spec;
    ScorerTarget: Error, Spec;
    ScorerNameDuplicate: Error, Spec;
    ScorerLabels: Error, Spec;
    ScorerRubric: Error, Spec;
    SuiteNameDuplicate: Error, Spec;
    SuiteTarget: Error, Spec;
    SuiteTasks: Error, Spec;
    SuiteConfiguration: Error, Spec;
    WebhookHeader: Error, Spec;
    Extends: Unsupported, Support;
    Hooks: Unsupported, Support;
    NetworkPolicy: Unsupported, Support;
    SpawnableBy: Unsupported, Support;
    ComputerUse: Unsupported, Support;
    McpUrl: Unsupported, Support;
    NotApplied: Note, Support;
    Truncated: Note, Limit;
}

impl DiagnosticCode {
    /// The message for this code about `subject` (names and paths, or a
    /// parser's own message), in the active locale.
    pub fn message(self, subject: &str) -> String {
        use DiagnosticCode::*;
        let text = match self {
            MissingFactory => t!("no factory.yaml at the root of {subject}", subject = subject),
            Symlink => t!("{subject} is a symbolic link; factory trees are read without following links", subject = subject),
            PathEscapesRoot => t!("{subject} points outside the factory root", subject = subject),
            NotUtf8 => t!("{subject} is not UTF-8 text", subject = subject),
            Unreadable => t!("{subject} cannot be read", subject = subject),
            UnknownFile => t!("{subject} is not a file the spec defines here; it is ignored", subject = subject),
            LimitExceeded => t!("past a limit: {subject}", subject = subject),
            UnsupportedVersion => t!("schemaVersion {subject} is not one Axel reads (it reads \"0.2.0\" and Warp's \"v1alpha1\")", subject = subject),
            WarpAlphaRename => t!("read as 0.2.0: {subject}", subject = subject),
            YamlSyntax => t!("not valid YAML: {subject}", subject = subject),
            Frontmatter => t!("frontmatter: {subject}", subject = subject),
            Schema => t!("does not match the spec's schema: {subject}", subject = subject),
            XAxel => t!("x-axel: {subject}", subject = subject),
            ForemanCount => t!("a factory needs exactly one foreman worker; found {subject}", subject = subject),
            SpawnableByWithBlueprint => t!("worker {subject} declares spawnableBy, which the spec forbids when a blueprint exists", subject = subject),
            SpawnableByUnknown => t!("spawnableBy names {subject}, which is not a worker", subject = subject),
            RunnerMissing => t!("runner {subject} has no file under runners/", subject = subject),
            RepositoryUndeclared => t!("requiredRepos names {subject}, which factory.yaml does not declare", subject = subject),
            CodeForgeRequired => t!("{subject} must name its codeForge", subject = subject),
            RootNotForeman => t!("the blueprint's root worker {subject} is not the foreman", subject = subject),
            StageNameDuplicate => t!("stage name {subject} is used more than once in the blueprint", subject = subject),
            StageWorkerUnknown => t!("stage worker {subject} is not a worker", subject = subject),
            EdgeTarget => t!("edge to {subject}, which is not a sibling stage or end", subject = subject),
            StartToEnd => t!("start.to may not target end ({subject})", subject = subject),
            EndUnreachable => t!("end cannot be reached from start in scope {subject}", subject = subject),
            ScopeStaffing => t!("worker containment: {subject}", subject = subject),
            PromptFileMissing => t!("prompt file {subject} does not exist", subject = subject),
            AutomationTarget => t!("automation targets {subject}, which does not exist", subject = subject),
            AutomationStageWithoutBlueprint => t!("automation targets stage {subject}, but factory.yaml has no blueprint", subject = subject),
            ScheduleUnnamed => t!("more than one schedule in automation {subject} omits a name", subject = subject),
            ScorerTarget => t!("scorer targets {subject}, which does not exist", subject = subject),
            ScorerNameDuplicate => t!("scorer name {subject} is used more than once", subject = subject),
            ScorerLabels => t!("scorer labels: {subject}", subject = subject),
            ScorerRubric => t!("scorer {subject} has an empty rubric", subject = subject),
            SuiteNameDuplicate => t!("benchmark suite name {subject} is used more than once", subject = subject),
            SuiteTarget => t!("benchmark suite targets {subject}, which does not exist", subject = subject),
            SuiteTasks => t!("benchmark tasks: {subject}", subject = subject),
            SuiteConfiguration => t!("benchmark configuration: {subject}", subject = subject),
            WebhookHeader => t!("deliveryIdHeader {subject} is not a valid, credential-free header name", subject = subject),
            Extends => t!("{subject} uses extends; shared components are not supported yet", subject = subject),
            Hooks => t!("{subject}: Axel cannot enforce a hook format yet, so the spec requires refusing it", subject = subject),
            NetworkPolicy => t!("{subject}: Axel cannot restrict egress", subject = subject),
            SpawnableBy => t!("spawnableBy on {subject}: Axel's team reach cannot express it yet", subject = subject),
            ComputerUse => t!("runner {subject} asks for computer use, which Axel does not provide", subject = subject),
            McpUrl => t!("MCP server {subject} is reached by URL; Axel passes stdio servers only", subject = subject),
            NotApplied => t!("{subject} has no effect in a local runtime", subject = subject),
            Truncated => t!("{subject} more diagnostics not shown", subject = subject),
        };
        text.to_string()
    }
}

/// One finding, located in the tree.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub code: DiagnosticCode,
    pub category: Category,
    /// Relative to the factory root; empty for the tree as a whole.
    pub file: PathBuf,
    /// A YAML path inside the file (`blueprint.stages.spec.to`); empty for the file.
    pub pointer: String,
    pub message: String,
}

/// The findings of one load, bounded by [`DIAGNOSTICS_MAX`]. Counts by
/// severity include what was dropped, so a dropped `Error` still fails.
#[derive(Debug, Default)]
pub(crate) struct Diagnostics {
    items: Vec<Diagnostic>,
    dropped: u32,
    errors: u32,
    unsupported: u32,
}

impl Diagnostics {
    pub fn push(&mut self, code: DiagnosticCode, file: &Path, pointer: &str, subject: &str) {
        match code.severity() {
            Severity::Error => self.errors = self.errors.saturating_add(1),
            Severity::Unsupported => self.unsupported = self.unsupported.saturating_add(1),
            Severity::Note => {}
        }
        // One slot stays free for the closing "and N more" note.
        if self.items.len() as u32 >= DIAGNOSTICS_MAX - 1 {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.items.push(Diagnostic {
            severity: code.severity(),
            code,
            category: code.category(),
            file: file.to_path_buf(),
            pointer: pointer.to_string(),
            message: code.message(subject),
        });
    }

    pub fn has_errors(&self) -> bool {
        self.errors > 0
    }

    pub fn has_unsupported(&self) -> bool {
        self.unsupported > 0
    }

    pub fn finish(mut self) -> (Vec<Diagnostic>, bool, bool) {
        if self.dropped > 0 {
            let code = DiagnosticCode::Truncated;
            self.items.push(Diagnostic {
                severity: code.severity(),
                code,
                category: code.category(),
                file: PathBuf::new(),
                pointer: String::new(),
                message: code.message(&self.dropped.to_string()),
            });
        }
        assert!(self.items.len() as u32 <= DIAGNOSTICS_MAX, "the diagnostics list stays bounded");
        (self.items, self.errors > 0, self.unsupported > 0)
    }
}
