//! Deterministic tests: every tree is built in a temporary directory, no
//! network, no clock. The `codes` table triggers every `DiagnosticCode`, and
//! `the_table_covers_every_code` keeps it complete.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::limits::*;
use crate::*;

mod oracle;

/// A tree as a map from relative path to text, plus files that are not text.
#[derive(Clone)]
struct Files(BTreeMap<String, String>, BTreeMap<String, Vec<u8>>);

impl Files {
    fn base() -> Files {
        let mut files = BTreeMap::new();
        files.insert("factory.yaml".into(), BASE_FACTORY.into());
        files.insert("workers/foreman/worker.md".into(), "---\nworkerRole: foreman\n---\nYou coordinate.\n".into());
        files.insert(
            "workers/implementer/worker.md".into(),
            "---\nworkerRole: implement\nharness:\n  type: claude-code\n  model: opus\n---\nYou build.\n".into(),
        );
        files.insert("stages/implement.md".into(), "Implement the change and open a PR.\n".into());
        Files(files, BTreeMap::new())
    }

    fn set_bytes(mut self, path: &str, bytes: &[u8]) -> Files {
        self.1.insert(path.into(), bytes.to_vec());
        self
    }

    fn set(mut self, path: &str, text: &str) -> Files {
        self.0.insert(path.into(), text.into());
        self
    }

    fn remove(mut self, path: &str) -> Files {
        self.0.remove(path);
        self
    }

    /// Replaces exactly one occurrence of `from` in `path`.
    fn edit(mut self, path: &str, from: &str, to: &str) -> Files {
        let text = self.0.get_mut(path).unwrap_or_else(|| panic!("no file {path}"));
        assert_eq!(text.matches(from).count(), 1, "{from:?} occurs once in {path}");
        *text = text.replace(from, to);
        self
    }

    fn write(&self) -> tempfile::TempDir {
        let directory = tempfile::tempdir().expect("a temporary directory");
        for (path, text) in &self.0 {
            let full = directory.path().join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, text).unwrap();
        }
        for (path, bytes) in &self.1 {
            let full = directory.path().join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, bytes).unwrap();
        }
        directory
    }

    fn load(&self) -> Loaded {
        let directory = self.write();
        load(directory.path())
    }
}

const BASE_FACTORY: &str = r#"schemaVersion: "0.2.0"
name: Acme Engineering
repositories:
  - owner: acme
    name: api
workerDefaults:
  model: auto
blueprint:
  worker: foreman
  start:
    to: triage
  stages:
    triage:
      worker: implementer
      prompt: Triage the request.
      to:
        - stage: implement
          when: A change is needed.
        - stage: end
          when: It was only a question.
    implement:
      worker: implementer
      prompt:
        file: stages/implement.md
      gates:
        approval:
          prompt: Approve the change?
          outputs: approved or revise
      to: end
"#;

fn codes(loaded: &Loaded) -> Vec<DiagnosticCode> {
    loaded.diagnostics.iter().map(|d| d.code).collect()
}

fn assert_code(files: &Files, code: DiagnosticCode) {
    let loaded = files.load();
    assert!(codes(&loaded).contains(&code), "expected {code:?}, got {:#?}", loaded.diagnostics);
    match code.severity() {
        Severity::Error => assert_eq!(loaded.exit_code(), 2),
        Severity::Unsupported => assert!(loaded.exit_code() >= 1),
        Severity::Note => {}
    }
}

fn warp_examples() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/warp");
    let mut out: Vec<PathBuf> =
        fs::read_dir(root).unwrap().filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    out.sort();
    out
}

// --- the base tree --------------------------------------------------------

#[test]
fn the_base_tree_loads_with_no_diagnostic() {
    let loaded = Files::base().load();
    assert!(loaded.diagnostics.is_empty(), "{:#?}", loaded.diagnostics);
    assert_eq!(loaded.exit_code(), 0);
    let factory = loaded.factory.expect("a factory");
    assert_eq!(factory.name, "Acme Engineering");
    assert_eq!(factory.handle, "acme-engineering");
    assert_eq!(factory.source_version, SourceVersion::V0_2_0);
    assert_eq!(factory.worker(factory.foreman).name, "foreman");
    let names: Vec<&str> = factory.workers.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["foreman", "implementer"], "workers are sorted by name");
}

