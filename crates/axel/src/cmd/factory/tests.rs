use std::path::{Path, PathBuf};

use axel_factory::{Mode, load};
use axel_store::RuntimeMode;

use super::CheckJson;
use super::render::{self, Paint};

fn warp(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../factory/tests/fixtures/warp").join(name)
}

fn draw(root: &Path, width: usize) -> String {
    render::check(root, &load(root), &Paint::new(false), width)
}

#[test]
fn check_draws_the_blueprint_as_a_flow() {
    let text = draw(&warp("blueprint-human-gate"), 100);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.contains(&"  ▶ start"), "{text}");
    assert!(lines.contains(&"  │   └─▶ prepare"), "{text}");
    assert!(lines.iter().any(|l| l.starts_with("  ● prepare  foreman") && l.contains("⏸ audience-choice")), "{text}");
    assert!(lines.contains(&"  ■ end"), "{text}");
    assert!(lines.iter().any(|l| l.starts_with("  ★ foreman")), "the foreman is starred: {text}");
    assert!(lines.last().unwrap().starts_with("✓ "), "a ready verdict closes it: {text}");
}

#[test]
fn check_draws_a_nested_scope_inside_its_stage() {
    let text = draw(&warp("warp-default-blueprint"), 120);
    assert!(text.contains("  ● work  task-worker"), "{text}");
    assert!(text.contains("  │ ● triage  task-worker"), "the nested stages sit on the scope's rail: {text}");
    assert!(text.contains("  │ ■ end"), "{text}");
}

#[test]
fn check_marks_errors_and_ends_with_the_failing_verdict() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("factory.yaml"),
        "schemaVersion: \"0.2.0\"\nname: X\nrepositories: []\nworkerDefaults:\n  model: auto\n",
    )
    .unwrap();
    let text = draw(directory.path(), 100);
    assert!(text.contains("  ✗ workers"), "the missing foreman is an error: {text}");
    assert!(text.lines().last().unwrap().starts_with("✗ "), "{text}");
}

#[test]
fn every_line_fits_the_width() {
    for width in [40, 60, 100] {
        let text = draw(&warp("warp-default-blueprint"), width);
        for line in text.lines() {
            assert!(console::measure_text_width(line) <= width, "{width}: {line:?}");
        }
    }
}

#[test]
fn check_json_has_a_stable_shape() {
    let root = warp("blueprint-linear");
    let loaded = load(&root);
    let json = serde_json::to_value(CheckJson::of(&root, &loaded)).unwrap();
    let keys: Vec<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
    for key in ["format", "root", "exit_code", "notice", "factory", "diagnostics", "support"] {
        assert!(keys.contains(&key), "missing {key}: {keys:?}");
    }
    assert_eq!(json["format"], 1);
    assert_eq!(json["exit_code"], 0);
    assert_eq!(json["notice"], render::NOTICE_EN);
    let diagnostic = &json["diagnostics"][0];
    for key in ["severity", "code", "category", "file", "pointer", "message"] {
        assert!(diagnostic.get(key).is_some(), "a diagnostic has {key}: {diagnostic}");
    }
    assert_eq!(json["factory"]["blueprint"]["stages"][0]["name"], "extract", "stages keep their declared order");
    assert!(json["support"].as_array().unwrap().len() > 10);
}

#[test]
fn factory_modes_are_the_store_runtime_modes() {
    let ours: Vec<&str> = Mode::ALL.iter().map(|m| m.as_str()).collect();
    let store: Vec<&str> = RuntimeMode::ALL.iter().map(|m| m.as_str()).collect();
    assert_eq!(ours, store, "x-axel.mode names exactly the runtime modes");
}
