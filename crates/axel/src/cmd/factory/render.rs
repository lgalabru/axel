//! Drawing `axel factory check` for a person: the factory at a glance, its
//! workers, its blueprint as a flow, its automations, then what is wrong and
//! a one-line verdict. Pure: the same load and width give the same text.

use std::fmt::Write as _;
use std::path::Path;

use axel_factory::{
    Blueprint, DiagnosticCode, EdgeTarget, EffectiveFactory, Loaded, NextChooser, ScopeId, Severity, SourceVersion,
    StageBody, StageId, Trigger, WorkerRole,
};
use axel_i18n::t;
use console::Style;
use unicode_width::UnicodeWidthStr;

/// The statement RFD 0002 and 0011 require first, in English for `--json`.
pub const NOTICE_EN: &str = "Axel runs harnesses as your user and is not a sandbox.";

/// Colour, or none (not a terminal, `NO_COLOR`, tests).
pub struct Paint {
    enabled: bool,
}

impl Paint {
    pub fn new(enabled: bool) -> Paint {
        Paint { enabled }
    }

    fn with(&self, text: &str, style: Style) -> String {
        if self.enabled { style.apply_to(text).to_string() } else { text.to_string() }
    }

    fn bold(&self, text: &str) -> String {
        self.with(text, Style::new().bold())
    }
    fn dim(&self, text: &str) -> String {
        self.with(text, Style::new().dim())
    }
    fn worker(&self, text: &str) -> String {
        self.with(text, Style::new().cyan())
    }
    fn gate(&self, text: &str) -> String {
        self.with(text, Style::new().yellow())
    }
    fn good(&self, text: &str) -> String {
        self.with(text, Style::new().green())
    }
    fn bad(&self, text: &str) -> String {
        self.with(text, Style::new().red().bold())
    }
    fn owner(&self, text: &str) -> String {
        self.with(text, Style::new().magenta())
    }
    fn title(&self, text: &str) -> String {
        self.with(text, Style::new().bold().underlined())
    }
}

pub fn check(root: &Path, loaded: &Loaded, paint: &Paint, width: usize) -> String {
    let mut out = String::new();
    line(&mut out, &paint.dim(t!("Axel runs harnesses as your user and is not a sandbox.")));
    line(&mut out, "");
    match &loaded.factory {
        Some(factory) => {
            header(&mut out, factory, paint);
            workers(&mut out, factory, paint, width);
            match &factory.blueprint {
                Some(blueprint) => self::blueprint(&mut out, factory, blueprint, paint, width),
                None => section(&mut out, t!("Blueprint"), &paint.dim(t!("none: the foreman decides how work gets done")), paint),
            }
            automations(&mut out, factory, paint, width);
        }
        None => line(&mut out, &format!("{} {}", paint.bad("◆"), paint.bold(&root.display().to_string()))),
    }
    diagnostics(&mut out, loaded, paint, width);
    line(&mut out, &verdict(loaded, paint));
    // Every line fits the width, whatever drew it.
    out.lines().map(|l| fit_styled(l, width) + "\n").collect()
}

fn line(out: &mut String, text: &str) {
    let _ = writeln!(out, "{text}"); // writing to a String cannot fail
}

fn line_fit(out: &mut String, width: usize, text: &str) {
    line(out, &fit_styled(text, width));
}

fn section(out: &mut String, title: &str, body: &str, paint: &Paint) {
    line(out, "");
    line(out, &paint.title(title));
    line(out, &format!("  {body}"));
}

fn header(out: &mut String, factory: &EffectiveFactory, paint: &Paint) {
    line(out, &format!("{} {}", paint.good("◆"), paint.bold(&factory.name)));
    let version = match factory.source_version {
        SourceVersion::V0_2_0 => "0.2.0".to_string(),
        SourceVersion::WarpV1Alpha1 => "v1alpha1 → 0.2.0".to_string(),
    };
    let facts = [
        factory.handle.clone(),
        t!("spec {version}", version = version).to_string(),
        t!("digest {digest}", digest = factory.digest.short()).to_string(),
    ];
    line(out, &format!("  {}", paint.dim(&facts.join(" · "))));
    let stages = factory.blueprint.as_ref().map_or(0, |b| b.stages.len());
    let counts = [
        count(factory.workers.len(), t!("1 worker"), t!("{n} workers", n = factory.workers.len())),
        count(stages, t!("1 stage"), t!("{n} stages", n = stages)),
        count(factory.automations.len(), t!("1 automation"), t!("{n} automations", n = factory.automations.len())),
        count(factory.repositories.len(), t!("1 repository"), t!("{n} repositories", n = factory.repositories.len())),
    ];
    line(out, &format!("  {}", counts.join(" · ")));
}

fn count(n: usize, one: impl ToString, many: impl ToString) -> String {
    if n == 1 { one.to_string() } else { many.to_string() }
}

