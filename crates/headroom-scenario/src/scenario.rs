//! Scenario format v1: the whole input to a capacity run.
//!
//! See `docs/SCENARIO-FORMAT.md`. Unknown keys are rejected at every level, and
//! [`Scenario::validate`] rejects anything that could silently change the answer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The only scenario schema version this build understands.
pub const SCENARIO_SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub schema: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub contract: ContractSpec,
    pub population: Population,
    #[serde(default)]
    pub actors: BTreeMap<String, Actor>,
    pub workload: Workload,
    pub ladder: Ladder,
    pub limits: LimitsRef,
    #[serde(default)]
    pub report: ReportPaths,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_if: Option<FailIf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContractSpec {
    /// Workload family. v0.1 implements only `raw`.
    pub adapter: String,
    /// WASM artifact, relative to the scenario file.
    pub wasm: String,
    /// Constructor arguments, if the contract has a constructor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constructor: Vec<Arg>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Population {
    #[serde(default = "default_unit")]
    pub unit: String,
    pub seed: String,
    #[serde(default = "default_max_units")]
    pub max_units: u32,
}

fn default_unit() -> String {
    "unit".into()
}
fn default_max_units() -> u32 {
    100_000
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    Account,
    Contract,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    pub kind: ActorKind,
    /// One actor per unit (`true`) or one shared actor (`false`).
    #[serde(default)]
    pub per_unit: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workload {
    /// Which unit the measured steps act on; decides how many units setup builds.
    #[serde(default)]
    pub measured_unit: UnitSelector,
    #[serde(default)]
    pub setup: StepList,
    pub measure: StepList,
}

impl Workload {
    /// Units setup builds at rung `n`, and the unit index measured steps act on.
    pub fn plan(&self, n: u32) -> (u32, u32) {
        match self.measured_unit {
            UnitSelector::Next => (n, n),
            UnitSelector::Last => (n.saturating_sub(1), n.saturating_sub(1)),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepList {
    #[serde(default)]
    pub steps: Vec<Step>,
}

/// Which unit the measured steps act on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnitSelector {
    /// Setup builds units `0..N`; measured steps act on unit `N` ("operate on a
    /// full population of N, e.g. add a newcomer").
    #[default]
    Next,
    /// Setup builds units `0..N-1`; measured steps act on unit `N-1` ("the
    /// operation that creates the N-th unit").
    Last,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Contract method to invoke (`raw` adapter).
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Positional, typed arguments.
    #[serde(default)]
    pub args: Vec<Arg>,
    /// Setup only: invoke once per chunk of this many units instead of once per unit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk: Option<u32>,
}

impl Step {
    /// Label used in reports.
    pub fn label(&self, index: usize) -> String {
        self.id
            .clone()
            .unwrap_or_else(|| format!("{}#{index}", self.op))
    }
}

/// A typed argument: `{ u32 = "$unit.index" }`, `{ address = "$buyer" }`, `{ i128 = 100 }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Arg {
    U32(ArgValue),
    U64(ArgValue),
    I128(ArgValue),
    Bool(ArgValue),
    Symbol(ArgValue),
    String(ArgValue),
    Address(ArgValue),
}

impl Arg {
    pub fn value(&self) -> &ArgValue {
        match self {
            Arg::U32(v)
            | Arg::U64(v)
            | Arg::I128(v)
            | Arg::Bool(v)
            | Arg::Symbol(v)
            | Arg::String(v)
            | Arg::Address(v) => v,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Arg::U32(_) => "u32",
            Arg::U64(_) => "u64",
            Arg::I128(_) => "i128",
            Arg::Bool(_) => "bool",
            Arg::Symbol(_) => "symbol",
            Arg::String(_) => "string",
            Arg::Address(_) => "address",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ArgValue {
    Int(i64),
    Bool(bool),
    Text(String),
}

/// What an argument value resolves to, once parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    /// `$n`: the rung's population size.
    N,
    /// `$unit.index`
    UnitIndex,
    /// `$unit.id`: deterministic 64-bit id derived from the seed and index.
    UnitId,
    /// `$chunk.start`
    ChunkStart,
    /// `$chunk.len`
    ChunkLen,
    /// `$<role>`
    Actor(String),
    /// A literal integer.
    Int(i128),
    /// A literal boolean.
    Bool(bool),
    /// A literal string (a leading `literal:` prefix is removed).
    Text(String),
}

impl ArgValue {
    pub fn reference(&self) -> std::result::Result<Reference, String> {
        match self {
            ArgValue::Int(i) => Ok(Reference::Int(i128::from(*i))),
            ArgValue::Bool(b) => Ok(Reference::Bool(*b)),
            ArgValue::Text(text) => {
                if let Some(literal) = text.strip_prefix("literal:") {
                    return Ok(Reference::Text(literal.to_string()));
                }
                let Some(name) = text.strip_prefix('$') else {
                    return Ok(match text.parse::<i128>() {
                        Ok(i) => Reference::Int(i),
                        Err(_) => Reference::Text(text.clone()),
                    });
                };
                Ok(match name {
                    "n" => Reference::N,
                    "unit.index" => Reference::UnitIndex,
                    "unit.id" => Reference::UnitId,
                    "chunk.start" => Reference::ChunkStart,
                    "chunk.len" => Reference::ChunkLen,
                    role if !role.is_empty()
                        && role.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
                    {
                        Reference::Actor(role.to_string())
                    }
                    _ => return Err(format!("unknown reference `{text}`")),
                })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ladder {
    #[serde(default = "default_start")]
    pub start: u32,
    #[serde(default = "default_growth")]
    pub growth: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
    #[serde(default = "default_resolution")]
    pub resolution: u32,
    #[serde(default = "default_max_steps")]
    pub max_steps: u32,
    #[serde(default = "default_confirm")]
    pub confirm: bool,
}

fn default_start() -> u32 {
    10
}
fn default_growth() -> f64 {
    1.6
}
fn default_resolution() -> u32 {
    1
}
fn default_max_steps() -> u32 {
    40
}
fn default_confirm() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitsRef {
    /// Pinned snapshot, relative to the scenario file.
    pub snapshot: String,
    /// Hypothetical values; a run with overrides is labelled `hypothetical`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportPaths {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markdown: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FailIf {
    /// Exit 1 when the measured `N*` is lower.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_star_below: Option<u32>,
    /// Exit 1 when the binding limit is not one of these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_limit_in: Option<Vec<String>>,
}

/// Where in the workload a step sits; references are valid in some contexts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepContext {
    Constructor,
    SetupPerUnit,
    SetupChunked,
    Measure,
}

impl Scenario {
    /// Parse TOML, or JSON when `origin` ends in `.json`, then validate.
    pub fn parse(text: &str, origin: &str) -> Result<Scenario> {
        let scenario: Scenario = if origin.ends_with(".json") {
            serde_json::from_str(text).map_err(|e| Error::Parse(format!("{origin}: {e}")))?
        } else {
            toml::from_str(text).map_err(|e| Error::Parse(format!("{origin}: {e}")))?
        };
        scenario.validate()?;
        Ok(scenario)
    }

    pub fn load(path: &Path) -> Result<Scenario> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Parse(format!("{}: {e}", path.display())))?;
        Scenario::parse(&text, &path.display().to_string())
    }

    /// Resolve a path written in the scenario relative to the scenario file's directory.
    pub fn resolve_path(scenario_path: &Path, relative: &str) -> PathBuf {
        scenario_path
            .parent()
            .unwrap_or(Path::new("."))
            .join(relative)
    }

    /// Effective last rung: `ladder.max`, else `population.max_units`.
    pub fn ladder_max(&self) -> u32 {
        self.ladder.max.unwrap_or(self.population.max_units)
    }

    pub fn is_hypothetical(&self) -> bool {
        !self.limits.overrides.is_empty()
    }

    /// Reject anything that could silently change the answer.
    pub fn validate(&self) -> Result<()> {
        if self.schema != SCENARIO_SCHEMA {
            return Err(Error::invalid(
                "schema",
                format!("schema {} is not supported", self.schema),
                format!(
                    "this build reads schema {SCENARIO_SCHEMA}; see docs/SCENARIO-FORMAT.md §13"
                ),
            ));
        }
        let kebab = !self.name.is_empty()
            && self
                .name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !self.name.starts_with('-')
            && !self.name.ends_with('-');
        if !kebab {
            return Err(Error::invalid(
                "name",
                format!("`{}` is not kebab-case", self.name),
                "use lowercase letters, digits and dashes",
            ));
        }
        if self.contract.adapter != "raw" {
            return Err(Error::invalid(
                "contract.adapter",
                format!(
                    "adapter `{}` is not implemented in v0.1",
                    self.contract.adapter
                ),
                "use `raw` and name contract methods in each step's `op`",
            ));
        }
        if self.contract.wasm.trim().is_empty() {
            return Err(Error::invalid(
                "contract.wasm",
                "empty path",
                "point at a built .wasm file",
            ));
        }
        if self.population.seed.is_empty() {
            return Err(Error::invalid(
                "population.seed",
                "empty seed",
                "set any fixed string",
            ));
        }
        if self.population.max_units == 0 {
            return Err(Error::invalid(
                "population.max_units",
                "must be at least 1",
                "set a positive ceiling",
            ));
        }
        for role in self.actors.keys() {
            if matches!(role.as_str(), "n" | "unit" | "chunk")
                || !role.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(Error::invalid(
                    format!("actors.{role}"),
                    "invalid or reserved role name",
                    "use letters, digits and `_`, not n/unit/chunk",
                ));
            }
        }

        let ladder = &self.ladder;
        if !(ladder.growth > 1.0 && ladder.growth.is_finite()) {
            return Err(Error::invalid(
                "ladder.growth",
                format!("{} must be > 1.0", ladder.growth),
                "use e.g. 1.6",
            ));
        }
        if ladder.start == 0 {
            return Err(Error::invalid(
                "ladder.start",
                "must be at least 1",
                "start below the expected cliff",
            ));
        }
        if ladder.resolution == 0 {
            return Err(Error::invalid(
                "ladder.resolution",
                "must be at least 1",
                "use 1 for an exact boundary",
            ));
        }
        if ladder.max_steps < 2 {
            return Err(Error::invalid(
                "ladder.max_steps",
                "must be at least 2",
                "allow room for a probe and a refinement",
            ));
        }
        if self.ladder_max() < ladder.start {
            return Err(Error::invalid(
                "ladder.max",
                format!("{} is below start {}", self.ladder_max(), ladder.start),
                "raise max or lower start",
            ));
        }
        if self.ladder_max() > self.population.max_units {
            return Err(Error::invalid(
                "ladder.max",
                "exceeds population.max_units",
                "the ladder never exceeds the population ceiling",
            ));
        }

        if self.workload.measure.steps.is_empty() {
            return Err(Error::invalid(
                "workload.measure.steps",
                "no measured steps",
                "add at least one step",
            ));
        }
        self.validate_args(
            "contract.constructor",
            &self.contract.constructor,
            StepContext::Constructor,
        )?;
        let mut ids = BTreeSet::new();
        for (i, step) in self.workload.setup.steps.iter().enumerate() {
            let path = format!("workload.setup.steps[{i}]");
            self.validate_step(&path, step, &mut ids)?;
            let context = match step.chunk {
                Some(0) => {
                    return Err(Error::invalid(
                        format!("{path}.chunk"),
                        "must be at least 1",
                        "use e.g. 100",
                    ))
                }
                Some(_) => StepContext::SetupChunked,
                None => StepContext::SetupPerUnit,
            };
            self.validate_args(&path, &step.args, context)?;
        }
        for (i, step) in self.workload.measure.steps.iter().enumerate() {
            let path = format!("workload.measure.steps[{i}]");
            self.validate_step(&path, step, &mut ids)?;
            if step.chunk.is_some() {
                return Err(Error::invalid(
                    format!("{path}.chunk"),
                    "`chunk` applies to setup steps only",
                    "model a batch as a contract method that takes `$n`",
                ));
            }
            self.validate_args(&path, &step.args, StepContext::Measure)?;
        }

        if let Some(rules) = &self.fail_if {
            if let Some(names) = &rules.binding_limit_in {
                for name in names {
                    if !crate::limits::Limits::NAMES.contains(&name.as_str()) {
                        return Err(Error::invalid(
                            "fail_if.binding_limit_in",
                            format!("unknown limit `{name}`"),
                            "use a limit name from the snapshot",
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_step(&self, path: &str, step: &Step, ids: &mut BTreeSet<String>) -> Result<()> {
        let valid_op = !step.op.is_empty()
            && step.op.len() <= 32
            && step
                .op
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid_op {
            return Err(Error::invalid(
                format!("{path}.op"),
                format!("`{}` is not a contract method name", step.op),
                "use the method's Soroban symbol (≤ 32 chars of [A-Za-z0-9_])",
            ));
        }
        if let Some(id) = &step.id {
            if !ids.insert(id.clone()) {
                return Err(Error::invalid(
                    format!("{path}.id"),
                    format!("duplicate step id `{id}`"),
                    "give every step a unique id",
                ));
            }
        }
        Ok(())
    }

    fn validate_args(&self, path: &str, args: &[Arg], context: StepContext) -> Result<()> {
        for (i, arg) in args.iter().enumerate() {
            let arg_path = format!("{path}.args[{i}]");
            let reference = arg.value().reference().map_err(|problem| {
                Error::invalid(&arg_path, problem, "see docs/SCENARIO-FORMAT.md §7")
            })?;
            let allowed = match (&reference, context) {
                (
                    Reference::UnitIndex | Reference::UnitId,
                    StepContext::SetupPerUnit | StepContext::Measure,
                ) => true,
                (Reference::UnitIndex | Reference::UnitId, _) => false,
                (Reference::ChunkStart | Reference::ChunkLen, StepContext::SetupChunked) => true,
                (Reference::ChunkStart | Reference::ChunkLen, _) => false,
                (Reference::N, StepContext::Constructor) => false,
                _ => true,
            };
            if !allowed {
                return Err(Error::invalid(&arg_path, "reference is not available in this step", "`$unit.*` needs a per-unit or measured step, `$chunk.*` a chunked setup step, and `$n` is unavailable to the constructor"));
            }
            if let Reference::Actor(role) = &reference {
                let Some(actor) = self.actors.get(role) else {
                    return Err(Error::invalid(
                        &arg_path,
                        format!("undefined actor `${role}`"),
                        "declare it under [actors]",
                    ));
                };
                if actor.per_unit
                    && matches!(
                        context,
                        StepContext::Constructor | StepContext::SetupChunked
                    )
                {
                    return Err(Error::invalid(
                        &arg_path,
                        format!("per-unit actor `${role}` has no unit here"),
                        "use it in a per-unit setup step or a measured step",
                    ));
                }
                if !matches!(arg, Arg::Address(_)) {
                    return Err(Error::invalid(
                        &arg_path,
                        "actors resolve to addresses",
                        "declare the argument as `address`",
                    ));
                }
            }
            let type_ok = match (arg, &reference) {
                (Arg::Address(_), Reference::Actor(_)) => true,
                (Arg::Address(_), _) => false,
                (Arg::Bool(_), Reference::Bool(_)) => true,
                (Arg::Bool(_), _) => false,
                (Arg::Symbol(_) | Arg::String(_), Reference::Text(_)) => true,
                (Arg::Symbol(_) | Arg::String(_), _) => false,
                (
                    Arg::U32(_) | Arg::U64(_) | Arg::I128(_),
                    Reference::Text(_) | Reference::Bool(_) | Reference::Actor(_),
                ) => false,
                (Arg::U32(_), Reference::UnitId) => false,
                _ => true,
            };
            if !type_ok {
                return Err(Error::invalid(
                    &arg_path,
                    format!("value does not fit type `{}`", arg.type_name()),
                    "use a matching literal or reference (`$unit.id` is 64-bit)",
                ));
            }
            if let (Arg::U32(_), Reference::Int(v)) = (arg, &reference) {
                if u32::try_from(*v).is_err() {
                    return Err(Error::invalid(
                        &arg_path,
                        format!("{v} does not fit u32"),
                        "use u64 or i128",
                    ));
                }
            }
            if let (Arg::U64(_), Reference::Int(v)) = (arg, &reference) {
                if u64::try_from(*v).is_err() {
                    return Err(Error::invalid(
                        &arg_path,
                        format!("{v} does not fit u64"),
                        "use i128",
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"
schema = 1
name = "registry-instance-overflow"
summary = "Every registrant in one instance Vec"

[contract]
adapter = "raw"
wasm = "registry.wasm"

[population]
unit = "registrant"
seed = "registry-v1"
max_units = 20000

[actors]
member = { kind = "account", per_unit = true }
admin = { kind = "account" }

[workload.setup]
steps = [{ op = "register", args = [{ address = "$member" }] }]

[workload.measure]
steps = [{ op = "register", id = "add-one", args = [{ address = "$member" }] }]

[ladder]
start = 100
growth = 1.6
max = 20000

[limits]
snapshot = "../limits/mainnet-p30.json"

[fail_if]
n_star_below = 1000
binding_limit_in = ["contract_data_entry_size_bytes"]
"#;

    fn parse(text: &str) -> Result<Scenario> {
        Scenario::parse(text, "s.toml")
    }

    fn err(text: &str) -> String {
        parse(text).unwrap_err().to_string()
    }

    #[test]
    fn parses_a_complete_scenario_with_defaults() {
        let s = parse(VALID).unwrap();
        assert_eq!(s.population.unit, "registrant");
        assert_eq!(s.ladder.resolution, 1);
        assert_eq!(s.ladder.max_steps, 40);
        assert!(s.ladder.confirm);
        assert_eq!(s.ladder_max(), 20000);
        assert!(!s.is_hypothetical());
        assert_eq!(s.workload.measured_unit, UnitSelector::Next);
        assert_eq!(s.workload.plan(100), (100, 100));
    }

    #[test]
    fn unknown_keys_are_errors_at_every_level() {
        assert!(err(&VALID.replace("growth = 1.6", "growht = 1.6")).contains("growht"));
        assert!(
            err(&VALID.replace("schema = 1", "schema = 1\nstop_after = 3")).contains("stop_after")
        );
        assert!(err(&VALID.replace(
            "{ kind = \"account\" }",
            "{ kind = \"account\", count = 2 }"
        ))
        .contains("count"));
    }

    #[test]
    fn rejects_unsupported_schema_and_adapter() {
        assert!(
            err(&VALID.replace("schema = 1", "schema = 2")).contains("schema 2 is not supported")
        );
        assert!(
            err(&VALID.replace("adapter = \"raw\"", "adapter = \"escrow\""))
                .contains("not implemented in v0.1")
        );
    }

    #[test]
    fn rejects_bad_ladder_settings() {
        assert!(err(&VALID.replace("growth = 1.6", "growth = 1.0")).contains("ladder.growth"));
        assert!(err(&VALID.replace("max = 20000", "max = 50")).contains("below start"));
        assert!(err(&VALID.replace("max = 20000", "max = 30000"))
            .contains("exceeds population.max_units"));
        assert!(
            err(&VALID.replace("start = 100", "start = 100\nmax_steps = 1")).contains("max_steps")
        );
        assert!(
            err(&VALID.replace("start = 100", "start = 100\nresolution = 0"))
                .contains("resolution")
        );
    }

    #[test]
    fn rejects_undefined_actors_and_misplaced_references() {
        assert!(err(&VALID.replace(
            "\"$member\" }] }]\n\n[workload.measure]",
            "\"$ghost\" }] }]\n\n[workload.measure]"
        ))
        .contains("undefined actor `$ghost`"));
        let chunked = VALID.replace(
            "steps = [{ op = \"register\", args = [{ address = \"$member\" }] }]",
            "steps = [{ op = \"seed\", chunk = 100, args = [{ u32 = \"$unit.index\" }] }]",
        );
        assert!(err(&chunked).contains("not available in this step"));
        let per_unit_in_chunk = VALID.replace(
            "steps = [{ op = \"register\", args = [{ address = \"$member\" }] }]",
            "steps = [{ op = \"seed\", chunk = 100, args = [{ address = \"$member\" }] }]",
        );
        assert!(err(&per_unit_in_chunk).contains("has no unit here"));
    }

    #[test]
    fn rejects_type_mismatches() {
        assert!(err(&VALID.replace(
            "{ address = \"$member\" }] }]\n\n[workload.measure]",
            "{ u32 = \"$member\" }] }]\n\n[workload.measure]"
        ))
        .contains("actors resolve to addresses"));
        assert!(err(&VALID.replace(
            "{ address = \"$member\" }] }]\n\n[workload.measure]",
            "{ u32 = \"$unit.id\" }] }]\n\n[workload.measure]"
        ))
        .contains("does not fit type `u32`"));
        assert!(err(&VALID.replace(
            "{ address = \"$member\" }] }]\n\n[workload.measure]",
            "{ u32 = -1 }] }]\n\n[workload.measure]"
        ))
        .contains("does not fit u32"));
    }

    #[test]
    fn rejects_empty_measure_and_bad_step_fields() {
        assert!(err(&VALID.replace(
            "steps = [{ op = \"register\", id = \"add-one\", args = [{ address = \"$member\" }] }]",
            "steps = []"
        ))
        .contains("no measured steps"));
        assert!(
            err(&VALID.replace("id = \"add-one\",", "id = \"add-one\", chunk = 5,"))
                .contains("setup steps only")
        );
        assert!(
            err(&VALID.replace("op = \"register\", id", "op = \"bad name\", id"))
                .contains("not a contract method name")
        );
    }

    #[test]
    fn rejects_unknown_fail_if_limit_and_non_kebab_name() {
        assert!(
            err(&VALID.replace("contract_data_entry_size_bytes\"]", "entry_size\"]"))
                .contains("unknown limit `entry_size`")
        );
        assert!(err(&VALID.replace(
            "name = \"registry-instance-overflow\"",
            "name = \"Registry\""
        ))
        .contains("kebab-case"));
    }

    #[test]
    fn measured_unit_last_builds_one_fewer_unit() {
        let s = parse(&VALID.replace(
            "[workload.setup]",
            "[workload]\nmeasured_unit = \"last\"\n\n[workload.setup]",
        ))
        .unwrap();
        assert_eq!(s.workload.plan(100), (99, 99));
    }

    #[test]
    fn json_input_has_identical_semantics() {
        let toml_scenario = parse(VALID).unwrap();
        let json = serde_json::to_string(&toml_scenario).unwrap();
        assert_eq!(Scenario::parse(&json, "s.json").unwrap(), toml_scenario);
    }

    #[test]
    fn references_parse() {
        assert_eq!(
            ArgValue::Text("$n".into()).reference().unwrap(),
            Reference::N
        );
        assert_eq!(
            ArgValue::Text("$buyer".into()).reference().unwrap(),
            Reference::Actor("buyer".into())
        );
        assert_eq!(
            ArgValue::Text("literal:$x".into()).reference().unwrap(),
            Reference::Text("$x".into())
        );
        assert_eq!(
            ArgValue::Text("170141183460469231731687303715884105727".into())
                .reference()
                .unwrap(),
            Reference::Int(i128::MAX)
        );
        assert!(ArgValue::Text("$unit.nope".into()).reference().is_err());
    }
}
