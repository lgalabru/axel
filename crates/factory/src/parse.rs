//! From the files of a tree to the raw types: find each resource by its path
//! (spec §2), parse YAML and frontmatter, read Warp's `v1alpha1` label as
//! 0.2.0 through its closed list of renames, then deserialize.

use std::path::Path;

use serde::de::DeserializeOwned;
use serde_norway::{Mapping, Value};

use crate::diagnostic::{DiagnosticCode, Diagnostics};
use crate::model::SourceVersion;
use crate::raw;
use crate::read::Tree;
use crate::{SCHEMA_VERSION, SCHEMA_VERSION_WARP_ALPHA};

/// A resource whose identity comes from its path, with its Markdown body when
/// the format has one.
#[derive(Debug)]
pub(crate) struct Named<T> {
    pub name: String,
    pub file: String,
    pub value: T,
    pub body: String,
}

/// Every resource of a tree that parsed. A file that failed is reported and
/// left out, so later checks see only what was readable.
#[derive(Debug)]
pub(crate) struct Parsed {
    pub version: SourceVersion,
    pub factory: raw::Factory,
    pub workers: Vec<Named<raw::Worker>>,
    pub automations: Vec<Named<raw::Automation>>,
    pub runners: Vec<Named<raw::Runner>>,
    pub webhooks: Vec<Named<raw::Webhook>>,
    pub scorers: Vec<Named<raw::Scorer>>,
    pub suites: Vec<Named<raw::Suite>>,
    /// `(suite slug, task slug, task)`.
    pub tasks: Vec<(String, Named<raw::Task>)>,
    /// Skill names under `skills/` (shared) and `workers/<name>/skills/`.
    pub skills: Vec<(Option<String>, String)>,
    /// Files that hold a resource but failed to parse; a check that needs
    /// them must not report them a second time as missing.
    pub broken: Vec<String>,
}

/// The kind of file a path holds, per the layout of spec §2.
#[derive(Debug, PartialEq, Eq)]
enum Slot {
    Worker(String),
    WorkerSkill(String, String),
    Automation(String),
    Runner(String),
    Webhook(String),
    Scorer(String),
    Suite(String),
    Task(String, String),
    SharedSkill(String),
    /// Inside a resource directory but not a file the spec defines there.
    Unknown,
    /// Outside the resource directories: prompts, READMEs. Read on demand.
    Free,
}

fn slot(path: &str) -> Slot {
    let parts: Vec<&str> = path.split('/').collect();
    let yaml_name = |name: &str| name.strip_suffix(".yaml").map(str::to_string);
    match parts.as_slice() {
        ["workers", name, "worker.md"] => Slot::Worker(name.to_string()),
        ["workers", name, "skills", skill, ..] => Slot::WorkerSkill(name.to_string(), skill.to_string()),
        ["workers", ..] => Slot::Unknown,
        ["automations", name, "automation.md"] => Slot::Automation(name.to_string()),
        ["automations", ..] => Slot::Unknown,
        ["runners", file] => yaml_name(file).map_or(Slot::Unknown, Slot::Runner),
        ["runners", ..] => Slot::Unknown,
        ["webhooks", file] => yaml_name(file).map_or(Slot::Unknown, Slot::Webhook),
        ["webhooks", ..] => Slot::Unknown,
        ["scorers", slug, "scorer.md"] => Slot::Scorer(slug.to_string()),
        ["scorers", ..] => Slot::Unknown,
        ["benchmarks", suite, "suite.yaml"] => Slot::Suite(suite.to_string()),
        ["benchmarks", suite, "tasks", file] => {
            yaml_name(file).map_or(Slot::Unknown, |task| Slot::Task(suite.to_string(), task))
        }
        ["benchmarks", ..] => Slot::Unknown,
        ["skills", skill, ..] => Slot::SharedSkill(skill.to_string()),
        _ => Slot::Free,
    }
}

/// Parses the tree. `None` when `factory.yaml` itself is missing, unreadable
/// or of an unknown revision: nothing else can be judged without it.
pub(crate) fn parse(root: &Path, tree: &Tree, diagnostics: &mut Diagnostics) -> Option<Parsed> {
    let Some(text) = tree.get("factory.yaml") else {
        let root_text = root.display().to_string();
        diagnostics.push(DiagnosticCode::MissingFactory, Path::new(""), "", &root_text);
        return None;
    };
    let mut value = yaml(text, "factory.yaml", diagnostics)?;
    let version = version(&mut value, diagnostics)?;
    if version == SourceVersion::WarpV1Alpha1 {
        warp_alpha::factory(&mut value, diagnostics);
    }
    let factory: raw::Factory = typed(value, "factory.yaml", diagnostics)?;
    let mut parsed = Parsed {
        version,
        factory,
        workers: Vec::new(),
        automations: Vec::new(),
        runners: Vec::new(),
        webhooks: Vec::new(),
        scorers: Vec::new(),
        suites: Vec::new(),
        tasks: Vec::new(),
        skills: Vec::new(),
        broken: Vec::new(),
    };
    for (path, text) in &tree.files {
        place(path, text, &mut parsed, diagnostics);
    }
    parsed.skills.dedup();
    Some(parsed)
}

