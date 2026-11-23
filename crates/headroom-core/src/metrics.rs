//! The measured resources, the limit each one is compared against, and the
//! utilisation ranking that names the binding limit.

use std::collections::BTreeMap;

use headroom_scenario::Limits;
use serde::{Deserialize, Serialize};

/// Every metric Headroom records for a measured invocation, in report order.
///
/// `(metric, limit it is checked against)`. A metric without a limit is
/// recorded for context and never binds.
pub const METRICS: [(&str, Option<&str>); 12] = [
    ("cpu_instructions", Some("tx_max_instructions")),
    ("memory_bytes", Some("tx_memory_limit")),
    ("footprint_entries", Some("tx_max_footprint_entries")),
    ("disk_read_entries", Some("tx_max_disk_read_entries")),
    ("disk_read_bytes", Some("tx_max_disk_read_bytes")),
    ("write_entries", Some("tx_max_write_ledger_entries")),
    ("write_bytes", Some("tx_max_write_bytes")),
    ("event_count", None),
    (
        "event_return_bytes",
        Some("tx_max_contract_events_size_bytes"),
    ),
    ("tx_size_bytes", Some("tx_max_size_bytes")),
    ("entry_bytes", Some("contract_data_entry_size_bytes")),
    ("key_bytes", Some("contract_data_key_size_bytes")),
];

/// Why `tx_size_bytes` is never measured offline.
pub const TX_SIZE_UNMEASURED: &str =
    "the transaction envelope (auth entries, footprint, signatures) is not built offline";

/// One metric's value for a measured invocation. `None` means "not observed",
/// with the reason in `MeasuredValue::reason`; a zero is a real measurement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeasuredValue {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl MeasuredValue {
    pub fn of(value: u64) -> Self {
        MeasuredValue {
            value: Some(value),
            reason: None,
        }
    }
    pub fn unobserved(reason: &str) -> Self {
        MeasuredValue {
            value: None,
            reason: Some(reason.to_string()),
        }
    }
}

/// How close one metric came to its limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Utilisation {
    pub metric: String,
    pub limit: String,
    pub measured: u64,
    pub limit_value: u64,
    /// `measured / limit_value` in parts per million (1,000,000 = exactly at the limit).
    pub utilisation_ppm: u64,
    /// `limit_value - measured`; negative when the limit is crossed.
    pub margin: i64,
}

impl Utilisation {
    pub fn exceeded(&self) -> bool {
        self.measured > self.limit_value
    }

    /// Utilisation as a percentage with two decimals, for reports.
    pub fn percent(&self) -> String {
        format!(
            "{}.{:02}%",
            self.utilisation_ppm / 10_000,
            (self.utilisation_ppm % 10_000) / 100
        )
    }
}

fn ppm(measured: u64, limit: u64) -> u64 {
    if limit == 0 {
        return if measured == 0 { 0 } else { u64::MAX };
    }
    ((u128::from(measured) * 1_000_000) / u128::from(limit)).min(u128::from(u64::MAX)) as u64
}

/// Rank every limited, observed metric by utilisation, highest first.
///
/// Ties break by the order of [`METRICS`], so the ranking is deterministic.
pub fn rank(metrics: &BTreeMap<String, MeasuredValue>, limits: &Limits) -> Vec<Utilisation> {
    let mut ranked: Vec<(usize, Utilisation)> = METRICS
        .iter()
        .enumerate()
        .filter_map(|(order, (metric, limit))| {
            let limit = (*limit)?;
            let measured = metrics.get(*metric)?.value?;
            let limit_value = limits.get(limit).expect("metric limits exist in snapshots");
            Some((
                order,
                Utilisation {
                    metric: metric.to_string(),
                    limit: limit.to_string(),
                    measured,
                    limit_value,
                    utilisation_ppm: ppm(measured, limit_value),
                    margin: i64::try_from(limit_value).unwrap_or(i64::MAX)
                        - i64::try_from(measured).unwrap_or(i64::MAX),
                },
            ))
        })
        .collect();
    ranked.sort_by(|(oa, a), (ob, b)| b.utilisation_ppm.cmp(&a.utilisation_ppm).then(oa.cmp(ob)));
    ranked.into_iter().map(|(_, u)| u).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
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

    fn measured(pairs: &[(&str, u64)]) -> BTreeMap<String, MeasuredValue> {
        let mut m: BTreeMap<String, MeasuredValue> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), MeasuredValue::of(*v)))
            .collect();
        m.insert(
            "tx_size_bytes".into(),
            MeasuredValue::unobserved(TX_SIZE_UNMEASURED),
        );
        m
    }

    #[test]
    fn ranks_by_utilisation_and_skips_unobserved_and_unlimited() {
        let ranked = rank(
            &measured(&[
                ("cpu_instructions", 40_000_000),
                ("entry_bytes", 65_498),
                ("write_entries", 2),
                ("event_count", 9),
            ]),
            &limits(),
        );
        let order: Vec<&str> = ranked.iter().map(|u| u.metric.as_str()).collect();
        assert_eq!(order, ["entry_bytes", "cpu_instructions", "write_entries"]);
        assert_eq!(ranked[0].utilisation_ppm, 999_420);
        assert_eq!(ranked[0].margin, 38);
        assert!(!ranked[0].exceeded());
        assert_eq!(ranked[0].percent(), "99.94%");
    }

    #[test]
    fn crossing_a_limit_gives_negative_margin() {
        let ranked = rank(&measured(&[("write_entries", 201)]), &limits());
        assert!(ranked[0].exceeded());
        assert_eq!(ranked[0].margin, -1);
        assert_eq!(ranked[0].utilisation_ppm, 1_005_000);
    }

    #[test]
    fn ties_break_by_metric_order() {
        // 200/200 disk reads and 200/200 writes: disk reads come first in METRICS.
        let ranked = rank(
            &measured(&[("write_entries", 200), ("disk_read_entries", 200)]),
            &limits(),
        );
        assert_eq!(ranked[0].metric, "disk_read_entries");
        assert_eq!(ranked[1].metric, "write_entries");
    }

    #[test]
    fn zero_is_a_measurement() {
        let ranked = rank(&measured(&[("disk_read_entries", 0)]), &limits());
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].utilisation_ppm, 0);
    }
}