fn workers(out: &mut String, factory: &EffectiveFactory, paint: &Paint, width: usize) {
    line(out, "");
    line(out, &paint.title(t!("Workers")));
    let name_width = factory.workers.iter().map(|w| w.name.width()).max().unwrap_or(0);
    for worker in &factory.workers {
        let marker = if worker.role == WorkerRole::Foreman { paint.gate("★") } else { " ".to_string() };
        let harness = &worker.harness;
        let mut parts = vec![harness.kind.clone().unwrap_or_else(|| t!("default harness").to_string())];
        parts.extend(harness.model.clone());
        parts.extend(harness.reasoning_level.clone());
        let mut extra = Vec::new();
        if let Some(mode) = worker.mode {
            extra.push(mode.as_str().to_string());
        }
        if !worker.skills.is_empty() {
            extra.push(t!("skills {list}", list = worker.skills.join(", ")).to_string());
        }
        let name = format!("{:<name_width$}", worker.name);
        line_fit(
            out,
            width,
            format!(
                "  {marker} {}  {:<9}  {}  {}",
                paint.worker(&name),
                worker.role.as_str(),
                parts.join(" · "),
                paint.dim(&extra.join(" · "))
            )
            .trim_end(),
        );
    }
}

fn blueprint(out: &mut String, factory: &EffectiveFactory, blueprint: &Blueprint, paint: &Paint, width: usize) {
    line(out, "");
    line(out, &paint.title(t!("Blueprint")));
    let drawing = Drawing { factory, blueprint, paint, width };
    drawing.scope(out, blueprint.root, "  ");
}

struct Drawing<'a> {
    factory: &'a EffectiveFactory,
    blueprint: &'a Blueprint,
    paint: &'a Paint,
    width: usize,
}

impl Drawing<'_> {
    /// One scope: its start, each stage with its edges, its end. Nested
    /// scopes recurse; the depth is bounded by `SCOPE_DEPTH_MAX` at load.
    fn scope(&self, out: &mut String, scope: ScopeId, prefix: &str) {
        let paint = self.paint;
        let scope = self.blueprint.scope(scope);
        line(out, &format!("{prefix}{} {}", paint.good("▶"), paint.bold("start")));
        let start: Vec<(EdgeTarget, Option<&str>)> = scope.start.iter().map(|e| (e.target, e.when.as_deref())).collect();
        self.edges(out, &format!("{prefix}│"), &start);
        for &stage in &scope.stages {
            self.stage(out, stage, prefix);
        }
        line(out, &format!("{prefix}{} {}", paint.good("■"), paint.good("end")));
    }

    fn stage(&self, out: &mut String, id: StageId, prefix: &str) {
        let paint = self.paint;
        let stage = self.blueprint.stage(id);
        let mut head = format!("{prefix}{} {}", paint.bold("●"), paint.bold(&stage.name));
        if let Some(display) = &stage.display_name {
            let _ = write!(head, " {}", paint.dim(display));
        }
        let worker = &self.factory.worker(stage.worker).name;
        let _ = write!(head, "  {}", paint.worker(worker));
        if self.blueprint.runs_inline(id) && matches!(stage.body, StageBody::Leaf { .. }) {
            let _ = write!(head, " {}", paint.dim(t!("(same session)")));
        }
        for gate in &stage.gates {
            let mark = if gate.when.is_some() { format!("⏸ {}?", gate.name) } else { format!("⏸ {}", gate.name) };
            let _ = write!(head, "  {}", paint.gate(&mark));
        }
        if stage.next == NextChooser::Owner && stage.to.len() > 1 {
            let _ = write!(head, "  {}", paint.owner(t!("⇄ you pick the next step")));
        }
        if let Some(visits) = stage.visits_max {
            let _ = write!(head, "  {}", paint.dim(&t!("at most {n} visits", n = visits)));
        }
        line(out, &head);
        if let StageBody::Scope { scope } = stage.body {
            self.scope(out, scope, &format!("{prefix}│ "));
        }
        let to: Vec<(EdgeTarget, Option<&str>)> = stage.to.iter().map(|e| (e.target, e.when.as_deref())).collect();
        self.edges(out, &format!("{prefix}│"), &to);
    }

    fn edges(&self, out: &mut String, rail: &str, edges: &[(EdgeTarget, Option<&str>)]) {
        let paint = self.paint;
        let names: Vec<String> = edges.iter().map(|(t, _)| self.target_name(*t)).collect();
        let name_width = names.iter().map(|n| n.width()).max().unwrap_or(0);
        for (index, ((target, when), name)) in edges.iter().zip(&names).enumerate() {
            let branch = if index + 1 == edges.len() { "└─▶" } else { "├─▶" };
            let shown = match target {
                EdgeTarget::End => paint.good(&format!("{name:<name_width$}")),
                EdgeTarget::Stage(_) => paint.bold(&format!("{name:<name_width$}")),
            };
            let lead = format!("{rail}   {branch} ");
            let used = lead.width() + name_width + 2;
            let condition = when.map(|w| fit(w, self.width.saturating_sub(used))).unwrap_or_default();
            line(out, format!("{lead}{shown}  {}", paint.dim(&condition)).trim_end());
        }
    }

    fn target_name(&self, target: EdgeTarget) -> String {
        match target {
            EdgeTarget::End => "end".to_string(),
            EdgeTarget::Stage(id) => self.blueprint.stage(id).name.clone(),
        }
    }
}

