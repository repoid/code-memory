//! Configuration modes and tuning profiles.
//!
//! Mirrors `code_memory.backends.tuning`. Two modes:
//!
//! `compatibility`
//!     Only the portable contract. No backend-specific tuning is applied, so the
//!     deployment behaves identically on any backend that satisfies the mandatory
//!     capabilities.
//!
//! `native_tuned`
//!     The selected backend may apply its own tuning parameters. Parameters come
//!     from a tuning profile and are validated before the deployment starts. A
//!     profile with no implemented mapping for the selected backend fails clearly
//!     instead of silently doing nothing.
//!
//! Profiles are scoped per deployment, workload, and collection — not per
//! request. No profile invents provider defaults that have not been measured;
//! each profile declares its intent and the concrete knobs are filled in only
//! after benchmarks.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

use crate::errors::VectorStoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigMode {
    Compatibility,
    NativeTuned,
}

impl ConfigMode {
    pub const ALL: [ConfigMode; 2] = [ConfigMode::Compatibility, ConfigMode::NativeTuned];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Compatibility => "compatibility",
            Self::NativeTuned => "native_tuned",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        ConfigMode::ALL.into_iter().find(|m| m.as_str() == name)
    }
}

pub const CONFIG_MODES: &[ConfigMode] = &[ConfigMode::Compatibility, ConfigMode::NativeTuned];

pub const TUNING_PROFILES: &[&str] = &[
    "balanced",
    "low_latency",
    "high_throughput",
    "low_memory",
    "high_recall",
];

/// Intent each profile expresses. These are goals, not measured values.
pub fn profile_intent(name: &str) -> Option<&'static str> {
    match name {
        "balanced" => Some("Even trade-off between latency, throughput, and memory."),
        "low_latency" => Some("Minimise query latency at the cost of throughput and memory."),
        "high_throughput" => Some("Maximise write and query throughput at the cost of latency."),
        "low_memory" => Some("Minimise resident memory, accepting slower queries."),
        "high_recall" => Some("Maximise retrieval recall, accepting higher cost."),
        _ => None,
    }
}

/// A validated tuning selection for one deployment.
///
/// `knobs` holds backend-specific parameters. It is empty until a profile has
/// been measured for the selected backend; an empty knob set means the backend
/// runs with its own defaults, which is always valid.
#[derive(Debug, Clone)]
pub struct TuningProfile {
    pub name: String,
    pub mode: ConfigMode,
    pub knobs: BTreeMap<String, Value>,
}

impl TuningProfile {
    pub fn validate(&self) -> Result<(), VectorStoreError> {
        if !TUNING_PROFILES.contains(&self.name.as_str()) {
            return Err(VectorStoreError::config(
                format!(
                    "Unknown tuning profile {:?}; supported profiles: {}",
                    self.name,
                    TUNING_PROFILES.join(", ")
                ),
                "config",
            ));
        }
        Ok(())
    }

    pub fn as_dict(&self) -> Value {
        let mut map = Map::new();
        map.insert("profile".into(), Value::String(self.name.clone()));
        map.insert("mode".into(), Value::String(self.mode.as_str().to_string()));
        map.insert(
            "intent".into(),
            Value::String(profile_intent(&self.name).unwrap_or("").to_string()),
        );
        map.insert("knobs".into(), json_object(&self.knobs));
        Value::Object(map)
    }
}

/// Convert an ordered backend-neutral knob map into a JSON object.
fn json_object(knobs: &BTreeMap<String, Value>) -> Value {
    Value::Object(
        knobs
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

/// Validate and return a tuning profile for the given name and mode.
///
/// `None` selects the `balanced` profile, which is the default intent and carries
/// no backend-specific knobs until measured.
pub fn resolve_profile(
    name: Option<&str>,
    mode: ConfigMode,
) -> Result<TuningProfile, VectorStoreError> {
    let resolved = name.unwrap_or("balanced").to_string();
    let profile = TuningProfile {
        name: resolved,
        mode,
        knobs: BTreeMap::new(),
    };
    profile.validate()?;
    Ok(profile)
}

/// What tuning was actually applied, reported at startup.
///
/// `applied` is true only when the backend received and accepted tuning
/// parameters; a backend that received none never reports true.
/// `unsupported_settings` lists requested knobs the backend mapping does not
/// cover.
#[derive(Debug, Clone)]
pub struct TuningReport {
    pub requested_profile: String,
    pub mode: ConfigMode,
    pub applied: bool,
    pub effective_settings: BTreeMap<String, Value>,
    pub unsupported_settings: Vec<String>,
}

impl TuningReport {
    pub fn as_dict(&self) -> Value {
        let mut map = Map::new();
        map.insert(
            "requested_profile".into(),
            Value::String(self.requested_profile.clone()),
        );
        map.insert("mode".into(), Value::String(self.mode.as_str().to_string()));
        map.insert("applied".into(), Value::Bool(self.applied));
        map.insert(
            "effective_settings".into(),
            json_object(&self.effective_settings),
        );
        map.insert(
            "unsupported_settings".into(),
            Value::Array(
                self.unsupported_settings
                    .iter()
                    .map(|s| Value::String(s.clone()))
                    .collect(),
            ),
        );
        Value::Object(map)
    }
}