#[test]
fn the_blueprint_graph_keeps_order_edges_gates_and_prompts() {
    let factory = Files::base().load().factory.unwrap();
    let blueprint = factory.blueprint.as_ref().unwrap();
    let triage = blueprint.stage_id("triage").unwrap();
    let implement = blueprint.stage_id("implement").unwrap();
    let root = blueprint.scope(blueprint.root);
    assert_eq!(root.worker, factory.foreman);
    assert_eq!(root.start, vec![Edge { target: EdgeTarget::Stage(triage), when: None }]);
    let stage = blueprint.stage(triage);
    assert_eq!(stage.to.len(), 2);
    assert_eq!(stage.to[0].target, EdgeTarget::Stage(implement), "edges keep their declared order");
    assert_eq!(stage.to[1].target, EdgeTarget::End);
    assert!(!blueprint.runs_inline(triage), "a different worker runs as a child");
    let implement = blueprint.stage(implement);
    assert_eq!(implement.gates.len(), 1);
    assert_eq!(implement.gates[0].when, None, "a gate without when always opens");
    let StageBody::Leaf { prompt, prompt_file } = &implement.body else { panic!("a leaf") };
    assert_eq!(prompt, "Implement the change and open a PR.\n");
    assert_eq!(prompt_file.as_deref(), Some("stages/implement.md"));
}

#[test]
fn a_stage_run_by_its_scope_worker_runs_inline() {
    let files = Files::base().edit("factory.yaml", "      worker: implementer\n      prompt: Triage", "      worker: foreman\n      prompt: Triage");
    let factory = files.load().factory.unwrap();
    let blueprint = factory.blueprint.unwrap();
    assert!(blueprint.runs_inline(blueprint.stage_id("triage").unwrap()));
}

#[test]
fn a_nested_scope_is_built_with_its_own_driver() {
    let factory = Files::base()
        .set("workers/reviewer/worker.md", "---\nworkerRole: review\n---\nReview.\n")
        .edit(
            "factory.yaml",
            "      gates:\n",
            "      gates:\n        scoping:\n          when: Unclear.\n          prompt: Clarify?\n          outputs: answers\n",
        )
        .edit(
            "factory.yaml",
            "      to: end\n",
            "      to: checks\n    checks:\n      worker: reviewer\n      to: end\n      start:\n        to: review\n      stages:\n        review:\n          worker: implementer\n          prompt: Review it.\n          to: end\n",
        )
        .load()
        .factory
        .unwrap();
    let blueprint = factory.blueprint.unwrap();
    let checks = blueprint.stage(blueprint.stage_id("checks").unwrap());
    let StageBody::Scope { scope } = checks.body else { panic!("a scope") };
    let nested = blueprint.scope(scope);
    assert_eq!(factory.workers[usize::from(nested.worker.0)].name, "reviewer");
    assert_eq!(nested.depth, 2);
    assert_eq!(nested.wrapper, blueprint.stage_id("checks"));
    assert_eq!(blueprint.stage(blueprint.stage_id("implement").unwrap()).gates[0].name, "scoping");
}

#[test]
fn the_digest_is_stable_and_changes_with_any_byte() {
    let first = Files::base().load().factory.unwrap().digest;
    let again = Files::base().load().factory.unwrap().digest;
    assert_eq!(first, again);
    let edited = Files::base().edit("stages/implement.md", "PR.", "PR!").load().factory.unwrap().digest;
    assert_ne!(first, edited);
    assert_eq!(first.to_string().len(), 64);
    assert_eq!(first.short().len(), 12);
}

#[test]
fn local_directories_are_never_read() {
    let mut files = Files::base();
    for directory in LOCAL_DIRECTORIES {
        files = files.set(&format!("{directory}/x/factory.yaml"), "not: [valid");
    }
    let loaded = files.load();
    assert!(loaded.diagnostics.is_empty(), "{:#?}", loaded.diagnostics);
}

#[test]
fn hidden_files_and_directories_are_skipped() {
    let loaded = Files::base().set(".git/config", "x").set("workers/.DS_Store", "x").load();
    assert!(loaded.diagnostics.is_empty(), "{:#?}", loaded.diagnostics);
}

// --- inheritance (spec §4) ------------------------------------------------

fn implementer(files: &Files) -> Worker {
    let factory = files.load().factory.expect("loads");
    factory.workers.iter().find(|w| w.name == "implementer").unwrap().clone()
}

#[test]
fn model_shorthand_selects_the_default_harness() {
    let files = Files::base().set("workers/implementer/worker.md", "---\nworkerRole: implement\n---\nBuild.\n");
    let harness = implementer(&files).harness;
    assert_eq!(harness, Harness { kind: None, model: Some("auto".into()), reasoning_level: None, secret: None });
}

