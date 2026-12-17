//! The upstream JSON Schemas as a test oracle: for every case tree, a file is
//! rejected by our schema checks exactly when the schema rejects it.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value as Json;

use super::{Files, code_cases};
use crate::{Category, DiagnosticCode};

const SCHEMA_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/schemas/0.2.0");
const BASE: &str = "https://axel.invalid/schemas/";

struct Oracle {
    registry: jsonschema::Registry<'static>,
    schemas: BTreeMap<&'static str, Json>,
}

impl Oracle {
    fn new() -> Oracle {
        let mut registry = jsonschema::Registry::new();
        let mut schemas = BTreeMap::new();
        for name in ["common", "factory", "worker", "automation", "runner", "webhook", "scorer", "benchmark-suite", "benchmark-task"] {
            let file = format!("{name}.schema.json");
            let text = std::fs::read_to_string(Path::new(SCHEMA_DIR).join(&file)).unwrap();
            let mut schema: Json = serde_json::from_str(&text).unwrap();
            let uri = format!("{BASE}{file}");
            schema["$id"] = Json::String(uri.clone());
            registry = registry.add(uri, schema.clone()).unwrap();
            schemas.insert(Box::leak(name.to_string().into_boxed_str()) as &str, schema);
        }
        Oracle { registry: registry.prepare().unwrap(), schemas }
    }

    fn accepts(&self, schema: &str, instance: &Json) -> bool {
        let validator = jsonschema::options().with_registry(&self.registry).build(&self.schemas[schema]).unwrap();
        validator.is_valid(instance)
    }
}

/// The schema for a path, and whether the YAML sits in frontmatter.
fn schema_for(path: &str) -> Option<(&'static str, bool)> {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["factory.yaml"] => Some(("factory", false)),
        ["workers", _, "worker.md"] => Some(("worker", true)),
        ["automations", _, "automation.md"] => Some(("automation", true)),
        ["runners", f] if f.ends_with(".yaml") => Some(("runner", false)),
        ["webhooks", f] if f.ends_with(".yaml") => Some(("webhook", false)),
        ["scorers", _, "scorer.md"] => Some(("scorer", true)),
        ["benchmarks", _, "suite.yaml"] => Some(("benchmark-suite", false)),
        ["benchmarks", _, "tasks", f] if f.ends_with(".yaml") => Some(("benchmark-task", false)),
        _ => None,
    }
}

/// The YAML of a file as JSON; `None` when it does not parse (both sides
/// then refuse it, as a syntax error).
fn instance(text: &str, frontmatter: bool) -> Option<Json> {
    let yaml = if frontmatter { axel_config::split_frontmatter(text).ok()?.0? } else { text };
    let value: serde_norway::Value = serde_norway::from_str(yaml).ok()?;
    let value = if value.is_null() { serde_norway::Value::Mapping(Default::default()) } else { value };
    serde_json::to_value(value).ok()
}

#[test]
fn our_schema_checks_agree_with_the_upstream_schemas() {
    let oracle = Oracle::new();
    let mut cases: Vec<(String, Files)> = vec![("base".into(), Files::base())];
    cases.extend(code_cases().into_iter().map(|(code, files)| (format!("{code:?}"), files)));
    let mut compared = 0;
    for (name, files) in cases {
        if files.0.get("factory.yaml").is_some_and(|f| f.contains("v1alpha1")) {
            continue; // Warp's label is read through renames the schema does not know
        }
        let loaded = files.load();
        let rejected = |path: &str| {
            loaded.diagnostics.iter().any(|d| {
                d.file == Path::new(path) && matches!(d.category, Category::Schema | Category::Version)
            })
        };
        let factory_rejected = rejected("factory.yaml");
        for (path, text) in &files.0 {
            let Some((schema, frontmatter)) = schema_for(path) else { continue };
            if factory_rejected && path != "factory.yaml" {
                continue; // nothing else is parsed without a valid factory.yaml
            }
            let Some(json) = instance(text, frontmatter) else { continue };
            let accepted = oracle.accepts(schema, &json);
            assert_eq!(
                accepted,
                !rejected(path),
                "case {name}, {path}: schema {} it, we {}: {:#?}",
                if accepted { "accepts" } else { "rejects" },
                if rejected(path) { "reject it" } else { "accept it" },
                loaded.diagnostics.iter().filter(|d| d.file == Path::new(path)).collect::<Vec<_>>()
            );
            compared += 1;
        }
    }
    assert!(compared > 100, "the oracle compared {compared} files");
    let _ = DiagnosticCode::Schema; // the code the oracle stands behind
}
