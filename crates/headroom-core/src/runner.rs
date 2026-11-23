//! Executes one rung of a scenario on an in-process Soroban host and measures it.
//!
//! Each rung gets a fresh `Env`: the contract is deployed from WASM, the
//! population is built from the seed, then every measured step is invoked and
//! metered. Rungs never share state.

use std::collections::BTreeMap;

use headroom_scenario::identity::{actor_bytes, unit_id};
use headroom_scenario::scenario::{ActorKind, Arg, Reference, Step};
use headroom_scenario::{Limits, Scenario};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use soroban_sdk::testutils::{EnvTestConfig, Events as _, Logs as _};
use soroban_sdk::xdr::{
    AccountId, ContractDataDurability, ContractId, Hash, LedgerEntryData, LedgerKey,
    Limits as XdrLimits, PublicKey, ScAddress, ScErrorType, ScVal, Uint256, WriteXdr,
};
use soroban_sdk::{
    Address, Env, IntoVal, InvokeError, String as SorobanString, Symbol, TryFromVal, Val,
    Vec as SorobanVec,
};

use crate::metrics::{rank, MeasuredValue, Utilisation, TX_SIZE_UNMEASURED};

/// Ledger protocol the in-process host runs (`soroban-sdk` 29 / `soroban-env-host` 29).
pub const HOST_PROTOCOL_VERSION: u32 = 29;
/// The SDK version the host comes from; recorded in every certificate.
pub const SOROBAN_SDK_VERSION: &str = "29.0.1";
/// How authorization is handled while executing.
pub const AUTH_MODE: &str = "mocked (Env::mock_all_auths)";
/// Setup invocations between rebuilds of the host from a ledger snapshot.
const REBASE_EVERY: u32 = 64;

/// Where a rung failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Setup,
    Measure,
}

/// A crossed limit: the reason a rung failed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitFailure {
    pub stage: Stage,
    pub step: String,
    /// Unit index being processed, when the failing call belongs to one unit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<u32>,
    /// Every limit crossed, highest utilisation first.
    pub exceeded: Vec<Utilisation>,
    /// The entry responsible, for entry- and key-size failures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<EntryInfo>,
}

/// A contract-data entry, identified for attribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryInfo {
    pub durability: String,
    /// The key's `ScVal`, rendered for people (truncated when long).
    pub key: String,
    pub key_bytes: u64,
    pub entry_bytes: u64,
}

/// Measurements for one measured step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepMeasurement {
    pub step: String,
    pub op: String,
    pub unit: u32,
    pub metrics: BTreeMap<String, MeasuredValue>,
    /// Limited metrics ranked by utilisation, highest first.
    pub utilisation: Vec<Utilisation>,
    /// The largest contract-data entry this step wrote.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub largest_written_entry: Option<EntryInfo>,
}

/// Everything recorded for one rung.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RungReport {
    pub n: u32,
    pub passed: bool,
    /// Setup invocations executed to build the population.
    pub setup_invocations: u32,
    /// Units the population held when the measured steps ran.
    pub population: u32,
    pub steps: Vec<StepMeasurement>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<LimitFailure>,
}

impl RungReport {
    /// The highest-utilisation limit across this rung's measured steps.
    pub fn ranking(&self) -> Vec<Utilisation> {
        let mut best: BTreeMap<String, Utilisation> = BTreeMap::new();
        for step in &self.steps {
            for u in &step.utilisation {
                let keep = best
                    .get(&u.metric)
                    .is_none_or(|b| u.utilisation_ppm > b.utilisation_ppm);
                if keep {
                    best.insert(u.metric.clone(), u.clone());
                }
            }
        }
        let order: Vec<&str> = crate::metrics::METRICS.iter().map(|(m, _)| *m).collect();
        let mut ranked: Vec<Utilisation> = best.into_values().collect();
        ranked.sort_by(|a, b| {
            b.utilisation_ppm.cmp(&a.utilisation_ppm).then_with(|| {
                let pa = order.iter().position(|m| *m == a.metric);
                let pb = order.iter().position(|m| *m == b.metric);
                pa.cmp(&pb)
            })
        });
        ranked
    }
}

