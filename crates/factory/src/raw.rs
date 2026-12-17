//! The files of a tree as written, mirroring the 0.2.0 JSON Schemas field for
//! field. Every object rejects keys the schema does not name, except `x-*`
//! extensions, which [`Extensions`] keeps. Rules a field's type cannot carry
//! (one of `model` or `harness`, a gate's `when`, …) are checked by
//! `parse::shape`, so that this module and the schemas reject the same files.
//!
//! The `blueprint` import fields (`params`, `staffing`, `workers`,
//! `gateOverrides`) are kept as plain values: `extends` is unsupported until
//! phase 5, so their inner shape is not checked yet.

use std::collections::BTreeMap;
use std::fmt;

use indexmap::IndexMap;
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::Deserialize;
use serde_norway::Value;

/// The `x-*` keys of one object. Any other key the struct does not name is
/// refused here, which is how the strict core of spec §1 is enforced.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extensions(pub BTreeMap<String, Value>);

impl Extensions {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }
}

impl<'de> Deserialize<'de> for Extensions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ExtensionVisitor;
        impl<'de> Visitor<'de> for ExtensionVisitor {
            type Value = Extensions;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("extension keys starting with x-")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Extensions, A::Error> {
                let mut out = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    if !key.starts_with("x-") {
                        return Err(de::Error::custom(format!("unknown key `{key}`")));
                    }
                    out.insert(key, map.next_value::<Value>()?);
                }
                Ok(Extensions(out))
            }
        }
        deserializer.deserialize_map(ExtensionVisitor)
    }
}

/// A field that distinguishes "omitted" from "null" (spec §4): omitted
/// inherits; `null` inherits or clears, depending on the field.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Patch<T> {
    #[default]
    Absent,
    Null,
    Set(T),
}

impl<T> Patch<T> {
    pub fn is_present(&self) -> bool {
        !matches!(self, Patch::Absent)
    }

    pub fn as_set(&self) -> Option<&T> {
        match self {
            Patch::Set(value) => Some(value),
            _ => None,
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Patch<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Option::<T>::deserialize(deserializer)?.map_or(Patch::Null, Patch::Set))
    }
}

/// A string with at least one non-space character (`nonEmptyString`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Text(pub String);

impl Text {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text.trim().is_empty() {
            return Err(de::Error::custom("expected a non-empty string"));
        }
        Ok(Text(text))
    }
}

pub type McpServers = IndexMap<Text, McpServer>;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Factory {
    pub schema_version: String,
    pub name: Text,
    #[serde(default)]
    pub description: Option<String>,
    pub code_forges: Option<Vec<Text>>,
    pub repositories: Vec<Repository>,
    pub secrets: Option<Vec<Text>>,
    pub mcp_servers: Option<McpServers>,
    pub hooks: Option<Vec<HookSource>>,
    #[serde(default)]
    pub network_policy: Patch<NetworkPolicy>,
    pub cloud_providers: Option<CloudProviders>,
    pub integrations: Option<Vec<Integration>>,
    pub worker_defaults: WorkerDefaults,
    pub scorer_defaults: Option<ScorerDefaults>,
    pub blueprint: Option<Blueprint>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub owner: Text,
    pub name: Text,
    pub code_forge: Option<Text>,
    pub deferred: Option<bool>,
    #[serde(flatten)]
    pub ext: Extensions,
}

