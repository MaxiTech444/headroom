//! The Capacity Index: a list built only from certificates that verify.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::certificate::Certificate;
use crate::report::headline;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Index {
    pub schema: u32,
    pub generated_by: String,
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Entry {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub finding: String,
    pub unit: String,
    pub n_star: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failure: Option<u32>,
    pub stop: headroom_scenario::ladder::Stop,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_limit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_utilisation_ppm: Option<u64>,
    pub network: String,
    pub protocol_version: u32,
    pub snapshot_hash: String,
    pub wasm_sha256: String,
    pub measurement_hash: String,
    pub certificate: String,
    pub reproduce: String,
}

/// Build the index, or list every reason certificates were rejected.
pub fn build(certificates: &[(String, Certificate)]) -> Result<Index, Vec<String>> {
    let mut problems = Vec::new();
    let mut entries: BTreeMap<String, Entry> = BTreeMap::new();
    for (path, c) in certificates {
        let integrity = c.integrity_problems();
        if !integrity.is_empty() {
            problems.push(format!("{path}: {}", integrity.join("; ")));
            continue;
        }
        if c.hypothetical {
            problems.push(format!(
                "{path}: hypothetical runs (limit overrides) are never indexed"
            ));
            continue;
        }
        let name = c.scenario.definition.name.clone();
        if entries.contains_key(&name) {
            problems.push(format!(
                "{path}: a second certificate for scenario `{name}`"
            ));
            continue;
        }
        let r = &c.result;
        entries.insert(
            name.clone(),
            Entry {
                name,
                summary: c.scenario.definition.summary.clone(),
                finding: headline(c).replace("**", ""),
                unit: r.unit.clone(),
                n_star: r.n_star,
                first_failure: r.first_failure,
                stop: r.stop,
                binding_limit: r.binding.as_ref().map(|b| b.limit.clone()),
                binding_utilisation_ppm: r.binding.as_ref().map(|b| b.utilisation_ppm),
                network: c.network.name.clone(),
                protocol_version: c.network.protocol_version,
                snapshot_hash: c.limits.snapshot_hash.clone(),
                wasm_sha256: c.contract.wasm_sha256.clone(),
                measurement_hash: c.measurement_hash.clone(),
                certificate: path.clone(),
                reproduce: format!("headroom verify {path}"),
            },
        );
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(Index {
        schema: 1,
        generated_by: "headroom index".into(),
        entries: entries.into_values().collect(),
    })
}