#[test]
fn a_harness_override_merges_field_by_field_and_null_clears() {
    let files = Files::base()
        .edit("factory.yaml", "  model: auto\n", "  harness:\n    type: claude-code\n    model: opus\n    reasoningLevel: high\n")
        .set("workers/implementer/worker.md", "---\nworkerRole: implement\nharness:\n  model: sonnet\n  reasoningLevel: null\n---\nBuild.\n");
    let harness = implementer(&files).harness;
    assert_eq!(harness.kind.as_deref(), Some("claude-code"), "type inherits");
    assert_eq!(harness.model.as_deref(), Some("sonnet"));
    assert_eq!(harness.reasoning_level, None, "null clears an inherited reasoning level");
}

#[test]
fn a_worker_model_replaces_the_default_harness() {
    let files = Files::base()
        .edit("factory.yaml", "  model: auto\n", "  harness:\n    type: claude-code\n    model: opus\n")
        .set("workers/implementer/worker.md", "---\nworkerRole: implement\nmodel: gpt\n---\nBuild.\n");
    assert_eq!(implementer(&files).harness, Harness { model: Some("gpt".into()), ..Harness::default() });
}

#[test]
fn lists_replace_and_an_empty_list_clears() {
    let base = Files::base()
        .edit("factory.yaml", "  model: auto\n", "  model: auto\n  secrets: [A, B]\n  runner: small\n")
        .set("runners/small.yaml", "platform:\n  linux:\n    dockerImage: ubuntu\n")
        .set("runners/big.yaml", "platform:\n  linux:\n    dockerImage: ubuntu\n");
    let inherited = implementer(&base.clone().set("workers/implementer/worker.md", "---\nworkerRole: implement\n---\nB\n"));
    assert_eq!(inherited.secrets, ["A", "B"]);
    assert_eq!(inherited.runner.as_deref(), Some("small"));
    let replaced = implementer(&base.clone().set(
        "workers/implementer/worker.md",
        "---\nworkerRole: implement\nsecrets: [C]\nrunner: big\n---\nB\n",
    ));
    assert_eq!(replaced.secrets, ["C"]);
    assert_eq!(replaced.runner.as_deref(), Some("big"));
    let cleared = implementer(&base.set("workers/implementer/worker.md", "---\nworkerRole: implement\nsecrets: []\nrunner: null\n---\nB\n"));
    assert!(cleared.secrets.is_empty());
    assert_eq!(cleared.runner.as_deref(), Some("small"), "a null runner inherits");
}

#[test]
fn a_worker_skill_wins_over_a_shared_skill_of_the_same_name() {
    let files = Files::base()
        .set("skills/github/SKILL.md", "shared")
        .set("skills/style/SKILL.md", "shared")
        .set("workers/implementer/skills/github/SKILL.md", "own");
    let worker = implementer(&files);
    assert_eq!(worker.skills, ["github", "style"], "own first, then shared, no duplicate");
}

#[test]
fn x_axel_policy_is_read_with_its_defaults() {
    let files = Files::base()
        .edit("factory.yaml", "workerDefaults:", "x-axel:\n  handle: sf\n  limits:\n    startsMax: 10\nworkerDefaults:")
        .edit("factory.yaml", "blueprint:\n", "blueprint:\n  x-axel:\n    next: owner\n")
        .edit("factory.yaml", "      prompt: Triage the request.\n", "      prompt: Triage the request.\n      x-axel:\n        next: agent\n        visitsMax: 2\n")
        .set("workers/implementer/worker.md", "---\nworkerRole: implement\nx-axel:\n  mode: supervised\n---\nB\n");
    let factory = files.load().factory.unwrap();
    assert_eq!(factory.handle, "sf");
    assert_eq!(factory.limits.starts_max, 10);
    assert_eq!(factory.limits.stage_visits_max, FactoryLimits::default().stage_visits_max);
    let blueprint = factory.blueprint.as_ref().unwrap();
    let triage = blueprint.stage(blueprint.stage_id("triage").unwrap());
    assert_eq!((triage.next, triage.visits_max), (NextChooser::Agent, Some(2)), "a stage overrides the default");
    assert_eq!(blueprint.stage(blueprint.stage_id("implement").unwrap()).next, NextChooser::Owner);
    assert_eq!(factory.workers.iter().find(|w| w.name == "implementer").unwrap().mode, Some(Mode::Supervised));
}

// --- Warp's examples (v1alpha1) -------------------------------------------

#[test]
fn every_warp_example_loads_as_0_2_0_through_the_renames() {
    let examples = warp_examples();
    assert_eq!(examples.len(), 22, "the vendored set is complete");
    for example in examples {
        let loaded = load(&example);
        let errors: Vec<_> = loaded.diagnostics.iter().filter(|d| d.severity != Severity::Note).collect();
        assert!(errors.is_empty(), "{}: {errors:#?}", example.display());
        assert!(codes(&loaded).contains(&DiagnosticCode::WarpAlphaRename), "{} reports its renames", example.display());
        let factory = loaded.factory.unwrap_or_else(|| panic!("{} loads", example.display()));
        assert_eq!(factory.source_version, SourceVersion::WarpV1Alpha1);
    }
}