/// A `requiredRepos` entry, also a hook source's `repository`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RepoRef {
    pub owner: Text,
    pub name: Text,
    pub code_forge: Option<Text>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct McpServer {
    pub command: Option<Text>,
    pub args: Option<Vec<String>>,
    pub env: Option<BTreeMap<String, String>>,
    pub url: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NetworkPolicy {
    pub allowed_hosts: Option<Vec<Text>>,
    pub denied_hosts: Option<Vec<Text>>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnAsk {
    Deny,
    FailRun,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HookSource {
    pub format: Text,
    pub path: Text,
    pub repository: Option<RepoRef>,
    pub strict: Option<bool>,
    pub on_ask: Option<OnAsk>,
    pub allow_deferred: Option<bool>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CloudProviders {
    pub gcp: Option<Gcp>,
    pub aws: Option<Aws>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Gcp {
    pub project_number: Text,
    pub service_account_email: Option<Text>,
    pub workload_identity_federation_pool_id: Text,
    pub workload_identity_federation_provider_id: Text,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Aws {
    pub role_arn: Text,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Integration {
    #[serde(rename = "type")]
    pub kind: Text,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthSource {
    Secret,
    Environment,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HarnessAuth {
    pub source: Option<AuthSource>,
    pub secret_name: Option<Text>,
    #[serde(flatten)]
    pub ext: Extensions,
}

/// `harnessCommon`: the defaults and the overrides add their own rules.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Harness {
    #[serde(rename = "type", default)]
    pub kind: Patch<String>,
    #[serde(default)]
    pub model: Patch<String>,
    #[serde(default)]
    pub reasoning_level: Patch<String>,
    #[serde(default)]
    pub auth: Patch<HarnessAuth>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WorkerDefaults {
    pub model: Option<Text>,
    pub harness: Option<Harness>,
    #[serde(default)]
    pub runner: Patch<Text>,
    pub secrets: Option<Vec<Text>>,
    pub mcp_servers: Option<McpServers>,
    pub hooks: Option<Vec<HookSource>>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScorerDefaults {
    pub model: Option<Text>,
    #[serde(default)]
    pub runner: Patch<Text>,
    pub secrets: Option<Vec<Text>>,
    pub mcp_servers: Option<McpServers>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Blueprint {
    pub extends: Option<String>,
    pub params: Option<Value>,
    pub staffing: Option<Value>,
    pub workers: Option<Value>,
    pub gate_overrides: Option<Value>,
    pub worker: Option<Text>,
    pub start: Option<Start>,
    pub stages: Option<IndexMap<String, Stage>>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Start {
    pub to: Edges,
    #[serde(flatten)]
    pub ext: Extensions,
}

/// `to`: one stage name, or an ordered list of conditional edges.
#[derive(Clone, Debug, PartialEq)]
pub enum Edges {
    One(Text),
    Many(Vec<ConditionalEdge>),
}

impl<'de> Deserialize<'de> for Edges {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(name) => {
                if name.trim().is_empty() {
                    return Err(de::Error::custom("expected a non-empty stage name"));
                }
                Ok(Edges::One(Text(name)))
            }
            value @ Value::Sequence(_) => {
                let edges: Vec<ConditionalEdge> = serde_norway::from_value(value).map_err(de::Error::custom)?;
                if edges.is_empty() {
                    return Err(de::Error::custom("expected at least one edge"));
                }
                Ok(Edges::Many(edges))
            }
            _ => Err(de::Error::custom("expected a stage name or a list of { stage, when }")),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ConditionalEdge {
    pub stage: Text,
    pub when: Text,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Stage {
    #[serde(default)]
    pub display_name: Patch<Text>,
    #[serde(default)]
    pub description: Option<String>,
    pub worker: Option<Text>,
    pub extends: Option<String>,
    pub params: Option<Value>,
    pub staffing: Option<Value>,
    pub workers: Option<Value>,
    pub gate_overrides: Option<Value>,
    pub inputs: Option<String>,
    pub outputs: Option<String>,
    pub prompt: Option<Prompt>,
    pub gates: Option<IndexMap<Text, Gate>>,
    pub to: Edges,
    pub start: Option<Start>,
    pub stages: Option<IndexMap<String, Stage>>,
    #[serde(flatten)]
    pub ext: Extensions,
}

/// A leaf stage's prompt: inline text, or a file inside the root.
#[derive(Clone, Debug, PartialEq)]
pub enum Prompt {
    Inline(Text),
    File(Text),
}

impl<'de> Deserialize<'de> for Prompt {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct PromptFile {
            file: Text,
            #[serde(flatten)]
            _ext: Extensions,
        }
        match Value::deserialize(deserializer)? {
            Value::String(text) => {
                if text.trim().is_empty() {
                    return Err(de::Error::custom("expected a non-empty prompt"));
                }
                Ok(Prompt::Inline(Text(text)))
            }
            value @ Value::Mapping(_) => {
                let file: PromptFile = serde_norway::from_value(value).map_err(de::Error::custom)?;
                Ok(Prompt::File(file.file))
            }
            _ => Err(de::Error::custom("expected prompt text or { file }")),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Gate {
    pub when: Option<Text>,
    pub prompt: Text,
    pub outputs: Text,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WorkerRole {
    Foreman,
    Triage,
    Spec,
    Implement,
    Review,
    Verify,
    Custom,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Worker {
    pub extends: Option<String>,
    pub params: Option<Value>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub worker_role: Patch<WorkerRole>,
    pub spawnable_by: Option<Vec<Text>>,
    #[serde(default)]
    pub model: Patch<Text>,
    pub harness: Option<Harness>,
    #[serde(default)]
    pub runner: Patch<Text>,
    pub secrets: Option<Vec<Text>>,
    pub mcp_servers: Option<McpServers>,
    pub required_repos: Option<Vec<RepoRef>>,
    pub hooks: Option<Vec<HookSource>>,
    #[serde(default)]
    pub network_policy: Patch<NetworkPolicy>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    #[serde(default)]
    pub display_name: Patch<Text>,
    pub enabled: Option<bool>,
    pub worker: Option<Text>,
    pub stage: Option<Text>,
    #[serde(default)]
    pub model: Patch<Text>,
    pub harness: Option<Harness>,
    #[serde(default)]
    pub runner: Patch<Text>,
    pub secrets: Option<Vec<Text>>,
    pub mcp_servers: Option<McpServers>,
    pub required_repos: Option<Vec<RepoRef>>,
    pub triggers: Vec<Trigger>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Trigger {
    pub provider: Text,
    pub event: Text,
    pub filter: Option<serde_norway::Mapping>,
    pub schedule: Option<InlineSchedule>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct InlineSchedule {
    #[serde(default)]
    pub name: Option<String>,
    pub cron: Text,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Os {
    Linux,
    Macos,
    Windows,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Arch {
    X86_64,
    Aarch64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Runner {
    #[serde(default)]
    pub description: Option<String>,
    pub setup_commands: Option<Vec<Option<String>>>,
    pub instance_shape: Option<InstanceShape>,
    pub capabilities: Option<Capabilities>,
    pub platform: Option<Platform>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InstanceShape {
    pub vcpus: u32,
    pub memory_gb: u32,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub computer_use: Option<bool>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Platform {
    pub os: Option<Os>,
    pub arch: Option<Arch>,
    pub linux: Option<LinuxPlatform>,
    pub mac: Option<MacPlatform>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LinuxPlatform {
    pub docker_image: Text,
    pub registry_credential_secret_name: Option<Text>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MacPlatform {
    pub version: Option<Text>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum AuthMode {
    Token,
    UrlToken,
    Signature,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Webhook {
    pub auth_mode: Option<AuthMode>,
    pub signature_scheme: Option<Text>,
    pub secret_name: Text,
    pub delivery_id_header: Option<Text>,
    pub enabled: Option<bool>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScopeMode {
    Task,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScorerOutput {
    Classification,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Scorer {
    pub name: Text,
    #[serde(default)]
    pub description: Option<String>,
    pub workers: Option<Vec<Text>>,
    pub stages: Option<Vec<Text>>,
    pub scope_mode: Option<ScopeMode>,
    pub output: Option<ScorerOutput>,
    pub labels: Vec<Label>,
    pub passing_score: f64,
    pub sampling_rate: Option<f64>,
    pub model: Option<Text>,
    #[serde(default)]
    pub runner: Patch<Text>,
    pub secrets: Option<Vec<Text>>,
    pub mcp_servers: Option<McpServers>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Label {
    pub value: Text,
    pub score: f64,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Suite {
    pub name: Text,
    #[serde(default)]
    pub description: Option<String>,
    pub worker: Option<Text>,
    pub stage: Option<Text>,
    pub scope_mode: Option<ScopeMode>,
    pub correctness_scorer: Option<CorrectnessScorer>,
    pub configurations: Option<Vec<Configuration>>,
    pub tasks: Option<Vec<Text>>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct CorrectnessScorer {
    pub runner: Option<Text>,
    pub model: Option<Text>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Configuration {
    pub name: Text,
    pub workers: Option<Vec<WorkerOverride>>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WorkerOverride {
    pub worker: Text,
    pub model: Option<Text>,
    pub harness: Option<PinnedHarness>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct PinnedHarness {
    #[serde(rename = "type")]
    pub kind: Text,
    pub model: Text,
    #[serde(default)]
    pub auth: Patch<HarnessAuth>,
    #[serde(flatten)]
    pub ext: Extensions,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub title: Text,
    pub prompt: Text,
    pub success_criteria: Text,
    pub tags: Option<Vec<String>>,
    pub starting_repo_refs: Option<Vec<Value>>,
    #[serde(flatten)]
    pub ext: Extensions,
}