/// A problem that stops the whole run: not a capacity finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// The contract could not be deployed.
    Deploy(String),
    /// A setup or measured call failed for a reason other than a crossed limit:
    /// a contract error or host error is a correctness bug, never a capacity cliff.
    Call {
        n: u32,
        stage: Stage,
        step: String,
        unit: Option<u32>,
        class: String,
        detail: String,
    },
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Deploy(detail) => write!(f, "deploying the contract failed: {detail}"),
            RunError::Call {
                n,
                stage,
                step,
                unit,
                class,
                detail,
            } => {
                let stage = match stage {
                    Stage::Setup => "setup",
                    Stage::Measure => "measured",
                };
                let unit = unit.map(|u| format!(" (unit {u})")).unwrap_or_default();
                write!(f, "rung N={n}: {stage} step `{step}`{unit} failed with {class}: {detail}. This is not a capacity limit; fix the scenario or the contract.")
            }
        }
    }
}

impl std::error::Error for RunError {}

/// Values a step's references resolve against.
#[derive(Debug, Clone, Copy)]
struct Context {
    n: u32,
    unit: Option<u32>,
    chunk: Option<(u32, u32)>,
}

/// The outcome of one invocation.
enum Outcome {
    Ok {
        metrics: BTreeMap<String, MeasuredValue>,
    },
    /// The host's CPU or memory budget ran out (set to the snapshot's limits).
    Budget {
        metric: &'static str,
        measured: u64,
    },
    Failed {
        class: String,
        detail: String,
    },
}

/// Runs rungs of one scenario. Cheap to construct; holds the WASM and limits.
pub struct Runner<'a> {
    scenario: &'a Scenario,
    wasm: &'a [u8],
    limits: &'a Limits,
}

impl<'a> Runner<'a> {
    pub fn new(scenario: &'a Scenario, wasm: &'a [u8], limits: &'a Limits) -> Self {
        Runner {
            scenario,
            wasm,
            limits,
        }
    }

    fn configure(&self, env: &Env) {
        env.mock_all_auths();
        let cost = env.cost_estimate();
        // Headroom compares against the snapshot itself, so the host's own
        // (panicking) mainnet limit check is off; CPU and memory still stop at
        // the snapshot's limits through the budget.
        cost.disable_resource_limits();
        cost.budget()
            .reset_limits(self.limits.tx_max_instructions, self.limits.tx_memory_limit);
    }

    /// A fresh host whose storage holds nothing until a call touches it.
    ///
    /// A long-lived test `Env` keeps every entry it ever created in the host's
    /// storage map, and the host meters map operations by size, so CPU would
    /// grow with the population even for calls that touch three entries. On the
    /// network a host only ever holds one transaction's footprint; rebuilding
    /// from a ledger snapshot reproduces that.
    ///
    /// Every new test host seeds its PRNG with zeros, and mocked auth draws
    /// nonces from it, so each rebuild gets its own deterministic seed;
    /// otherwise a rebuilt host reissues a nonce already stored on the ledger.
    fn rebase(
        &self,
        env: &Env,
        contract: &Address,
        n: u32,
        generation: &mut u32,
    ) -> (Env, Address) {
        *generation += 1;
        let snapshot = env.to_ledger_snapshot();
        let mut fresh = Env::from_ledger_snapshot(snapshot);
        fresh.set_config(EnvTestConfig {
            capture_snapshot_at_drop: false,
        });
        let mut hasher = Sha256::new();
        hasher.update(b"headroom-host-prng");
        hasher.update(self.scenario.population.seed.as_bytes());
        hasher.update(n.to_be_bytes());
        hasher.update(generation.to_be_bytes());
        fresh
            .host()
            .set_base_prng_seed(hasher.finalize().into())
            .expect("seed the host PRNG");
        self.configure(&fresh);
        let raw: Val = contract.into_val(env);
        let id = ScVal::try_from_val(env, &raw).expect("address converts");
        let contract = Address::try_from_val(&fresh, &id).expect("address converts");
        (fresh, contract)
    }