#[test]
fn the_renames_apply_only_to_v1alpha1_trees() {
    let files = Files::base().set("workers/foreman/worker.md", "---\nworkerRole: FOREMAN\n---\nX\n");
    assert_code(&files, DiagnosticCode::Schema);
    let alpha = files.edit("factory.yaml", "\"0.2.0\"", "v1alpha1");
    let loaded = alpha.load();
    assert_eq!(loaded.exit_code(), 0, "{:#?}", loaded.diagnostics);
}

#[test]
fn a_v1alpha1_tree_with_an_unknown_key_still_fails() {
    let files = Files::base().edit("factory.yaml", "\"0.2.0\"", "v1alpha1").edit("factory.yaml", "name: Acme", "agentType: x\nname: Acme");
    assert_code(&files, DiagnosticCode::Schema);
}

// --- parsing --------------------------------------------------------------

#[test]
fn duplicate_keys_are_refused_at_every_level() {
    let top = Files::base().edit("factory.yaml", "name: Acme Engineering\n", "name: Acme Engineering\nname: Again\n");
    assert_code(&top, DiagnosticCode::YamlSyntax);
    let extension = Files::base().edit("factory.yaml", "workerDefaults:", "x-a: 1\nx-a: 2\nworkerDefaults:");
    assert_code(&extension, DiagnosticCode::YamlSyntax);
    let nested = Files::base().edit("factory.yaml", "    name: api\n", "    name: api\n    name: web\n");
    assert_code(&nested, DiagnosticCode::YamlSyntax);
    let frontmatter = Files::base().set("workers/foreman/worker.md", "---\nworkerRole: foreman\nworkerRole: foreman\n---\nX\n");
    assert_code(&frontmatter, DiagnosticCode::YamlSyntax);
}

#[test]
fn extension_keys_are_kept_and_other_unknown_keys_refused() {
    let kept = Files::base().edit("factory.yaml", "workerDefaults:", "x-vendor: { anything: [1, 2] }\nworkerDefaults:");
    assert_eq!(kept.load().exit_code(), 0);
    let refused = Files::base().edit("factory.yaml", "workerDefaults:", "vendor: 1\nworkerDefaults:");
    let loaded = refused.load();
    assert!(loaded.diagnostics.iter().any(|d| d.code == DiagnosticCode::Schema && d.message.contains("vendor")));
}

#[test]
fn an_empty_frontmatter_is_an_empty_mapping() {
    let files = Files::base().set("workers/helper/worker.md", "---\n---\nHelp.\n");
    let factory = files.load().factory.unwrap();
    let helper = factory.workers.iter().find(|w| w.name == "helper").unwrap();
    assert_eq!(helper.role, WorkerRole::Custom, "an omitted role is custom");
    assert_eq!(helper.prompt, "Help.");
}

#[test]
fn a_path_inside_the_root_resolves_and_one_outside_does_not() {
    assert_eq!(crate::read::resolve_inside("stages/a.md").as_deref(), Some("stages/a.md"));
    assert_eq!(crate::read::resolve_inside("./stages/../stages/a.md").as_deref(), Some("stages/a.md"));
    assert_eq!(crate::read::resolve_inside("../a.md"), None);
    assert_eq!(crate::read::resolve_inside("/etc/passwd"), None);
    assert_eq!(crate::read::resolve_inside("stages/../../a.md"), None);
}

#[cfg(unix)]
#[test]
fn a_symlink_is_refused_and_not_followed() {
    let directory = Files::base().write();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.md"), "secret").unwrap();
    std::os::unix::fs::symlink(outside.path(), directory.path().join("skills")).unwrap();
    let loaded = load(directory.path());
    assert!(codes(&loaded).contains(&DiagnosticCode::Symlink));
    assert_eq!(loaded.exit_code(), 2);
}

// --- limits: at the bound loads, past it is refused -------------------------

fn with_workers(count: u32) -> Files {
    let mut files = Files::base();
    // The base has 2 workers.
    for index in 2..count {
        files = files.set(&format!("workers/w{index:02}/worker.md"), "---\n---\nX\n");
    }
    files
}

#[test]
fn workers_max_is_enforced_at_its_bound() {
    assert_eq!(with_workers(WORKERS_MAX).load().exit_code(), 0);
    assert_code(&with_workers(WORKERS_MAX + 1), DiagnosticCode::LimitExceeded);
}

