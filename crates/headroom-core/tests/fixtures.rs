//! Runs the fixture contracts on the host. Build them first:
//! `cd contracts/fixtures && stellar contract build`.

use headroom_core::runner::Stage;
use headroom_core::Runner;
use headroom_scenario::{Limits, Scenario};

fn wasm(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../contracts/fixtures/wasm/{name}.wasm",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!("{path}: {e}. Build the fixtures first: scripts/build-fixtures.sh")
    })
}

fn limits() -> Limits {
    let path = format!(
        "{}/../../limits/mainnet-p30.json",
        env!("CARGO_MANIFEST_DIR")
    );
    headroom_scenario::LimitSnapshot::load(std::path::Path::new(&path))
        .expect("snapshot")
        .limits
}

fn scenario(body: &str) -> Scenario {
    let text = format!(
        "schema = 1\nname = \"t\"\n[contract]\nadapter = \"raw\"\nwasm = \"x.wasm\"\n[population]\nseed = \"test\"\nmax_units = 100000\n[limits]\nsnapshot = \"s.json\"\n[ladder]\nstart = 1\n{body}"
    );
    Scenario::parse(&text, "t.toml").unwrap()
}

fn registry() -> Scenario {
    scenario(
        r#"
[actors]
member = { kind = "account", per_unit = true }
[workload]
measured_unit = "last"
[workload.setup]
steps = [{ op = "register", args = [{ address = "$member" }] }]
[workload.measure]
steps = [{ op = "register", id = "register-nth", args = [{ address = "$member" }] }]
"#,
    )
}

fn metric(report: &headroom_core::RungReport, step: usize, name: &str) -> u64 {
    report.steps[step].metrics[name]
        .value
        .unwrap_or_else(|| panic!("{name} unobserved"))
}

#[test]
fn registry_entry_grows_by_a_constant_per_member() {
    let (s, w, l) = (registry(), wasm("registry_instance"), limits());
    let runner = Runner::new(&s, &w, &l);
    let sizes: Vec<u64> = [10, 11, 12, 100]
        .iter()
        .map(|&n| {
            let r = runner.run_rung(n).unwrap();
            assert!(r.passed, "N={n}: {:?}", r.failure);
            assert_eq!(r.population, n - 1);
            metric(&r, 0, "entry_bytes")
        })
        .collect();
    let per_member = sizes[1] - sizes[0];
    assert_eq!(sizes[2] - sizes[1], per_member, "{sizes:?}");
    assert_eq!(sizes[3] - sizes[0], 90 * per_member, "{sizes:?}");
    println!("entry bytes {sizes:?}, per member {per_member}");
}

#[test]
fn registry_overflow_is_attributed_to_entry_size_in_setup() {
    let (s, w, l) = (registry(), wasm("registry_instance"), limits());
    let r = Runner::new(&s, &w, &l).run_rung(2_000).unwrap();
    assert!(!r.passed);
    let failure = r.failure.unwrap();
    assert_eq!(failure.stage, Stage::Setup);
    assert_eq!(failure.exceeded[0].limit, "contract_data_entry_size_bytes");
    assert!(failure.exceeded[0].measured > 65_536);
    let entry = failure.entry.unwrap();
    assert!(
        entry.key.starts_with("contract instance") && entry.key.contains("MEMBERS"),
        "{}",
        entry.key
    );
}

#[test]
fn identical_rungs_produce_identical_reports() {
    let (s, w, l) = (registry(), wasm("registry_instance"), limits());
    let runner = Runner::new(&s, &w, &l);
    assert_eq!(runner.run_rung(250).unwrap(), runner.run_rung(250).unwrap());
}