fn place(path: &str, text: &str, parsed: &mut Parsed, diagnostics: &mut Diagnostics) {
    let alpha = parsed.version == SourceVersion::WarpV1Alpha1;
    match slot(path) {
        Slot::Worker(name) => {
            let fix = |v: &mut Value, d: &mut Diagnostics| {
                if alpha {
                    warp_alpha::worker(v, path, d)
                }
            };
            push_markdown(path, text, name, fix, &mut parsed.workers, &mut parsed.broken, diagnostics);
        }
        Slot::Automation(name) => {
            push_markdown(path, text, name, |_, _| {}, &mut parsed.automations, &mut parsed.broken, diagnostics);
        }
        Slot::Scorer(slug) => {
            let slug_for_fix = slug.clone();
            let fix = move |v: &mut Value, d: &mut Diagnostics| {
                if alpha {
                    warp_alpha::scorer(v, path, &slug_for_fix, d)
                }
            };
            push_markdown(path, text, slug, fix, &mut parsed.scorers, &mut parsed.broken, diagnostics);
        }
        Slot::Runner(name) => push_yaml(path, text, name, &mut parsed.runners, &mut parsed.broken, diagnostics),
        Slot::Webhook(name) => push_yaml(path, text, name, &mut parsed.webhooks, &mut parsed.broken, diagnostics),
        Slot::Suite(slug) => push_yaml(path, text, slug, &mut parsed.suites, &mut parsed.broken, diagnostics),
        Slot::Task(suite, task) => {
            let mut one = Vec::new();
            push_yaml(path, text, task, &mut one, &mut parsed.broken, diagnostics);
            parsed.tasks.extend(one.into_iter().map(|t| (suite.clone(), t)));
        }
        Slot::WorkerSkill(worker, skill) => parsed.skills.push((Some(worker), skill)),
        Slot::SharedSkill(skill) => parsed.skills.push((None, skill)),
        Slot::Unknown => diagnostics.push(DiagnosticCode::UnknownFile, Path::new(path), "", path),
        Slot::Free => {}
    }
}

fn push_yaml<T: DeserializeOwned>(
    path: &str,
    text: &str,
    name: String,
    out: &mut Vec<Named<T>>,
    broken: &mut Vec<String>,
    diagnostics: &mut Diagnostics,
) {
    let value = yaml(text, path, diagnostics).and_then(|v| typed(v, path, diagnostics));
    match value {
        Some(value) => out.push(Named { name, file: path.to_string(), value, body: String::new() }),
        None => broken.push(path.to_string()),
    }
}

fn push_markdown<T: DeserializeOwned>(
    path: &str,
    text: &str,
    name: String,
    fix: impl FnOnce(&mut Value, &mut Diagnostics),
    out: &mut Vec<Named<T>>,
    broken: &mut Vec<String>,
    diagnostics: &mut Diagnostics,
) {
    let Some((front, body)) = frontmatter(text, path, diagnostics) else {
        broken.push(path.to_string());
        return;
    };
    let Some(mut value) = yaml(front, path, diagnostics) else {
        broken.push(path.to_string());
        return;
    };
    fix(&mut value, diagnostics);
    match typed(value, path, diagnostics) {
        Some(value) => out.push(Named { name, file: path.to_string(), value, body: body.to_string() }),
        None => broken.push(path.to_string()),
    }
}

/// Splits `---` frontmatter from the body (spec §3), reusing `AXEL.md`'s rule.
fn frontmatter<'a>(text: &'a str, path: &str, diagnostics: &mut Diagnostics) -> Option<(&'a str, &'a str)> {
    match axel_config::split_frontmatter(text) {
        Ok((Some(front), body)) => Some((front, body)),
        Ok((None, _)) => {
            diagnostics.push(DiagnosticCode::Frontmatter, Path::new(path), "", "the file must begin with ---");
            None
        }
        Err(_) => {
            diagnostics.push(DiagnosticCode::Frontmatter, Path::new(path), "", "no closing --- fence");
            None
        }
    }
}