fn with_automations(count: u32) -> Files {
    let mut files = Files::base();
    for index in 0..count {
        let text = "---\ntriggers:\n  - provider: schedule\n    event: cron_fired\n    schedule:\n      cron: \"0 9 * * 1\"\n---\nGo.\n";
        files = files.set(&format!("automations/a{index:02}/automation.md"), text);
    }
    files
}

#[test]
fn automations_max_is_enforced_at_its_bound() {
    assert_eq!(with_automations(AUTOMATIONS_MAX).load().exit_code(), 0);
    assert_code(&with_automations(AUTOMATIONS_MAX + 1), DiagnosticCode::LimitExceeded);
}

/// A linear chain of `count` stages, all run by the foreman.
fn with_stages(count: u32) -> Files {
    let mut yaml = String::from("schemaVersion: \"0.2.0\"\nname: Chain\nrepositories: []\nworkerDefaults:\n  model: auto\nblueprint:\n  worker: foreman\n  start:\n    to: s0\n  stages:\n");
    for index in 0..count {
        let next = if index + 1 == count { "end".to_string() } else { format!("s{}", index + 1) };
        yaml.push_str(&format!("    s{index}:\n      worker: foreman\n      prompt: Go.\n      to: {next}\n"));
    }
    Files::base().set("factory.yaml", &yaml)
}

#[test]
fn stages_max_is_enforced_at_its_bound() {
    assert_eq!(with_stages(STAGES_MAX).load().exit_code(), 0);
    assert_code(&with_stages(STAGES_MAX + 1), DiagnosticCode::LimitExceeded);
}

fn with_edges(count: u32) -> Files {
    let edges: String =
        (0..count).map(|i| format!("        - stage: end\n          when: Case {i}.\n")).collect();
    Files::base().edit(
        "factory.yaml",
        "      to:\n        - stage: implement\n          when: A change is needed.\n        - stage: end\n          when: It was only a question.\n",
        &format!("      to:\n        - stage: implement\n          when: A change is needed.\n{edges}"),
    )
}

#[test]
fn edges_per_stage_max_is_enforced_at_its_bound() {
    assert_eq!(with_edges(EDGES_PER_STAGE_MAX - 1).load().exit_code(), 0);
    assert_code(&with_edges(EDGES_PER_STAGE_MAX), DiagnosticCode::LimitExceeded);
}

fn with_gates(count: u32) -> Files {
    let gates: String =
        (0..count).map(|i| format!("        g{i}:\n          prompt: Ok?\n          outputs: yes or no\n")).collect();
    Files::base().edit(
        "factory.yaml",
        "        approval:\n          prompt: Approve the change?\n          outputs: approved or revise\n",
        &gates,
    )
}

#[test]
fn gates_per_stage_max_is_enforced_at_its_bound() {
    assert_eq!(with_gates(GATES_PER_STAGE_MAX).load().exit_code(), 0);
    assert_code(&with_gates(GATES_PER_STAGE_MAX + 1), DiagnosticCode::LimitExceeded);
}

/// Scopes nested `depth` deep in total (the root counts as 1), each driven by
/// its own worker so containment holds.
fn with_depth(depth: u32) -> Files {
    let mut files = Files::base();
    for level in 2..=depth {
        files = files.set(&format!("workers/d{level}/worker.md"), "---\n---\nX\n");
    }
    let top = nested_stage(2, depth, 6);
    let yaml = format!(
        "schemaVersion: \"0.2.0\"\nname: Deep\nrepositories: []\nworkerDefaults:\n  model: auto\nblueprint:\n  worker: foreman\n  start:\n    to: top\n  stages:\n    top:\n{top}"
    );
    files.set("factory.yaml", &yaml)
}

/// The body of a stage at nesting `level`: a scope driven by `d<level>` until
/// `depth` is reached, then a leaf.
fn nested_stage(level: u32, depth: u32, indent: usize) -> String {
    let pad = " ".repeat(indent);
    if level > depth {
        return format!("{pad}worker: implementer\n{pad}prompt: Go.\n{pad}to: end\n");
    }
    let inner = nested_stage(level + 1, depth, indent + 4);
    format!("{pad}worker: d{level}\n{pad}to: end\n{pad}start:\n{pad}  to: n{level}\n{pad}stages:\n{pad}  n{level}:\n{inner}")
}

#[test]
fn scope_depth_max_is_enforced_at_its_bound() {
    let at = with_depth(SCOPE_DEPTH_MAX).load();
    assert_eq!(at.exit_code(), 0, "{:#?}", at.diagnostics);
    assert_code(&with_depth(SCOPE_DEPTH_MAX + 1), DiagnosticCode::LimitExceeded);
}