    /// Execute rung `n` from a fresh ledger.
    pub fn run_rung(&self, n: u32) -> Result<RungReport, RunError> {
        let mut generation = 0u32;
        let mut env = Env::new_with_config(EnvTestConfig {
            capture_snapshot_at_drop: false,
        });
        self.configure(&env);

        let ctor_ctx = Context {
            n,
            unit: None,
            chunk: None,
        };
        let ctor: SorobanVec<Val> =
            self.resolve_args(&env, &self.scenario.contract.constructor, ctor_ctx);
        let mut contract = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.register(self.wasm, ctor)
        }))
        .map_err(|payload| RunError::Deploy(panic_message(payload)))?;

        let (population, measured_unit) = self.scenario.workload.plan(n);

        // 1. Build the population.
        let mut setup_invocations = 0u32;
        for (index, step) in self.scenario.workload.setup.steps.iter().enumerate() {
            let label = step.label(index);
            let calls: Vec<Context> = match step.chunk {
                Some(size) => (0..population)
                    .step_by(size as usize)
                    .map(|start| Context {
                        n,
                        unit: None,
                        chunk: Some((start, size.min(population - start))),
                    })
                    .collect(),
                None => (0..population)
                    .map(|unit| Context {
                        n,
                        unit: Some(unit),
                        chunk: None,
                    })
                    .collect(),
            };
            for ctx in calls {
                if setup_invocations > 0 && setup_invocations.is_multiple_of(REBASE_EVERY) {
                    (env, contract) = self.rebase(&env, &contract, n, &mut generation);
                }
                setup_invocations += 1;
                match self.invoke(&env, &contract, step, ctx)? {
                    Outcome::Ok { metrics } => {
                        let exceeded = exceeded(&rank(&metrics, self.limits));
                        if !exceeded.is_empty() {
                            return Ok(fail(
                                n,
                                setup_invocations,
                                ctx.unit.unwrap_or(0),
                                LimitFailure {
                                    stage: Stage::Setup,
                                    step: label,
                                    unit: ctx.unit,
                                    exceeded,
                                    entry: None,
                                },
                            ));
                        }
                    }
                    Outcome::Budget { metric, measured } => {
                        return Ok(fail(
                            n,
                            setup_invocations,
                            ctx.unit.unwrap_or(0),
                            self.budget_failure(Stage::Setup, label, ctx.unit, metric, measured),
                        ));
                    }
                    Outcome::Failed { class, detail } => {
                        return Err(RunError::Call {
                            n,
                            stage: Stage::Setup,
                            step: label,
                            unit: ctx.unit,
                            class,
                            detail,
                        });
                    }
                }
            }
        }

        // Entry and key sizes are checked on the built state: an oversized entry
        // means some setup write crossed the limit.
        if let Some(failure) = self.check_state_sizes(&env) {
            return Ok(fail(n, setup_invocations, population, failure));
        }

        // 2. Measure.
        let mut steps = Vec::new();
        for (index, step) in self.scenario.workload.measure.steps.iter().enumerate() {
            let label = step.label(index);
            let ctx = Context {
                n,
                unit: Some(measured_unit),
                chunk: None,
            };
            // Every measured call runs on a host that holds only what it touches.
            (env, contract) = self.rebase(&env, &contract, n, &mut generation);
            let before = contract_data(&env);
            let outcome = self.invoke(&env, &contract, step, ctx)?;
            match outcome {
                Outcome::Ok { mut metrics } => {
                    let after = contract_data(&env);
                    let written = written(&before, &after);
                    let largest = written
                        .iter()
                        .max_by_key(|e| (e.entry_bytes, e.key_bytes))
                        .cloned();
                    let max_key = written.iter().map(|e| e.key_bytes).max().unwrap_or(0);
                    metrics.insert(
                        "entry_bytes".into(),
                        MeasuredValue::of(largest.as_ref().map_or(0, |e| e.entry_bytes)),
                    );
                    metrics.insert("key_bytes".into(), MeasuredValue::of(max_key));
                    let utilisation = rank(&metrics, self.limits);
                    let exceeded_now = exceeded(&utilisation);
                    steps.push(StepMeasurement {
                        step: label.clone(),
                        op: step.op.clone(),
                        unit: measured_unit,
                        metrics,
                        utilisation,
                        largest_written_entry: largest.clone(),
                    });
                    if !exceeded_now.is_empty() {
                        let size_failure = exceeded_now
                            .iter()
                            .any(|u| u.metric == "entry_bytes" || u.metric == "key_bytes");
                        let failure = LimitFailure {
                            stage: Stage::Measure,
                            step: label,
                            unit: Some(measured_unit),
                            exceeded: exceeded_now,
                            entry: if size_failure { largest } else { None },
                        };
                        return Ok(RungReport {
                            n,
                            passed: false,
                            setup_invocations,
                            population,
                            steps,
                            failure: Some(failure),
                        });
                    }
                }
                Outcome::Budget { metric, measured } => {
                    let failure = self.budget_failure(
                        Stage::Measure,
                        label,
                        Some(measured_unit),
                        metric,
                        measured,
                    );
                    return Ok(RungReport {
                        n,
                        passed: false,
                        setup_invocations,
                        population,
                        steps,
                        failure: Some(failure),
                    });
                }
                Outcome::Failed { class, detail } => {
                    return Err(RunError::Call {
                        n,
                        stage: Stage::Measure,
                        step: label,
                        unit: Some(measured_unit),
                        class,
                        detail,
                    });
                }
            }
        }
        Ok(RungReport {
            n,
            passed: true,
            setup_invocations,
            population,
            steps,
            failure: None,
        })
    }

    fn budget_failure(
        &self,
        stage: Stage,
        step: String,
        unit: Option<u32>,
        metric: &'static str,
        measured: u64,
    ) -> LimitFailure {
        let mut metrics = BTreeMap::new();
        metrics.insert(metric.to_string(), MeasuredValue::of(measured));
        LimitFailure {
            stage,
            step,
            unit,
            exceeded: rank(&metrics, self.limits),
            entry: None,
        }
    }

    fn check_state_sizes(&self, env: &Env) -> Option<LimitFailure> {
        let state = contract_data(env);
        let largest = state
            .values()
            .map(|s| &s.info)
            .max_by_key(|e| (e.entry_bytes, e.key_bytes))?
            .clone();
        let largest_key = state
            .values()
            .map(|s| &s.info)
            .max_by_key(|e| e.key_bytes)?
            .clone();
        let mut metrics = BTreeMap::new();
        metrics.insert(
            "entry_bytes".to_string(),
            MeasuredValue::of(largest.entry_bytes),
        );
        metrics.insert(
            "key_bytes".to_string(),
            MeasuredValue::of(largest_key.key_bytes),
        );
        let exceeded = exceeded(&rank(&metrics, self.limits));
        let first = exceeded.first()?;
        let entry = if first.metric == "key_bytes" {
            largest_key
        } else {
            largest
        };
        Some(LimitFailure {
            stage: Stage::Setup,
            step: "population state".into(),
            unit: None,
            exceeded,
            entry: Some(entry),
        })
    }

    fn invoke(
        &self,
        env: &Env,
        contract: &Address,
        step: &Step,
        ctx: Context,
    ) -> Result<Outcome, RunError> {
        let args = self.resolve_args(env, &step.args, ctx);
        let method = Symbol::new(env, &step.op);
        let result = env.try_invoke_contract::<Val, soroban_sdk::Error>(contract, &method, args);
        let error = match result {
            Ok(Ok(value)) => {
                let resources = env.cost_estimate().resources();
                let return_bytes = ScVal::try_from_val(env, &value)
                    .ok()
                    .and_then(|v| v.to_xdr(XdrLimits::none()).ok())
                    .map_or(0, |b| b.len() as u64);
                let event_count = env.events().all().events().len() as u64;
                let mut metrics = BTreeMap::new();
                let mut put = |k: &str, v: u64| {
                    metrics.insert(k.to_string(), MeasuredValue::of(v));
                };
                put("cpu_instructions", resources.instructions.max(0) as u64);
                put("memory_bytes", resources.mem_bytes.max(0) as u64);
                // The network footprint is read-only + read-write entries; the host
                // counts every entry once as a (disk or memory) read.
                put(
                    "footprint_entries",
                    u64::from(resources.disk_read_entries)
                        + u64::from(resources.memory_read_entries),
                );
                put("disk_read_entries", u64::from(resources.disk_read_entries));
                put("disk_read_bytes", u64::from(resources.disk_read_bytes));
                put("write_entries", u64::from(resources.write_entries));
                put("write_bytes", u64::from(resources.write_bytes));
                put("event_count", event_count);
                put(
                    "event_return_bytes",
                    u64::from(resources.contract_events_size_bytes) + return_bytes,
                );
                metrics.insert(
                    "tx_size_bytes".into(),
                    MeasuredValue::unobserved(TX_SIZE_UNMEASURED),
                );
                return Ok(Outcome::Ok { metrics });
            }
            Ok(Err(_)) => {
                return Ok(Outcome::Failed {
                    class: "host_error".into(),
                    detail: "the return value could not be converted".into(),
                })
            }
            Err(Ok(error)) => error,
            Err(Err(InvokeError::Contract(code))) => {
                return Ok(Outcome::Failed {
                    class: "contract_error".into(),
                    detail: format!("contract error code {code}"),
                })
            }
            Err(Err(InvokeError::Abort)) => {
                return Ok(Outcome::Failed {
                    class: "host_error".into(),
                    detail: "the invocation aborted".into(),
                })
            }
        };
        if error.is_type(ScErrorType::Budget) {
            let budget = env.cost_estimate().budget();
            let cpu = budget.cpu_instruction_cost();
            let mem = budget.memory_bytes_cost();
            return Ok(
                if cpu >= self.limits.tx_max_instructions || mem < self.limits.tx_memory_limit {
                    Outcome::Budget {
                        metric: "cpu_instructions",
                        measured: cpu,
                    }
                } else {
                    Outcome::Budget {
                        metric: "memory_bytes",
                        measured: mem,
                    }
                },
            );
        }
        let class = if error.is_type(ScErrorType::Contract) {
            "contract_error"
        } else {
            "host_error"
        };
        Ok(Outcome::Failed {
            class: class.into(),
            detail: format!("{error:?}{}", diagnostics(env)),
        })
    }

    fn resolve_args(&self, env: &Env, args: &[Arg], ctx: Context) -> SorobanVec<Val> {
        let mut out = SorobanVec::new(env);
        for arg in args {
            let reference = arg.value().reference().expect("validated scenario");
            let int = |r: &Reference| -> i128 {
                match r {
                    Reference::N => i128::from(ctx.n),
                    Reference::UnitIndex => i128::from(ctx.unit.expect("validated: unit context")),
                    Reference::UnitId => i128::from(unit_id(
                        &self.scenario.population.seed,
                        ctx.unit.expect("validated: unit context"),
                    )),
                    Reference::ChunkStart => {
                        i128::from(ctx.chunk.expect("validated: chunk context").0)
                    }
                    Reference::ChunkLen => {
                        i128::from(ctx.chunk.expect("validated: chunk context").1)
                    }
                    Reference::Int(i) => *i,
                    _ => unreachable!("validated: numeric reference"),
                }
            };
            let val: Val = match arg {
                Arg::U32(_) => (int(&reference) as u32).into_val(env),
                Arg::U64(_) => (int(&reference) as u64).into_val(env),
                Arg::I128(_) => int(&reference).into_val(env),
                Arg::Bool(_) => matches!(reference, Reference::Bool(true)).into_val(env),
                Arg::Symbol(_) => match &reference {
                    Reference::Text(t) => Symbol::new(env, t).into_val(env),
                    _ => unreachable!("validated: text"),
                },
                Arg::String(_) => match &reference {
                    Reference::Text(t) => SorobanString::from_str(env, t).into_val(env),
                    _ => unreachable!("validated: text"),
                },
                Arg::Address(_) => match &reference {
                    Reference::Actor(role) => self.actor(env, role, ctx.unit).into_val(env),
                    _ => unreachable!("validated: actor"),
                },
            };
            out.push_back(val);
        }
        out
    }

    fn actor(&self, env: &Env, role: &str, unit: Option<u32>) -> Address {
        let actor = &self.scenario.actors[role];
        let index = if actor.per_unit {
            Some(unit.expect("validated: per-unit actor needs a unit"))
        } else {
            None
        };
        let bytes = actor_bytes(&self.scenario.population.seed, role, index);
        let address = match actor.kind {
            ActorKind::Account => {
                ScAddress::Account(AccountId(PublicKey::PublicKeyTypeEd25519(Uint256(bytes))))
            }
            ActorKind::Contract => ScAddress::Contract(ContractId(Hash(bytes))),
        };
        Address::try_from_val(env, &ScVal::Address(address)).expect("address converts")
    }
}

