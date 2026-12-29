//! Sparse operator launcher preferences, independent of delegation grants.
//!
//! A record's `config` is a `SessionConfig` on the wire, with one addition:
//! a record that names its protocol carries it even when it is `v1`, which
//! the wire form of `SessionConfig` leaves out as the default. So a hat's
//! explicit `v1` is told from "not set", kept across a read, shown as the
//! hat's own value, and beats the value for all hats (redesign 2026-12 §9).
use crate::frames::{AcpProtocolPreference, ConfigValue, SessionConfig};
use schemars::JsonSchema;
use serde::ser::SerializeStruct;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, JsonSchema, TS)]
pub struct HatSessionDefaults {
    pub hat_id: String,
    pub agent: String,
    #[ts(type = "number")]
    pub revision: i64,
    pub config: SessionConfig,
    /// The record names its protocol (so `v1` is the hat's own choice).
    #[schemars(skip)]
    #[ts(skip)]
    pub protocol_explicit: bool,
}

/// The owner's launcher preferences for an agent in every hat ("All hats",
/// redesign 2026-12 §9): what a new session gets where neither the hat nor
/// the request names a value. `GET/PUT /api/session-defaults?agent=`.
/// `revision` 0: nothing saved yet.
#[derive(Debug, Clone, PartialEq, JsonSchema, TS)]
pub struct OwnerSessionDefaults {
    pub agent: String,
    #[ts(type = "number")]
    pub revision: i64,
    pub config: SessionConfig,
    /// The record names its protocol.
    #[schemars(skip)]
    #[ts(skip)]
    pub protocol_explicit: bool,
}

/// The body of a `PUT` of a hat's or the owner's session defaults: the
/// revision read, and the whole sparse record that replaces it.
#[derive(Debug, Clone, PartialEq, JsonSchema, TS)]
pub struct PutHatSessionDefaults {
    #[ts(type = "number")]
    pub revision: i64,
    pub config: SessionConfig,
    /// The body names `config.protocol`.
    #[schemars(skip)]
    #[ts(skip)]
    pub protocol_explicit: bool,
}

/// `config` as a record carries it: the wire form of `SessionConfig`, plus
/// `"protocol":"v1"` when the record names it.
pub fn config_value(config: &SessionConfig, protocol_explicit: bool) -> Value {
    let mut value = serde_json::to_value(config).unwrap_or(Value::Null);
    if let (true, Value::Object(map)) = (protocol_explicit && config.protocol.is_v1(), &mut value) {
        map.insert(
            "protocol".into(),
            serde_json::to_value(AcpProtocolPreference::V1).unwrap_or(Value::Null),
        );
    }
    value
}

/// A record's `config`, strictly: no unknown field, nulls as unset; and
/// whether it names its protocol.
pub fn strict_config(value: Value) -> Result<(SessionConfig, bool), serde_json::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Strict {
        #[serde(default)]
        protocol: AcpProtocolPreference,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        axes: BTreeMap<String, ConfigValue>,
    }
    let protocol_explicit = value.get("protocol").is_some_and(|p| !p.is_null());
    let value: Strict = serde_json::from_value(value)?;
    Ok((
        SessionConfig {
            protocol: value.protocol,
            cache_retention: Default::default(),
            pin_model: false,
            model: value.model,
            mode: value.mode,
            axes: value.axes,
        },
        protocol_explicit,
    ))
}

impl Serialize for HatSessionDefaults {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("HatSessionDefaults", 4)?;
        out.serialize_field("hat_id", &self.hat_id)?;
        out.serialize_field("agent", &self.agent)?;
        out.serialize_field("revision", &self.revision)?;
        out.serialize_field("config", &config_value(&self.config, self.protocol_explicit))?;
        out.end()
    }
}
impl<'de> Deserialize<'de> for HatSessionDefaults {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            hat_id: String,
            agent: String,
            revision: i64,
            config: Value,
        }
        let raw = Raw::deserialize(deserializer)?;
        let (config, protocol_explicit) = strict_config(raw.config).map_err(serde::de::Error::custom)?;
        Ok(Self {
            hat_id: raw.hat_id,
            agent: raw.agent,
            revision: raw.revision,
            config,
            protocol_explicit,
        })
    }
}

impl Serialize for OwnerSessionDefaults {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("OwnerSessionDefaults", 3)?;
        out.serialize_field("agent", &self.agent)?;
        out.serialize_field("revision", &self.revision)?;
        out.serialize_field("config", &config_value(&self.config, self.protocol_explicit))?;
        out.end()
    }
}
impl<'de> Deserialize<'de> for OwnerSessionDefaults {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            agent: String,
            revision: i64,
            config: Value,
        }
        let raw = Raw::deserialize(deserializer)?;
        let (config, protocol_explicit) = strict_config(raw.config).map_err(serde::de::Error::custom)?;
        Ok(Self {
            agent: raw.agent,
            revision: raw.revision,
            config,
            protocol_explicit,
        })
    }
}

impl Serialize for PutHatSessionDefaults {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("PutHatSessionDefaults", 2)?;
        out.serialize_field("revision", &self.revision)?;
        out.serialize_field("config", &config_value(&self.config, self.protocol_explicit))?;
        out.end()
    }
}
impl<'de> Deserialize<'de> for PutHatSessionDefaults {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            revision: i64,
            config: Value,
        }
        let raw = Raw::deserialize(deserializer)?;
        let (config, protocol_explicit) = strict_config(raw.config).map_err(serde::de::Error::custom)?;
        Ok(Self {
            revision: raw.revision,
            config,
            protocol_explicit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An explicit `v1` survives the wire both ways; an absent protocol
    /// does not become one; `v2` is explicit by itself.
    #[test]
    fn a_record_keeps_an_explicit_v1() {
        let own: HatSessionDefaults =
            serde_json::from_str(r#"{"hat_id":"h","agent":"a","revision":1,"config":{"protocol":"v1"}}"#).unwrap();
        assert!(own.protocol_explicit && own.config.protocol.is_v1());
        assert_eq!(
            serde_json::to_value(&own).unwrap()["config"],
            serde_json::json!({"protocol":"v1"})
        );
        let unset: PutHatSessionDefaults = serde_json::from_str(r#"{"revision":1,"config":{"model":"m"}}"#).unwrap();
        assert!(!unset.protocol_explicit);
        assert_eq!(
            serde_json::to_value(&unset).unwrap()["config"],
            serde_json::json!({"model":"m"})
        );
        let v2: OwnerSessionDefaults =
            serde_json::from_str(r#"{"agent":"a","revision":1,"config":{"protocol":"v2"}}"#).unwrap();
        assert!(v2.protocol_explicit);
        assert_eq!(
            serde_json::to_value(&v2).unwrap()["config"],
            serde_json::json!({"protocol":"v2"})
        );
    }
}