#[test]
fn tree_files_max_is_enforced_at_its_bound() {
    let mut files = Files::base();
    let base_count = files.0.len() as u32;
    for index in 0..(TREE_FILES_MAX - base_count) {
        files = files.set(&format!("docs/f{index:04}.md"), "x");
    }
    assert_eq!(files.load().exit_code(), 0);
    assert_code(&files.set("docs/one-more.md", "x"), DiagnosticCode::LimitExceeded);
}

#[test]
fn tree_depth_max_is_enforced_at_its_bound() {
    let at = (0..TREE_DEPTH_MAX).map(|i| format!("d{i}")).collect::<Vec<_>>().join("/");
    assert_eq!(Files::base().set(&format!("{at}/x.md"), "x").load().exit_code(), 0);
    assert_code(&Files::base().set(&format!("{at}/past/x.md"), "x"), DiagnosticCode::LimitExceeded);
}

#[test]
fn file_bytes_max_is_enforced_at_its_bound() {
    let at = "x".repeat(FILE_BYTES_MAX as usize);
    assert_eq!(Files::base().set("docs/big.md", &at).load().exit_code(), 0);
    assert_code(&Files::base().set("docs/big.md", &format!("{at}x")), DiagnosticCode::LimitExceeded);
}

#[test]
fn automation_prompt_bytes_max_is_enforced_at_its_bound() {
    let head = "---\ntriggers:\n  - provider: schedule\n    event: cron_fired\n    schedule:\n      cron: \"@daily\"\n---\n";
    let at = Files::base().set("automations/a/automation.md", &format!("{head}{}", "x".repeat(AUTOMATION_PROMPT_BYTES_MAX)));
    assert_eq!(at.load().exit_code(), 0);
    let past = Files::base().set("automations/a/automation.md", &format!("{head}{}", "x".repeat(AUTOMATION_PROMPT_BYTES_MAX + 1)));
    assert_code(&past, DiagnosticCode::LimitExceeded);
}

#[test]
fn diagnostics_are_bounded_and_a_dropped_error_still_fails() {
    let mut files = Files::base();
    for index in 0..DIAGNOSTICS_MAX {
        files = files.set(&format!("runners/r{index:03}.yml"), "x"); // each an UnknownFile note
    }
    let files = files.edit("factory.yaml", "  model: auto\n", "  model: auto\n  runner: missing\n");
    let loaded = files.load();
    assert_eq!(loaded.diagnostics.len() as u32, DIAGNOSTICS_MAX);
    assert_eq!(loaded.diagnostics.last().unwrap().code, DiagnosticCode::Truncated);
    assert_eq!(loaded.exit_code(), 2, "the dropped RunnerMissing error still counts");
}

#[test]
fn autonomy_defaults_to_propose_and_reads_dispatch() {
    assert_eq!(Files::base().load().factory.unwrap().autonomy, Autonomy::Propose);
    let dispatch = Files::base().edit("factory.yaml", "workerDefaults:", "x-axel:\n  autonomy: dispatch\nworkerDefaults:");
    assert_eq!(dispatch.load().factory.unwrap().autonomy, Autonomy::Dispatch);
    let unknown = Files::base().edit("factory.yaml", "workerDefaults:", "x-axel:\n  autonomy: whatever\nworkerDefaults:");
    assert_code(&unknown, DiagnosticCode::XAxel);
}

#[test]
fn x_axel_limits_are_bounded() {
    let zero = Files::base().edit("factory.yaml", "workerDefaults:", "x-axel:\n  limits:\n    startsMax: 0\nworkerDefaults:");
    assert_code(&zero, DiagnosticCode::XAxel);
    let past = Files::base().edit(
        "factory.yaml",
        "workerDefaults:",
        &format!("x-axel:\n  limits:\n    startsMax: {}\nworkerDefaults:", RUN_STARTS_MAX + 1),
    );
    assert_code(&past, DiagnosticCode::XAxel);
}

// --- every diagnostic code --------------------------------------------------

