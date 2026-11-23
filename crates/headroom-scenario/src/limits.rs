//! Pinned, hashed snapshots of Soroban network settings.
//!
//! Field names match `stellar network settings --output json` exactly, so every
//! value in a snapshot can be traced back to the setting it was read from.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::canonical::hash_without_field;
use crate::error::{Error, Result};

/// Snapshot schema version.
pub const SNAPSHOT_SCHEMA: u32 = 1;

/// The network settings Headroom compares measurements against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub tx_max_instructions: u64,
    pub tx_memory_limit: u64,
    pub tx_max_footprint_entries: u64,
    pub tx_max_disk_read_entries: u64,
    pub tx_max_disk_read_bytes: u64,
    pub tx_max_write_ledger_entries: u64,
    pub tx_max_write_bytes: u64,
    pub tx_max_size_bytes: u64,
    pub tx_max_contract_events_size_bytes: u64,
    pub contract_data_key_size_bytes: u64,
    pub contract_data_entry_size_bytes: u64,
    pub contract_max_size_bytes: u64,
    pub ledger_max_instructions: u64,
    pub ledger_max_write_ledger_entries: u64,
    pub ledger_max_write_bytes: u64,
    pub ledger_max_tx_count: u64,
    pub ledger_max_dependent_tx_clusters: u64,
    pub min_persistent_ttl: u64,
    pub max_entry_ttl: u64,
}

impl Limits {
    /// Names of every field, in declaration order.
    pub const NAMES: [&'static str; 19] = [
        "tx_max_instructions",
        "tx_memory_limit",
        "tx_max_footprint_entries",
        "tx_max_disk_read_entries",
        "tx_max_disk_read_bytes",
        "tx_max_write_ledger_entries",
        "tx_max_write_bytes",
        "tx_max_size_bytes",
        "tx_max_contract_events_size_bytes",
        "contract_data_key_size_bytes",
        "contract_data_entry_size_bytes",
        "contract_max_size_bytes",
        "ledger_max_instructions",
        "ledger_max_write_ledger_entries",
        "ledger_max_write_bytes",
        "ledger_max_tx_count",
        "ledger_max_dependent_tx_clusters",
        "min_persistent_ttl",
        "max_entry_ttl",
    ];

    /// Read a limit by its setting name.
    pub fn get(&self, name: &str) -> Option<u64> {
        let value = serde_json::to_value(self).ok()?;
        value.get(name)?.as_u64()
    }

    /// Apply named overrides, rejecting unknown names.
    pub fn with_overrides(&self, overrides: &BTreeMap<String, u64>) -> Result<Limits> {
        let mut value = serde_json::to_value(self).expect("limits serialize");
        let map = value.as_object_mut().expect("limits are an object");
        for (name, v) in overrides {
            if !map.contains_key(name) {
                return Err(Error::invalid(
                    format!("limits.overrides.{name}"),
                    "unknown limit name",
                    format!("use one of: {}", Limits::NAMES.join(", ")),
                ));
            }
            map.insert(name.clone(), Value::from(*v));
        }
        Ok(serde_json::from_value(value).expect("overridden limits deserialize"))
    }

    /// Extract the limits from `stellar network settings --output json` output.
    pub fn from_stellar_settings(settings: &Value) -> Result<Limits> {
        let entries = settings
            .get("updated_entry")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::snapshot("settings JSON has no updated_entry array"))?;
        let mut flat = serde_json::Map::new();
        for entry in entries {
            let Some(object) = entry.as_object() else {
                continue;
            };
            for (key, value) in object {
                match value {
                    Value::Object(fields) => {
                        for (k, v) in fields {
                            flat.insert(k.clone(), v.clone());
                        }
                    }
                    Value::Number(_) | Value::String(_) => {
                        flat.insert(key.clone(), value.clone());
                    }
                    _ => {}
                }
            }
        }
        let mut limits = serde_json::Map::new();
        for name in Limits::NAMES {
            let raw = flat
                .get(name)
                .ok_or_else(|| Error::snapshot(format!("network settings are missing `{name}`")))?;
            // The CLI prints 64-bit values as strings and 32-bit values as numbers.
            let number = match raw {
                Value::Number(n) => n.as_u64(),
                Value::String(s) => s.parse::<u64>().ok(),
                _ => None,
            }
            .ok_or_else(|| {
                Error::snapshot(format!("setting `{name}` is not an unsigned integer"))
            })?;
            limits.insert(name.to_string(), Value::from(number));
        }
        Ok(serde_json::from_value(Value::Object(limits)).expect("all limit fields present"))
    }
}

