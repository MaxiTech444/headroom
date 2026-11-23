//! Capacity runs and the certificates they produce.
//!
//! A certificate carries two hashes (see `docs/ARCHITECTURE.md` §5.2):
//! `measurement_hash` covers only what was measured, so it is identical on
//! every machine; `hash` covers the whole document, so any edit is detected.

use std::collections::{BTreeMap, BTreeSet};

use headroom_scenario::canonical::{hash_without_field, sha256_hex};
use headroom_scenario::ladder::{search, Phase, Search, Stop};
use headroom_scenario::scenario::FailIf;
use headroom_scenario::{LimitSnapshot, Limits, Scenario};
use serde::{Deserialize, Serialize};

use crate::metrics::Utilisation;
use crate::runner::{
    RunError, RungReport, Runner, Stage, AUTH_MODE, HOST_PROTOCOL_VERSION, SOROBAN_SDK_VERSION,
};

pub const CERTIFICATE_SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Certificate {
    pub schema_version: u32,
    pub tool: Tool,
    /// True when the scenario overrides snapshot limits; never indexed.
    pub hypothetical: bool,
    pub scenario: ScenarioRecord,
    pub contract: ContractRecord,
    pub network: NetworkRecord,
    pub limits: LimitsRecord,
    pub host: HostRecord,
    /// Every rung, in the order it ran.
    pub rungs: Vec<RungRecord>,
    pub result: CapacityResult,
    pub model: Vec<Fit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy: Option<PolicyOutcome>,
    pub measurement_hash: String,
    pub environment: Environment,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScenarioRecord {
    /// Path the scenario was run from, relative to the working directory.
    pub path: String,
    /// SHA-256 of the scenario's canonical JSON form.
    pub hash: String,
    pub definition: Scenario,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractRecord {
    pub wasm_path: String,
    pub wasm_sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkRecord {
    pub name: String,
    pub passphrase: String,
    pub protocol_version: u32,
    /// Ledger the limit snapshot was read at.
    pub snapshot_ledger: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitsRecord {
    pub snapshot_path: String,
    pub snapshot_hash: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, u64>,
    /// The values actually compared against (snapshot plus overrides).
    pub effective: Limits,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRecord {
    pub soroban_sdk: String,
    pub protocol_version: u32,
    pub auth_mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RungRecord {
    pub phase: Phase,
    #[serde(flatten)]
    pub report: RungReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapacityResult {
    pub unit: String,
    /// Largest passing population.
    pub n_star: u32,
    /// Smallest failing population above `n_star`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_failure: Option<u32>,
    pub stop: Stop,
    /// Rungs above the boundary that passed; non-empty means `n_star` is the
    /// lowest boundary found, not a ceiling.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub non_monotonic: Vec<u32>,
    /// The limit crossed at `first_failure`, or the highest utilisation at
    /// `n_star` when no rung failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<Utilisation>,
    /// Where the first failure happened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failing_stage: Option<Stage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failing_step: Option<String>,
    /// The highest-utilisation limit at `n_star` other than the binding one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner_up: Option<Utilisation>,
    /// Every limited metric at `n_star`, highest utilisation first.
    pub at_n_star: Vec<Utilisation>,
}

/// Least-squares line `measured ≈ intercept + per_unit · N` over passing rungs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    pub metric: String,
    pub per_unit: f64,
    pub intercept: f64,
    pub r2: f64,
    pub points: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolicyOutcome {
    pub rules: FailIf,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub os: String,
    pub arch: String,
}

/// Inputs to a run, already loaded and verified by the caller.
pub struct RunInputs<'a> {
    pub scenario: &'a Scenario,
    pub scenario_path: String,
    pub wasm: &'a [u8],
    pub wasm_path: String,
    pub snapshot: &'a LimitSnapshot,
    pub snapshot_path: String,
}

/// SHA-256 of a scenario's canonical JSON form (comments and layout do not count).
pub fn scenario_hash(scenario: &Scenario) -> String {
    sha256_hex(
        headroom_scenario::canonical::canonical_json(scenario)
            .expect("scenario serializes")
            .as_bytes(),
    )
}

/// Climb the ladder and produce a certificate. `progress` sees each rung as it finishes.
pub fn run(
    inputs: &RunInputs<'_>,
    mut progress: impl FnMut(Phase, &RungReport),
) -> Result<Certificate, RunError> {
    let limits = inputs
        .snapshot
        .limits
        .with_overrides(&inputs.scenario.limits.overrides)
        .expect("overrides validated by the caller");
    let runner = Runner::new(inputs.scenario, inputs.wasm, &limits);
    let mut rungs: Vec<RungRecord> = Vec::new();
    let mut error: Option<RunError> = None;
    let outcome = search(
        &inputs.scenario.ladder,
        inputs.scenario.ladder_max(),
        |n, phase| {
            if error.is_some() {
                return false;
            }
            match runner.run_rung(n) {
                Ok(report) => {
                    progress(phase, &report);
                    let passed = report.passed;
                    rungs.push(RungRecord { phase, report });
                    passed
                }
                Err(e) => {
                    error = Some(e);
                    false
                }
            }
        },
    );
    if let Some(e) = error {
        return Err(e);
    }

    let result = capacity_result(inputs.scenario, &outcome, &rungs);
    let model = fit_model(&rungs);
    let policy = inputs
        .scenario
        .fail_if
        .as_ref()
        .map(|rules| evaluate_policy(rules, &result));
    let mut certificate = Certificate {
        schema_version: CERTIFICATE_SCHEMA,
        tool: Tool {
            name: "headroom".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        },
        hypothetical: inputs.scenario.is_hypothetical(),
        scenario: ScenarioRecord {
            path: inputs.scenario_path.clone(),
            hash: scenario_hash(inputs.scenario),
            definition: inputs.scenario.clone(),
        },
        contract: ContractRecord {
            wasm_path: inputs.wasm_path.clone(),
            wasm_sha256: sha256_hex(inputs.wasm),
            size: inputs.wasm.len() as u64,
        },
        network: NetworkRecord {
            name: inputs.snapshot.network.clone(),
            passphrase: inputs.snapshot.network_passphrase.clone(),
            protocol_version: inputs.snapshot.protocol_version,
            snapshot_ledger: inputs.snapshot.ledger,
        },
        limits: LimitsRecord {
            snapshot_path: inputs.snapshot_path.clone(),
            snapshot_hash: inputs.snapshot.hash.clone(),
            overrides: inputs.scenario.limits.overrides.clone(),
            effective: limits,
        },
        host: HostRecord {
            soroban_sdk: SOROBAN_SDK_VERSION.into(),
            protocol_version: HOST_PROTOCOL_VERSION,
            auth_mode: AUTH_MODE.into(),
        },
        rungs,
        result,
        model,
        policy,
        measurement_hash: String::new(),
        environment: Environment {
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
        },
        hash: String::new(),
    };
    certificate.seal();
    Ok(certificate)
}

impl Certificate {
    /// The measured content, independent of where and with which tool build it ran.
    fn measured_content(&self) -> serde_json::Value {
        serde_json::json!({
            "scenario_hash": self.scenario.hash,
            "wasm_sha256": self.contract.wasm_sha256,
            "wasm_size": self.contract.size,
            "network": self.network,
            "snapshot_hash": self.limits.snapshot_hash,
            "effective_limits": self.limits.effective,
            "host": self.host,
            "rungs": self.rungs,
            "result": self.result,
            "model": self.model,
            "policy": self.policy,
        })
    }

    pub fn compute_measurement_hash(&self) -> String {
        sha256_hex(
            serde_json::to_string(&self.measured_content())
                .expect("serializes")
                .as_bytes(),
        )
    }

    pub fn compute_hash(&self) -> String {
        hash_without_field(self, "hash").expect("certificate serializes")
    }

    /// Fill in both hashes.
    pub fn seal(&mut self) {
        self.measurement_hash = self.compute_measurement_hash();
        self.hash = self.compute_hash();
    }

    /// Recompute both hashes; returns the problems found.
    pub fn integrity_problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if self.schema_version != CERTIFICATE_SCHEMA {
            problems.push(format!(
                "certificate schema {} is not supported",
                self.schema_version
            ));
        }
        let measured = self.compute_measurement_hash();
        if measured != self.measurement_hash {
            problems.push(format!(
                "measurement_hash mismatch: recorded {}, content hashes to {measured}",
                self.measurement_hash
            ));
        }
        let whole = self.compute_hash();
        if whole != self.hash {
            problems.push(format!(
                "hash mismatch: recorded {}, content hashes to {whole}",
                self.hash
            ));
        }
        if scenario_hash(&self.scenario.definition) != self.scenario.hash {
            problems.push("scenario.hash does not match the embedded scenario definition".into());
        }
        problems
    }

    pub fn to_pretty_json(&self) -> String {
        let value = serde_json::to_value(self).expect("serializes");
        format!(
            "{}\n",
            serde_json::to_string_pretty(&value).expect("serializes")
        )
    }

    pub fn from_json(text: &str) -> Result<Certificate, String> {
        serde_json::from_str(text).map_err(|e| format!("not a Headroom certificate: {e}"))
    }

    /// The rung report for population `n`, if it ran.
    pub fn rung(&self, n: u32) -> Option<&RungReport> {
        self.rungs.iter().map(|r| &r.report).find(|r| r.n == n)
    }
}

fn capacity_result(scenario: &Scenario, outcome: &Search, rungs: &[RungRecord]) -> CapacityResult {
    let find = |n: u32| rungs.iter().map(|r| &r.report).find(|r| r.n == n);
    let at_n_star = find(outcome.n_star)
        .map(|r| r.ranking())
        .unwrap_or_default();
    let failure = outcome
        .first_failure
        .and_then(find)
        .and_then(|r| r.failure.as_ref());
    let binding = match failure {
        Some(f) => f.exceeded.first().cloned(),
        None => at_n_star.first().cloned(),
    };
    let runner_up = binding
        .as_ref()
        .and_then(|b| at_n_star.iter().find(|u| u.metric != b.metric).cloned());
    CapacityResult {
        unit: scenario.population.unit.clone(),
        n_star: outcome.n_star,
        first_failure: outcome.first_failure,
        stop: outcome.stop,
        non_monotonic: outcome.non_monotonic.clone(),
        binding,
        failing_stage: failure.map(|f| f.stage),
        failing_step: failure.map(|f| f.step.clone()),
        runner_up,
        at_n_star,
    }
}

/// Fit each limited metric of the measured steps against N over passing rungs.
fn fit_model(rungs: &[RungRecord]) -> Vec<Fit> {
    let passing: Vec<&RungReport> = {
        let mut seen = BTreeSet::new();
        let mut v: Vec<&RungReport> = rungs
            .iter()
            .map(|r| &r.report)
            .filter(|r| r.passed && seen.insert(r.n))
            .collect();
        v.sort_by_key(|r| r.n);
        v
    };
    if passing.len() < 3 {
        return Vec::new();
    }
    let mut fits = Vec::new();
    for (metric, limit) in crate::metrics::METRICS {
        if limit.is_none() {
            continue;
        }
        let points: Vec<(f64, f64)> = passing
            .iter()
            .filter_map(|r| {
                r.ranking()
                    .into_iter()
                    .find(|u| u.metric == metric)
                    .map(|u| (f64::from(r.n), u.measured as f64))
            })
            .collect();
        if points.len() < 3 {
            continue;
        }
        let n = points.len() as f64;
        let mean_x = points.iter().map(|p| p.0).sum::<f64>() / n;
        let mean_y = points.iter().map(|p| p.1).sum::<f64>() / n;
        let sxx: f64 = points.iter().map(|p| (p.0 - mean_x).powi(2)).sum();
        let sxy: f64 = points.iter().map(|p| (p.0 - mean_x) * (p.1 - mean_y)).sum();
        let syy: f64 = points.iter().map(|p| (p.1 - mean_y).powi(2)).sum();
        if sxx == 0.0 {
            continue;
        }
        let slope = sxy / sxx;
        let intercept = mean_y - slope * mean_x;
        let r2 = if syy == 0.0 {
            1.0
        } else {
            (sxy * sxy) / (sxx * syy)
        };
        let round = |v: f64, places: i32| (v * 10f64.powi(places)).round() / 10f64.powi(places);
        fits.push(Fit {
            metric: metric.to_string(),
            per_unit: round(slope, 4),
            intercept: round(intercept, 2),
            r2: round(r2, 6),
            points: points.len(),
        });
    }
    fits
}

fn evaluate_policy(rules: &FailIf, result: &CapacityResult) -> PolicyOutcome {
    let mut violations = Vec::new();
    if let Some(floor) = rules.n_star_below {
        if result.n_star < floor {
            violations.push(format!(
                "n_star_below: N* = {} is below the floor {floor}",
                result.n_star
            ));
        }
    }
    if let Some(allowed) = &rules.binding_limit_in {
        match &result.binding {
            Some(b) if allowed.contains(&b.limit) => {}
            Some(b) => violations.push(format!(
                "binding_limit_in: binding limit `{}` is not one of {allowed:?}",
                b.limit
            )),
            None => violations.push("binding_limit_in: no binding limit was measured".into()),
        }
    }
    PolicyOutcome {
        rules: rules.clone(),
        passed: violations.is_empty(),
        violations,
    }
}

/// Re-run the rungs around the boundary and compare them with the certificate.
///
/// Inputs must be the same bytes the certificate names; measurements are
/// compared exactly (the host is deterministic, so there is no tolerance).
/// Returns the rungs re-run, or the problems found.
pub fn reproduce(
    certificate: &Certificate,
    scenario: &Scenario,
    wasm: &[u8],
    snapshot: &LimitSnapshot,
) -> Result<Vec<u32>, Vec<String>> {
    let mut problems = Vec::new();
    if scenario_hash(scenario) != certificate.scenario.hash {
        problems.push(format!(
            "scenario `{}` has changed since the certificate was made",
            certificate.scenario.path
        ));
    }
    let wasm_hash = sha256_hex(wasm);
    if wasm_hash != certificate.contract.wasm_sha256 {
        problems.push(format!(
            "contract `{}` is sha256 {wasm_hash}, the certificate measured {}",
            certificate.contract.wasm_path, certificate.contract.wasm_sha256
        ));
    }
    if snapshot.hash != certificate.limits.snapshot_hash {
        problems.push(format!(
            "limit snapshot `{}` is sha256 {}, the certificate used {}",
            certificate.limits.snapshot_path, snapshot.hash, certificate.limits.snapshot_hash
        ));
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let limits = match snapshot.limits.with_overrides(&scenario.limits.overrides) {
        Ok(l) => l,
        Err(e) => return Err(vec![e.to_string()]),
    };
    let runner = Runner::new(scenario, wasm, &limits);
    let result = &certificate.result;
    let mut targets: Vec<u32> = Vec::new();
    if result.n_star > 0 {
        targets.push(result.n_star);
    }
    if let Some(f) = result.first_failure {
        targets.push(f);
    }
    for n in &targets {
        let Some(recorded) = certificate.rung(*n) else {
            problems.push(format!(
                "rung N={n} is named in the result but missing from the certificate"
            ));
            continue;
        };
        match runner.run_rung(*n) {
            Ok(fresh) if &fresh == recorded => {}
            Ok(fresh) => {
                let what = if fresh.passed != recorded.passed {
                    format!(
                        "outcome changed: recorded passed={}, now passed={}",
                        recorded.passed, fresh.passed
                    )
                } else {
                    "measurements differ".to_string()
                };
                problems.push(format!("rung N={n} does not reproduce: {what}"));
            }
            Err(e) => problems.push(format!("rung N={n} could not run: {e}")),
        }
    }
    if problems.is_empty() {
        Ok(targets)
    } else {
        Err(problems)
    }
}