fn fail(n: u32, setup_invocations: u32, population: u32, failure: LimitFailure) -> RungReport {
    RungReport {
        n,
        passed: false,
        setup_invocations,
        population,
        steps: Vec::new(),
        failure: Some(failure),
    }
}

/// The host's last diagnostic events, appended to call failures.
fn diagnostics(env: &Env) -> String {
    let logs = env.logs().all();
    let tail: Vec<&String> = logs.iter().rev().take(3).collect();
    if tail.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = tail
        .into_iter()
        .rev()
        .map(|l| format!("\n    {l}"))
        .collect();
    format!("; host diagnostics:{}", lines.join(""))
}

fn exceeded(ranked: &[Utilisation]) -> Vec<Utilisation> {
    ranked.iter().filter(|u| u.exceeded()).cloned().collect()
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "panic".into())
}

/// A contract-data entry as stored: its attribution info and a content hash.
struct StoredEntry {
    info: EntryInfo,
    content: String,
}

/// Every contract-data entry in the ledger, keyed by its encoded key.
fn contract_data(env: &Env) -> BTreeMap<Vec<u8>, StoredEntry> {
    let snapshot = env.to_ledger_snapshot();
    let mut out = BTreeMap::new();
    for (key, (entry, _ttl)) in snapshot.entries() {
        let (LedgerKey::ContractData(k), LedgerEntryData::ContractData(data)) =
            (key.as_ref(), &entry.data)
        else {
            continue;
        };
        let key_xdr = key.to_xdr(XdrLimits::none()).expect("key encodes");
        let entry_xdr = entry.to_xdr(XdrLimits::none()).expect("entry encodes");
        let mut rendered = match (&k.key, &data.val) {
            // The instance entry holds all instance storage; name its largest item,
            // which is what a developer has to move out.
            (ScVal::LedgerKeyContractInstance, ScVal::ContractInstance(instance)) => {
                let largest = instance.storage.as_ref().and_then(|map| {
                    map.iter()
                        .map(|item| {
                            (
                                item.to_xdr(XdrLimits::none()).map_or(0, |b| b.len()),
                                &item.key,
                            )
                        })
                        .max_by_key(|(size, _)| *size)
                });
                match largest {
                    Some((size, item)) => format!(
                        "contract instance; largest instance-storage item {item:?} ({size} B)"
                    ),
                    None => "contract instance".to_string(),
                }
            }
            (key, _) => format!("{key:?}"),
        };
        if rendered.len() > 120 {
            let mut cut = 117;
            while !rendered.is_char_boundary(cut) {
                cut -= 1;
            }
            rendered.truncate(cut);
            rendered.push_str("...");
        }
        let durability = match k.durability {
            ContractDataDurability::Persistent => "persistent",
            ContractDataDurability::Temporary => "temporary",
        };
        let info = EntryInfo {
            durability: durability.into(),
            key: rendered,
            key_bytes: key_xdr.len() as u64,
            entry_bytes: entry_xdr.len() as u64,
        };
        out.insert(
            key_xdr,
            StoredEntry {
                info,
                content: headroom_scenario::canonical::sha256_hex(&entry_xdr),
            },
        );
    }
    out
}

/// Entries that are new or whose content changed between `before` and `after`:
/// the ledger diff is the ground truth for what a call wrote.
fn written(
    before: &BTreeMap<Vec<u8>, StoredEntry>,
    after: &BTreeMap<Vec<u8>, StoredEntry>,
) -> Vec<EntryInfo> {
    after
        .iter()
        .filter(|(k, e)| before.get(*k).is_none_or(|b| b.content != e.content))
        .map(|(_, e)| e.info.clone())
        .collect()
}