#[test]
fn payout_counts_writes_and_events() {
    let s = scenario(
        r#"
[workload.measure]
steps = [{ op = "payout", args = [{ u32 = "$n" }, { i128 = 10 }] }, { op = "payout_notify", args = [{ u32 = "$n" }, { i128 = 10 }] }]
"#,
    );
    let (w, l) = (wasm("payout"), limits());
    let r = Runner::new(&s, &w, &l).run_rung(20).unwrap();
    assert!(r.passed, "{:?}", r.failure);
    assert_eq!(metric(&r, 0, "write_entries"), 20);
    assert_eq!(metric(&r, 0, "event_count"), 0);
    assert_eq!(metric(&r, 1, "event_count"), 20);
    assert!(metric(&r, 1, "event_return_bytes") > metric(&r, 0, "event_return_bytes"));
    assert!(r.steps[0].metrics["tx_size_bytes"].value.is_none());
}

#[test]
fn payout_beyond_the_write_cap_fails_on_write_entries() {
    let s = scenario(
        r#"
[workload.measure]
steps = [{ op = "payout", args = [{ u32 = "$n" }, { i128 = 10 }] }]
"#,
    );
    let (w, l) = (wasm("payout"), limits());
    let runner = Runner::new(&s, &w, &l);
    assert!(runner.run_rung(200).unwrap().passed);
    let r = runner.run_rung(201).unwrap();
    let failure = r.failure.expect("201 writes exceed 200");
    assert_eq!(failure.stage, Stage::Measure);
    assert_eq!(failure.exceeded[0].limit, "tx_max_write_ledger_entries");
    assert_eq!(failure.exceeded[0].measured, 201);
}

#[test]
fn contract_errors_abort_instead_of_counting_as_a_cliff() {
    let s = scenario(
        r#"
[actors]
member = { kind = "account" }
[workload.setup]
steps = [{ op = "register", args = [{ address = "$member" }] }]
[workload.measure]
steps = [{ op = "count" }]
"#,
    );
    let (w, l) = (wasm("registry_persistent"), limits());
    // Registering the same shared member twice is AlreadyRegistered (contract error 1).
    let err = Runner::new(&s, &w, &l).run_rung(2).unwrap_err().to_string();
    assert!(
        err.contains("contract_error") && err.contains("not a capacity limit"),
        "{err}"
    );
}

#[test]
fn measured_cost_does_not_depend_on_unrelated_state() {
    // A registration touches three entries whatever the population. The host
    // must not charge for the rest of the ledger (it is rebuilt from a
    // snapshot before every measured call, like a network host).
    let s = scenario(
        r#"
[actors]
member = { kind = "account", per_unit = true }
[workload]
measured_unit = "last"
[workload.setup]
steps = [{ op = "register", args = [{ address = "$member" }] }]
[workload.measure]
steps = [{ op = "register", args = [{ address = "$member" }] }]
"#,
    );
    let (w, l) = (wasm("registry_persistent"), limits());
    let runner = Runner::new(&s, &w, &l);
    let small = runner.run_rung(10).unwrap();
    let large = runner.run_rung(1_500).unwrap();
    for m in [
        "cpu_instructions",
        "memory_bytes",
        "footprint_entries",
        "write_entries",
        "write_bytes",
    ] {
        assert_eq!(metric(&small, 0, m), metric(&large, 0, m), "{m}");
    }
}

#[test]
fn authorized_setup_survives_host_rebuilds() {
    // Every setup mint is authorized by the same admin. Rebuilding the host
    // must not reissue an auth nonce already stored on the ledger.
    let text = r#"
schema = 1
name = "t"
[contract]
adapter = "raw"
wasm = "x.wasm"
constructor = [{ address = "$admin" }]
[population]
seed = "test"
[actors]
admin = { kind = "account" }
holder = { kind = "account", per_unit = true }
[workload.setup]
steps = [{ op = "mint", args = [{ address = "$holder" }, { i128 = 100 }] }]
[workload.measure]
steps = [{ op = "mint", args = [{ address = "$holder" }, { i128 = 100 }] }]
[ladder]
start = 1
[limits]
snapshot = "s.json"
"#;
    let s = Scenario::parse(text, "t.toml").unwrap();
    let (w, l) = (wasm("token"), limits());
    let report = Runner::new(&s, &w, &l).run_rung(300).unwrap();
    assert!(report.passed, "{:?}", report.failure);
    assert_eq!(report.setup_invocations, 300);
}