/// A hashed limit snapshot as stored under `limits/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitSnapshot {
    pub schema: u32,
    pub network: String,
    pub network_passphrase: String,
    pub protocol_version: u32,
    /// Ledger sequence the settings were read at.
    pub ledger: u32,
    /// How the values were obtained.
    pub source: String,
    pub limits: Limits,
    /// SHA-256 of the canonical JSON of this document without `hash`.
    pub hash: String,
}

impl LimitSnapshot {
    /// Build a snapshot and compute its hash.
    pub fn new(
        network: impl Into<String>,
        network_passphrase: impl Into<String>,
        protocol_version: u32,
        ledger: u32,
        source: impl Into<String>,
        limits: Limits,
    ) -> LimitSnapshot {
        let mut snapshot = LimitSnapshot {
            schema: SNAPSHOT_SCHEMA,
            network: network.into(),
            network_passphrase: network_passphrase.into(),
            protocol_version,
            ledger,
            source: source.into(),
            limits,
            hash: String::new(),
        };
        snapshot.hash = snapshot.compute_hash();
        snapshot
    }

    pub fn compute_hash(&self) -> String {
        hash_without_field(self, "hash").expect("snapshot serializes")
    }

    /// Parse a snapshot and verify its schema and hash.
    pub fn from_json(text: &str, origin: &str) -> Result<LimitSnapshot> {
        let snapshot: LimitSnapshot =
            serde_json::from_str(text).map_err(|e| Error::snapshot(format!("{origin}: {e}")))?;
        if snapshot.schema != SNAPSHOT_SCHEMA {
            return Err(Error::snapshot(format!(
                "{origin}: snapshot schema {} is not supported (expected {SNAPSHOT_SCHEMA})",
                snapshot.schema
            )));
        }
        let expected = snapshot.compute_hash();
        if snapshot.hash != expected {
            return Err(Error::snapshot(format!(
                "{origin}: hash mismatch (file says {}, content hashes to {expected}); \
                 the snapshot was edited after it was generated",
                snapshot.hash
            )));
        }
        Ok(snapshot)
    }