/// One tree per code that triggers it.
fn code_cases() -> Vec<(DiagnosticCode, Files)> {
    use DiagnosticCode::*;
    let auto = "---\ntriggers:\n  - provider: schedule\n    event: cron_fired\n    schedule:\n      cron: \"@daily\"\n---\nGo.\n";
    let scorer = |extra: &str| format!("---\nname: Q\nworkers: [implementer]\nlabels:\n  - value: good\n    score: 1\n  - value: bad\n    score: 0\npassingScore: 0.5\n{extra}---\nJudge it.\n");
    let suite = |extra: &str| format!("name: S\nworker: implementer\ntasks: [t1]\n{extra}");
    let task = "title: T\nprompt: Do it.\nsuccessCriteria: Done.\n";
    let linux = "platform:\n  linux:\n    dockerImage: ubuntu\n";
    vec![
        (MissingFactory, Files::base().remove("factory.yaml")),
        (NotUtf8, Files::base().set_bytes("stages/bad.md", &[0xff, 0xfe, 0x00])),
        (UnknownFile, Files::base().set("workers/foreman/notes.md", "x")),
        (LimitExceeded, with_workers(WORKERS_MAX + 1)),
        (UnsupportedVersion, Files::base().edit("factory.yaml", "\"0.2.0\"", "\"0.3.0\"")),
        (WarpAlphaRename, Files::base().edit("factory.yaml", "\"0.2.0\"", "v1alpha1").set("workers/foreman/worker.md", "---\nworkerRole: FOREMAN\n---\nX\n")),
        (YamlSyntax, Files::base().set("runners/r.yaml", "a: [1")),
        (Frontmatter, Files::base().set("workers/foreman/worker.md", "---\nworkerRole: foreman\nYou coordinate.\n")),
        (Schema, Files::base().edit("factory.yaml", "  model: auto\n", "  model: auto\n  harness: { type: x, model: y }\n")),
        (XAxel, Files::base().edit("factory.yaml", "workerDefaults:", "x-axel:\n  limitz: {}\nworkerDefaults:")),
        (ForemanCount, Files::base().set("workers/implementer/worker.md", "---\nworkerRole: foreman\n---\nX\n")),
        (SpawnableByWithBlueprint, Files::base().set("workers/implementer/worker.md", "---\nspawnableBy: [foreman]\n---\nX\n")),
        (SpawnableByUnknown, no_blueprint().set("workers/implementer/worker.md", "---\nspawnableBy: [ghost]\n---\nX\n")),
        (RunnerMissing, Files::base().edit("factory.yaml", "  model: auto\n", "  model: auto\n  runner: ghost\n")),
        (RepositoryUndeclared, Files::base().set("workers/implementer/worker.md", "---\nrequiredRepos: [{ owner: acme, name: web }]\n---\nX\n")),
        (CodeForgeRequired, Files::base().edit("factory.yaml", "repositories:", "codeForges: [github, gitlab]\nrepositories:")),
        (RootNotForeman, Files::base().edit("factory.yaml", "  worker: foreman\n", "  worker: implementer\n")),
        (StageNameDuplicate, Files::base().edit("factory.yaml", "        - stage: end\n          when: It was only a question.\n", "        - stage: end\n          when: It was only a question.\n    nest:\n      worker: implementer\n      to: end\n      start:\n        to: triage\n      stages:\n        triage:\n          worker: foreman\n          prompt: x\n          to: end\n")),
        (StageWorkerUnknown, Files::base().edit("factory.yaml", "      worker: implementer\n      prompt: Triage", "      worker: ghost\n      prompt: Triage")),
        (EdgeTarget, Files::base().edit("factory.yaml", "        - stage: implement\n", "        - stage: ghost\n")),
        (StartToEnd, Files::base().edit("factory.yaml", "    to: triage\n", "    to: end\n")),
        (EndUnreachable, Files::base().edit("factory.yaml", "      to: end\n", "      to: implement\n").edit("factory.yaml", "        - stage: end\n          when: It was only a question.\n", "        - stage: implement\n          when: It was only a question.\n")),
        (ScopeStaffing, Files::base().edit("factory.yaml", "      to: end\n", "      to: nest\n    nest:\n      worker: foreman\n      to: end\n      start:\n        to: inner\n      stages:\n        inner:\n          worker: implementer\n          prompt: x\n          to: end\n")),
        (PromptFileMissing, Files::base().remove("stages/implement.md")),
        (PathEscapesRoot, Files::base().edit("factory.yaml", "file: stages/implement.md", "file: ../implement.md")),
        (AutomationTarget, Files::base().set("automations/a/automation.md", &auto.replace("triggers:", "worker: ghost\ntriggers:"))),
        (AutomationStageWithoutBlueprint, no_blueprint().set("automations/a/automation.md", &auto.replace("triggers:", "stage: triage\ntriggers:"))),
        (ScheduleUnnamed, Files::base().set("automations/a/automation.md", "---\ntriggers:\n  - provider: schedule\n    event: cron_fired\n    schedule: { cron: \"@daily\" }\n  - provider: schedule\n    event: cron_fired\n    schedule: { cron: \"@hourly\" }\n---\nGo.\n")),
        (ScorerTarget, Files::base().set("scorers/q/scorer.md", &scorer("").replace("[implementer]", "[ghost]"))),
        (ScorerNameDuplicate, Files::base().set("scorers/a/scorer.md", &scorer("")).set("scorers/b/scorer.md", &scorer(""))),
        (ScorerLabels, Files::base().set("scorers/q/scorer.md", &scorer("").replace("score: 0\n", "score: 1\n"))),
        (ScorerRubric, Files::base().set("scorers/q/scorer.md", &scorer("").replace("Judge it.\n", ""))),
        (SuiteNameDuplicate, Files::base().set("benchmarks/a/suite.yaml", &suite("")).set("benchmarks/a/tasks/t1.yaml", task).set("benchmarks/b/suite.yaml", &suite("")).set("benchmarks/b/tasks/t1.yaml", task)),
        (SuiteTarget, Files::base().set("benchmarks/a/suite.yaml", &suite("").replace("worker: implementer", "worker: ghost")).set("benchmarks/a/tasks/t1.yaml", task)),
        (SuiteTasks, Files::base().set("benchmarks/a/suite.yaml", &suite(""))),
        (SuiteConfiguration, Files::base().set("benchmarks/a/suite.yaml", &suite("configurations:\n  - name: c\n    workers:\n      - worker: ghost\n        model: m\n")).set("benchmarks/a/tasks/t1.yaml", task)),
        (WebhookHeader, Files::base().set("webhooks/w.yaml", "secretName: S\ndeliveryIdHeader: Authorization\n")),
        (Extends, Files::base().set("workers/implementer/worker.md", "---\nextends: warp/core/task-worker@^1\n---\n")),
        (Hooks, Files::base().edit("factory.yaml", "  model: auto\n", "  model: auto\n  hooks: [{ format: cursor, path: /hooks }]\n")),
        (NetworkPolicy, Files::base().edit("factory.yaml", "workerDefaults:", "networkPolicy: {}\nworkerDefaults:")),
        (SpawnableBy, no_blueprint().set("workers/implementer/worker.md", "---\nspawnableBy: [foreman]\n---\nX\n")),
        (ComputerUse, Files::base().set("runners/r.yaml", &format!("{linux}capabilities:\n  computerUse: true\n"))),
        (McpUrl, Files::base().edit("factory.yaml", "workerDefaults:", "mcpServers:\n  docs: { url: \"https://docs.example\" }\nworkerDefaults:")),
        (NotApplied, Files::base().edit("factory.yaml", "repositories:", "integrations: [{ type: slack }]\nrepositories:")),
        (Truncated, {
            let mut files = Files::base();
            for index in 0..DIAGNOSTICS_MAX {
                files = files.set(&format!("runners/r{index:03}.yml"), "x");
            }
            files
        }),
        (Unreadable, unreadable_case()),
        (Symlink, Files::base()),
    ]
}