/// Parses YAML into a value. Mappings refuse duplicate keys at every level
/// (spec §3); an empty document is an empty mapping.
pub(crate) fn yaml(text: &str, path: &str, diagnostics: &mut Diagnostics) -> Option<Value> {
    if text.trim().is_empty() {
        return Some(Value::Mapping(Mapping::new()));
    }
    match serde_norway::from_str::<Value>(text) {
        Ok(Value::Null) => Some(Value::Mapping(Mapping::new())),
        Ok(value @ Value::Mapping(_)) => Some(value),
        Ok(_) => {
            diagnostics.push(DiagnosticCode::Schema, Path::new(path), "", "the document must be a mapping");
            None
        }
        Err(error) => {
            diagnostics.push(DiagnosticCode::YamlSyntax, Path::new(path), "", &error.to_string());
            None
        }
    }
}

fn typed<T: DeserializeOwned>(value: Value, path: &str, diagnostics: &mut Diagnostics) -> Option<T> {
    match serde_norway::from_value::<T>(value) {
        Ok(value) => Some(value),
        Err(error) => {
            diagnostics.push(DiagnosticCode::Schema, Path::new(path), "", &error.to_string());
            None
        }
    }
}

/// Reads `schemaVersion`; Warp's label is rewritten to 0.2.0 in the value.
fn version(value: &mut Value, diagnostics: &mut Diagnostics) -> Option<SourceVersion> {
    let declared = value.get("schemaVersion").cloned();
    match declared.as_ref().and_then(Value::as_str) {
        Some(SCHEMA_VERSION) => Some(SourceVersion::V0_2_0),
        Some(SCHEMA_VERSION_WARP_ALPHA) => {
            set(value, "schemaVersion", Value::String(SCHEMA_VERSION.into()));
            Some(SourceVersion::WarpV1Alpha1)
        }
        _ => {
            let shown = declared.map_or("(missing)".to_string(), |v| serde_norway::to_string(&v).unwrap_or_default());
            let file = Path::new("factory.yaml");
            diagnostics.push(DiagnosticCode::UnsupportedVersion, file, "schemaVersion", shown.trim());
            None
        }
    }
}

fn set(value: &mut Value, key: &str, new: Value) {
    if let Value::Mapping(map) = value {
        map.insert(Value::String(key.into()), new);
    }
}

/// The renames that read Warp's `v1alpha1` files as 0.2.0, measured on all 22
/// of its published examples (RFD 0011, "What we learned"). Each is reported
/// as a note; nothing outside this list is rewritten, so any other difference
/// still fails the 0.2.0 schema.
mod warp_alpha {
    use super::*;

    const FACTORY_KEYS: [&str; 3] = ["alias", "credentialStrategy", "github"];

    pub fn factory(value: &mut Value, diagnostics: &mut Diagnostics) {
        for key in FACTORY_KEYS {
            move_to_extension(value, key, "factory.yaml", "", diagnostics);
        }
        if let Some(defaults) = value.get_mut("workerDefaults") {
            move_to_extension(defaults, "workerHost", "factory.yaml", "workerDefaults.", diagnostics);
        }
    }

    pub fn worker(value: &mut Value, path: &str, diagnostics: &mut Diagnostics) {
        if let Some(Value::String(role)) = value.get_mut("workerRole") {
            let lower = role.to_ascii_lowercase();
            if lower != *role {
                let subject = format!("workerRole {role} → {lower}");
                diagnostics.push(DiagnosticCode::WarpAlphaRename, Path::new(path), "workerRole", &subject);
                *role = lower;
            }
        }
        let source = value.get_mut("harness").and_then(|h| h.get_mut("auth")).and_then(|a| a.get_mut("source"));
        if let Some(source) = source
            && source.as_str() == Some("managedSecret")
        {
            *source = Value::String("secret".into());
            let pointer = "harness.auth.source";
            diagnostics.push(DiagnosticCode::WarpAlphaRename, Path::new(path), pointer, "managedSecret → secret");
        }
    }

    pub fn scorer(value: &mut Value, path: &str, slug: &str, diagnostics: &mut Diagnostics) {
        move_to_extension(value, "selfImprovement", path, "", diagnostics);
        if value.get("name").is_none() {
            set(value, "name", Value::String(slug.to_string()));
            let subject = format!("name ← {slug}");
            diagnostics.push(DiagnosticCode::WarpAlphaRename, Path::new(path), "name", &subject);
        }
    }

    fn move_to_extension(value: &mut Value, key: &str, path: &str, prefix: &str, diagnostics: &mut Diagnostics) {
        let Value::Mapping(map) = value else { return };
        let Some(moved) = map.remove(key) else { return };
        let extension = map
            .entry(Value::String("x-warp".into()))
            .or_insert_with(|| Value::Mapping(Mapping::new()));
        if let Value::Mapping(extension) = extension {
            extension.insert(Value::String(key.into()), moved);
        }
        let subject = format!("{prefix}{key} → {prefix}x-warp.{key}");
        diagnostics.push(DiagnosticCode::WarpAlphaRename, Path::new(path), &format!("{prefix}{key}"), &subject);
    }
}
