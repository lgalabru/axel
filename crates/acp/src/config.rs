//! ACP session config options (`configOptions`) for the Claude Code and Codex
//! adapters: the model, the mode, and the reasoning effort, as one list.
//!
//! Clients that read `configOptions` (t3code, Zed) show an effort picker from
//! the `thought_level` category; without it, a client's effort choice never
//! reaches the harness. The model and mode options mirror the older `models`
//! and `modes` the adapters still send, so a client that prefers either view
//! sees the same state.
//!
//! Each adapter applies a change its own way (`session/set_config_option`):
//! Claude Code takes effort live through its control protocol
//! (`apply_flag_settings` with `effortLevel`), Codex on the next turn
//! (`turn/start`'s `effort`). This module only keeps the state and builds
//! the list.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::agent_rpc::RpcError;

/// The option ids, as clients send them back.
pub const MODEL: &str = "model";
pub const MODE: &str = "mode";
pub const EFFORT: &str = "effort";

/// What a session's `configOptions` are built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionConfig {
    /// ACP `models`: `availableModels` and `currentModelId`.
    pub models: Value,
    /// ACP `modes`: `availableModes` and `currentModeId`.
    pub modes: Value,
    /// The effort levels each model supports, by model id, as the harness
    /// names them (`low` … `max`). A model missing here takes no effort.
    pub levels: HashMap<String, Vec<String>>,
    /// The session's effort, when its model takes one.
    pub effort: Option<String>,
}

impl SessionConfig {
    /// The current model's id.
    pub fn model(&self) -> Option<&str> {
        self.models.get("currentModelId").and_then(Value::as_str)
    }

    /// The effort levels the current model supports.
    pub fn current_levels(&self) -> &[String] {
        self.model()
            .and_then(|model| self.levels.get(model))
            .map_or(&[], Vec::as_slice)
    }

    /// Moves to `model`. An effort the new model does not support is dropped,
    /// so the harness falls back to that model's default.
    pub fn set_model(&mut self, model: &str) {
        self.models["currentModelId"] = json!(model);
        if self
            .effort
            .as_ref()
            .is_some_and(|effort| !self.current_levels().contains(effort))
        {
            self.effort = None;
        }
    }

    pub fn set_mode(&mut self, mode: &str) {
        self.modes["currentModeId"] = json!(mode);
    }

    /// Sets the effort, if the current model supports `effort`.
    pub fn set_effort(&mut self, effort: &str) -> Result<(), RpcError> {
        if !self.current_levels().iter().any(|level| level == effort) {
            return Err(RpcError::invalid(format!(
                "the model does not support the effort {effort}"
            )));
        }
        self.effort = Some(effort.to_owned());
        Ok(())
    }

    /// The ACP `configOptions` list.
    pub fn options(&self) -> Value {
        let mut options = Vec::new();
        if let Some(available) = self.models.get("availableModels").and_then(Value::as_array) {
            options.push(json!({
                "id": MODEL,
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": self.models.get("currentModelId"),
                "options": available.iter().map(|model| json!({
                    "value": model.get("modelId"),
                    "name": model.get("name"),
                    "description": model.get("description"),
                })).collect::<Vec<_>>(),
            }));
        }
        if let Some(available) = self.modes.get("availableModes").and_then(Value::as_array) {
            options.push(json!({
                "id": MODE,
                "name": "Mode",
                "category": "mode",
                "type": "select",
                "currentValue": self.modes.get("currentModeId"),
                "options": available.iter().map(|mode| json!({
                    "value": mode.get("id"),
                    "name": mode.get("name"),
                    "description": mode.get("description"),
                })).collect::<Vec<_>>(),
            }));
        }
        let levels = self.current_levels();
        if !levels.is_empty() {
            options.push(json!({
                "id": EFFORT,
                "name": "Effort",
                "category": "thought_level",
                "type": "select",
                "currentValue": self.effort,
                "options": levels.iter().map(|level| json!({ "value": level, "name": level_name(level) })).collect::<Vec<_>>(),
            }));
        }
        Value::Array(options)
    }
}

/// `session/set_config_option`'s option id and value.
pub fn request(params: &Value) -> Result<(String, String), RpcError> {
    let id = params
        .get("configId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty());
    let value = params
        .get("value")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    match (id, value) {
        (Some(id), Some(value)) => Ok((id.to_owned(), value.to_owned())),
        _ => Err(RpcError::invalid(
            "session/set_config_option needs a configId and a value",
        )),
    }
}

/// `xhigh` → `Extra high`; other levels capitalised (`low` → `Low`).
fn level_name(level: &str) -> String {
    if level == "xhigh" {
        return "Extra high".to_owned();
    }
    let mut characters = level.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> SessionConfig {
        SessionConfig {
            models: json!({ "currentModelId": "opus", "availableModels": [
                { "modelId": "opus", "name": "Opus" }, { "modelId": "haiku", "name": "Haiku" }
            ]}),
            modes: json!({ "currentModeId": "default", "availableModes": [
                { "id": "default", "name": "Default" }, { "id": "plan", "name": "Plan" }
            ]}),
            levels: HashMap::from([(
                "opus".to_owned(),
                vec!["low".to_owned(), "high".to_owned(), "max".to_owned()],
            )]),
            effort: Some("high".to_owned()),
        }
    }

    #[test]
    fn lists_model_mode_and_effort_as_their_categories() {
        let options = config().options();
        let ids: Vec<&str> = options
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["model", "mode", "effort"]);
        assert_eq!(options[2]["category"], "thought_level");
        assert_eq!(options[2]["currentValue"], "high");
        assert_eq!(
            options[2]["options"][2],
            json!({ "value": "max", "name": "Max" })
        );
        assert_eq!(options[0]["options"][1]["value"], "haiku");
    }

    #[test]
    fn effort_follows_what_the_model_supports() {
        let mut config = config();
        assert!(config.set_effort("ultra").is_err());
        config.set_effort("max").unwrap();
        config.set_model("haiku");
        assert_eq!(config.effort, None, "haiku takes no effort here");
        let options = config.options();
        assert_eq!(
            options.as_array().unwrap().len(),
            2,
            "no effort option for haiku"
        );
    }

    #[test]
    fn reads_a_set_config_option_request() {
        assert_eq!(
            request(&json!({ "sessionId": "s", "configId": "effort", "value": "low" })).unwrap(),
            ("effort".to_owned(), "low".to_owned())
        );
        assert!(request(&json!({ "configId": "effort" })).is_err());
        assert_eq!(level_name("xhigh"), "Extra high");
        assert_eq!(level_name("medium"), "Medium");
    }
}