fn automations(out: &mut String, factory: &EffectiveFactory, paint: &Paint, width: usize) {
    if factory.automations.is_empty() {
        return;
    }
    line(out, "");
    line(out, &paint.title(t!("Automations")));
    for automation in &factory.automations {
        let target = match (&automation.stage, automation.worker) {
            (Some(stage), _) => t!("stage {stage}", stage = stage).to_string(),
            (None, Some(worker)) => factory.worker(worker).name.clone(),
            (None, None) => String::new(),
        };
        let scheduled = automation.triggers.iter().any(|t| matches!(t, Trigger::Schedule { .. }));
        let what: Vec<String> = automation
            .triggers
            .iter()
            .map(|trigger| match trigger {
                Trigger::Schedule { cron, .. } => cron.clone(),
                Trigger::Event { provider, event } => format!("{provider} · {event}"),
            })
            .collect();
        let icon = if scheduled { "⏰" } else { "⚡" };
        let mut text = format!("  {icon} {}  → {}", paint.bold(&automation.name), paint.worker(&target));
        if let Some(budget) = automation.budget_usd {
            let _ = write!(text, "  ${budget}");
        }
        if !automation.enabled {
            let _ = write!(text, "  {}", paint.dim(t!("disabled")));
        }
        if !scheduled {
            let _ = write!(text, "  {}", paint.dim(t!("declared, not armed")));
        }
        line(out, &fit_styled(&text, width));
        line(out, &format!("     {}", paint.dim(&fit(&what.join(", "), width.saturating_sub(5)))));
    }
}

fn diagnostics(out: &mut String, loaded: &Loaded, paint: &Paint, width: usize) {
    if loaded.diagnostics.is_empty() {
        return;
    }
    line(out, "");
    line(out, &paint.title(t!("Diagnostics")));
    for severity in [Severity::Error, Severity::Unsupported, Severity::Note] {
        let mark = match severity {
            Severity::Error => paint.bad("✗"),
            Severity::Unsupported => paint.gate("!"),
            Severity::Note => paint.dim("·"),
        };
        let mut shown_notes: Vec<&str> = Vec::new();
        for diagnostic in loaded.diagnostics.iter().filter(|d| d.severity == severity) {
            if diagnostic.code == DiagnosticCode::WarpAlphaRename {
                continue;
            }
            // Notes that say the same thing about several files are one line.
            let same = loaded.diagnostics.iter().filter(|d| d.severity == severity && d.message == diagnostic.message).count();
            if severity == Severity::Note && same > 1 {
                if !shown_notes.contains(&diagnostic.message.as_str()) {
                    shown_notes.push(&diagnostic.message);
                    line(out, &format!("  {mark} {}  {}", fit(&diagnostic.message, width.saturating_sub(10)), paint.dim(&format!("×{same}"))));
                }
                continue;
            }
            let mut place = diagnostic.file.display().to_string();
            if !diagnostic.pointer.is_empty() {
                let _ = write!(place, " · {}", diagnostic.pointer);
            }
            if !place.is_empty() {
                line(out, &format!("  {mark} {}", paint.bold(&place)));
                line(out, &format!("    {}", fit(&diagnostic.message, width.saturating_sub(4))));
            } else {
                line(out, &format!("  {mark} {}", fit(&diagnostic.message, width.saturating_sub(4))));
            }
        }
    }
    let renames = loaded.diagnostics.iter().filter(|d| d.code == DiagnosticCode::WarpAlphaRename).count();
    if renames > 0 {
        let text = count(renames, t!("read as 0.2.0 through 1 rename of Warp's v1alpha1"), t!("read as 0.2.0 through {n} renames of Warp's v1alpha1", n = renames));
        line(out, &format!("  {} {}", paint.dim("·"), paint.dim(&text)));
    }
}

fn verdict(loaded: &Loaded, paint: &Paint) -> String {
    let text = match loaded.exit_code() {
        0 => format!("{} {}", paint.good("✓"), t!("Ready: valid, and Axel can honor everything it declares.")),
        1 => format!("{} {}", paint.gate("!"), t!("Valid, but Axel cannot honor the parts marked unsupported.")),
        _ => format!("{} {}", paint.bad("✗"), t!("Not valid: nothing can be applied or run until the errors are fixed.")),
    };
    format!("\n{text}")
}

/// `text` cut to `width` columns, with an ellipsis when cut.
fn fit(text: &str, width: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.width() <= width {
        return flat;
    }
    let mut out = String::new();
    for c in flat.chars() {
        if out.width() + c.to_string().width() + 1 > width {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// Like [`fit`] for a line that may hold colour codes: measured without them.
fn fit_styled(text: &str, width: usize) -> String {
    if console::measure_text_width(text) <= width {
        return text.to_string();
    }
    console::truncate_str(text, width, "…").to_string()
}