    pub fn load(path: &Path) -> Result<LimitSnapshot> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::snapshot(format!("{}: {e}", path.display())))?;
        LimitSnapshot::from_json(&text, &path.display().to_string())
    }

    /// Pretty JSON with a trailing newline, as committed under `limits/`.
    pub fn to_pretty_json(&self) -> String {
        let value = serde_json::to_value(self).expect("snapshot serializes");
        format!(
            "{}\n",
            serde_json::to_string_pretty(&value).expect("value serializes")
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// Mainnet values read on 2026-11-23 (protocol 30).
    pub(crate) fn mainnet_limits() -> Limits {
        Limits {
            tx_max_instructions: 400_000_000,
            tx_memory_limit: 41_943_040,
            tx_max_footprint_entries: 400,
            tx_max_disk_read_entries: 200,
            tx_max_disk_read_bytes: 200_000,
            tx_max_write_ledger_entries: 200,
            tx_max_write_bytes: 132_096,
            tx_max_size_bytes: 132_096,
            tx_max_contract_events_size_bytes: 16_384,
            contract_data_key_size_bytes: 250,
            contract_data_entry_size_bytes: 65_536,
            contract_max_size_bytes: 131_072,
            ledger_max_instructions: 580_000_000,
            ledger_max_write_ledger_entries: 2_000,
            ledger_max_write_bytes: 297_000,
            ledger_max_tx_count: 2_000,
            ledger_max_dependent_tx_clusters: 3,
            min_persistent_ttl: 2_073_600,
            max_entry_ttl: 3_110_400,
        }
    }

    fn settings_json() -> Value {
        json!({"updated_entry": [
            {"contract_max_size_bytes": 131072},
            {"contract_compute_v0": {"ledger_max_instructions": "580000000", "tx_max_instructions": "400000000", "fee_rate_per_instructions_increment": "3", "tx_memory_limit": 41943040}},
            {"contract_ledger_cost_v0": {"ledger_max_disk_read_entries": 2000, "ledger_max_disk_read_bytes": 400000, "ledger_max_write_ledger_entries": 2000, "ledger_max_write_bytes": 297000, "tx_max_disk_read_entries": 200, "tx_max_disk_read_bytes": 200000, "tx_max_write_ledger_entries": 200, "tx_max_write_bytes": 132096}},
            {"contract_events_v0": {"tx_max_contract_events_size_bytes": 16384, "fee_contract_events1_kb": "2500"}},
            {"contract_bandwidth_v0": {"ledger_max_txs_size_bytes": 864000, "tx_max_size_bytes": 132096, "fee_tx_size1_kb": "203"}},
            {"contract_cost_params_cpu_instructions": [{"ext": "v0", "const_term": "4", "linear_term": "0"}]},
            {"contract_data_key_size_bytes": 250},
            {"contract_data_entry_size_bytes": 65536},
            {"state_archival": {"max_entry_ttl": 3110400, "min_temporary_ttl": 17280, "min_persistent_ttl": 2073600}},
            {"contract_execution_lanes": {"ledger_max_tx_count": 2000}},
            {"contract_parallel_compute_v0": {"ledger_max_dependent_tx_clusters": 3}},
            {"contract_ledger_cost_ext_v0": {"tx_max_footprint_entries": 400, "fee_write1_kb": "437"}}
        ]})
    }

    #[test]
    fn extracts_limits_from_stellar_cli_settings() {
        assert_eq!(
            Limits::from_stellar_settings(&settings_json()).unwrap(),
            mainnet_limits()
        );
    }

    #[test]
    fn missing_setting_is_an_error() {
        let mut settings = settings_json();
        settings["updated_entry"]
            .as_array_mut()
            .unwrap()
            .retain(|e| e.get("contract_data_entry_size_bytes").is_none());
        let err = Limits::from_stellar_settings(&settings)
            .unwrap_err()
            .to_string();
        assert!(err.contains("contract_data_entry_size_bytes"), "{err}");
    }

    #[test]
    fn snapshot_round_trips_and_detects_tampering() {
        let snapshot = LimitSnapshot::new(
            "mainnet",
            "Public Global Stellar Network ; September 2015",
            30,
            65_637_202,
            "test",
            mainnet_limits(),
        );
        let text = snapshot.to_pretty_json();
        assert_eq!(LimitSnapshot::from_json(&text, "s.json").unwrap(), snapshot);

        let tampered = text.replace("65536", "131072");
        let err = LimitSnapshot::from_json(&tampered, "s.json")
            .unwrap_err()
            .to_string();
        assert!(err.contains("hash mismatch"), "{err}");
    }

    #[test]
    fn overrides_change_named_limits_and_reject_unknown_names() {
        let limits = mainnet_limits();
        let overridden = limits
            .with_overrides(&BTreeMap::from([(
                "contract_data_entry_size_bytes".to_string(),
                131_072,
            )]))
            .unwrap();
        assert_eq!(overridden.contract_data_entry_size_bytes, 131_072);
        assert_eq!(overridden.get("tx_max_write_bytes"), Some(132_096));
        let err = limits
            .with_overrides(&BTreeMap::from([("tx_max_typo".to_string(), 1)]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown limit name"), "{err}");
    }
}