fn no_blueprint() -> Files {
    let text = BASE_FACTORY.split("blueprint:").next().unwrap().to_string();
    Files::base().set("factory.yaml", &text)
}

/// A directory that cannot be listed. On Unix a mode of 000 does it; the case
/// is skipped when running as root, which ignores modes.
fn unreadable_case() -> Files {
    Files::base().set("docs/UNREADABLE", "")
}

#[test]
fn every_code_is_triggered_by_its_case() {
    for (code, files) in code_cases() {
        // These need the file system itself changed; their own tests cover
        // them: `an_unreadable_directory_is_reported`, `a_symlink_is_refused_and_not_followed`.
        if matches!(code, DiagnosticCode::Unreadable | DiagnosticCode::Symlink) {
            continue;
        }
        assert_code(&files, code);
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_directory_is_reported() {
    use std::os::unix::fs::PermissionsExt;
    let directory = unreadable_case().write();
    let locked = directory.path().join("docs");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let readable_anyway = fs::read_dir(&locked).is_ok(); // running as root
    let loaded = load(directory.path());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    if !readable_anyway {
        assert!(codes(&loaded).contains(&DiagnosticCode::Unreadable), "{:#?}", loaded.diagnostics);
        assert_eq!(loaded.exit_code(), 2);
    }
}

#[test]
fn the_table_covers_every_code() {
    let covered: Vec<DiagnosticCode> = code_cases().into_iter().map(|(code, _)| code).collect();
    for code in DiagnosticCode::ALL {
        assert!(covered.contains(code), "no case triggers {code:?}");
    }
}

#[test]
fn unsupported_declarations_exit_one_without_errors() {
    let loaded = Files::base().edit("factory.yaml", "workerDefaults:", "networkPolicy: {}\nworkerDefaults:").load();
    assert_eq!(loaded.exit_code(), 1);
    assert!(loaded.factory.is_some(), "an unsupported declaration still yields the factory for display");
}

#[test]
fn the_support_table_names_each_field_once() {
    let mut fields: Vec<&str> = SUPPORT.iter().map(|e| e.field).collect();
    let count = fields.len();
    fields.sort();
    fields.dedup();
    assert_eq!(fields.len(), count);
}
