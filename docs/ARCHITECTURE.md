# Architecture

> Three crates, one measurement core, and a determinism contract that every other
> design decision serves.

---

## 1. Design constraints that drive the whole architecture

| Constraint | Consequence |
|---|---|
| A single run must finish in seconds, offline | in-process host execution, no network, no funded accounts |
| A certificate must be re-derivable by a stranger | everything that affects a number goes into the certificate |
| Attribution is the product, not the aggregate | measurement is per operation, per limit, per key — not one total |
| Thousands of executions per ladder | the runner must be reusable without re-validating or re-reading the scenario |
| Limits move | no constant is compiled in; the snapshot is an input |
| Contributors arrive with small PRs | strict crate boundaries; no PR should need to understand the whole system |

---

## 2. Component map

```text
                 ┌──────────────────────────────────────────────┐
                 │              headroom-cli                    │
                 │  limits | run | report | verify | index      │
                 └───────────────┬──────────────────────────────┘
                                 │ orchestration only
        ┌────────────────────────┼─────────────────────────┐
        ▼                        ▼                         ▼
┌────────────────┐     ┌────────────────────┐     ┌──────────────────┐
│headroom-scenario│     │  headroom-core     │     │  certificate I/O │
│ schema, validate│────▶│  runner, meter,    │────▶│  hash chain,     │
│ population gen  │     │  attribution,      │     │  render, verify  │
│ ladder control  │◀────│  ladder executor   │     └──────────────────┘
└────────────────┘     └─────────┬──────────┘
                                 │ embeds
                                 ▼
                       ┌──────────────────────┐
                       │ soroban host + ledger│
                       │ snapshot + cost cfg  │
                       └──────────────────────┘
```

Dependency rule: `headroom-cli` depends on both; neither core nor scenario depends on
the CLI. Rendering and hashing live in a small module shared by CLI and verify, so a
certificate can be checked without the orchestration layer.

---

## 3. `headroom-scenario`

**Responsibility:** turn a declarative file into a deterministic, executable plan.

| Module | Job |
|---|---|
| schema | deserialize and validate the versioned scenario; reject unknown keys |
| population | build actor sets and per-unit identity from N and the seed |
| steps | resolve each operation's parameters (literals, actor refs, derived ids) |
| ladder | produce the sequence of rungs from the growth and refinement config |
| limits | load a snapshot, verify its hash, expose values by name |
| errors | one error type with actionable messages, each naming the offending field |

Rules:

- **Unknown keys are errors**, never warnings. A silently ignored `stop_after` is a
  wrong certificate.
- **No I/O beyond reading the scenario and the limit snapshot.** No clock, no
  environment-dependent defaults, no network.
- **Identity is derived, never random.** A unit's ID is a function of
  `(scenario_seed, role, index)`. Two runs produce the same keys, so the same
  entries, so the same sizes.

---

## 4. `headroom-core`

**Responsibility:** execute a plan and measure it. The only crate that knows what a
host is.

### 4.1 Runner

Implemented in `crates/headroom-core/src/runner.rs` on `soroban-sdk` 29.0.1 with the
`testutils` feature (host protocol 29).

- Builds a fresh, empty ledger for each rung and deploys the contract from its WASM
  bytes. Rungs never share state.
- Executes the `setup` steps to build the population, then each `measure` step in
  declared order. Authorization is mocked (`Env::mock_all_auths`); the certificate
  records the auth mode.
- **Rebuilds the host from a ledger snapshot** before every measured call and every 64
  setup calls. A long-lived test host keeps every entry it ever created in its storage
  map and meters map operations by size, so CPU would grow with the population even
  for a call that touches three entries (measured: 289k instructions at N = 10, 1.02M at
  N = 1,000 for the same registration, before this change; 279,103 at every N after it).
  A network host only ever holds one transaction's footprint, which the rebuild
  reproduces.
- Seeds each rebuilt host's PRNG from `(seed, N, rebuild count)`. Every new test host
  starts from a zero seed, and mocked auth draws nonces from it, so a rebuilt host would
  otherwise reissue a nonce already stored on the ledger (`Error(Auth, ExistingValue)`).

**Limits.** The host's own resource-limit check panics on the first crossing, so it is
turned off; the runner ranks every metric against the snapshot itself (§4.3). CPU and
memory still stop at the snapshot's `tx_max_instructions` and `tx_memory_limit` through
the host budget. Setup calls are checked against every per-transaction limit as they
run; entry and key sizes are checked once the population is built.

### 4.2 Meter

Wraps each measured invocation and reads the host's own accounting. Most of this
already exists in `soroban-env-host` (checked against 28.0.1,
`host/invocation_metering.rs`), and the meter is built on it rather than
re-implemented:

- `Host::enable_invocation_metering` records, per invocation, an
  `InvocationResources`: instructions, memory, disk and in-memory read entries,
  write entries, disk-read and write bytes, contract event bytes, and rent
  ledger-bytes and bumps. `get_last_invocation_resources` returns the totals and
  `get_detailed_last_invocation_resources` the per-sub-call tree, which is what
  attribution to a specific call needs.
- `Host::set_invocation_resource_limits` (behind the host's `testutils` feature)
  takes an `InvocationResourceLimits` and checks those resources plus contract-data
  key size, contract-data entry size and contract-code entry size. The limit snapshot
  is mapped onto this struct, so the host reports which limits a call exceeded.

Headroom adds what the host does not provide:

- Per-key entry sizes for attribution, by serializing each touched entry's key and
  value independently.
- Return-value bytes, which share `tx_max_events_return_bytes` with event bytes.
- Pre/post ledger diff, which is the ground truth for "what did this call actually
  write", as opposed to what it declared.

The declared footprint and the actual ledger diff are compared. A contract that
declares more than it touches wastes transaction size; one that touches more than it
declares fails. Both are reported.

### 4.3 Attribution engine

For a measured operation and a limit snapshot, produces a ranked list of
`(limit, measured, limit_value, utilisation, margin)` plus the per-key breakdown.
Pure function over measurements — no host access — which is why it is trivially
unit-testable and why contributors can work on it without touching the runner.

### 4.4 Ladder executor

A controller that asks the scenario for rungs, executes them, and decides what to do
next. Deliberately not a loop with a fixed step:

1. **Probe.** Start at `start`, multiply by `growth` each rung until the first
   failing rung or `max`.
2. **Refine.** Binary search between the last passing rung and the first failing rung
   until `resolution` (absolute N) or `max_steps` is reached.
3. **Confirm.** Bisection assumes that once a rung fails, every larger rung fails
   too. Designs that shard or page their state can break that: a bucket fills and
   fails, then a larger N spills into a new bucket and passes. Confirm runs a few
   rungs above the first failure (at the probe's growth factor, up to `max`). If any
   of them passes, the certificate marks the result `non_monotonic`, lists the
   passing rungs, and reports `N*` as the lowest boundary found rather than a ceiling.
   Re-running the boundary rung itself proves nothing on a deterministic host and is
   not done.
4. **Stop early** when configured, and say so in the certificate. "No cliff found
   below 100,000" is a valid, publishable result.

Each rung records: N, per-step measurements, outcome, error class,
and the utilisation table. The controller is the only stateful component, and its
entire state is serialisable — which is what allows a run to be resumed and what
makes the certificate a complete description of what happened.

### 4.5 Error taxonomy

"Transaction failed" is not a finding, so every failure is one of two kinds:

| Kind | Meaning | Result |
|---|---|---|
| **limit crossed** | a metered value exceeded its snapshot limit, in setup or in a measured step, or the host budget ran out of CPU or memory | the rung fails, with every crossed limit, the step, the unit and the responsible entry recorded |
| **call failed** | a contract error (`contract_error`) or any other host error (`host_error`) | the whole run stops with exit 2 and the host's diagnostic events |
| scenario invalid | config could not produce a plan | rejected before execution, exit 2 |

Only a crossed limit is a capacity cliff. A contract error at scale is a correctness
bug — attaching it to a capacity number would be dishonest — so it stops the run and
names the step, the unit and the error.

## 5. Certificates

### 5.1 What goes in

| Field | Why it must be there |
|---|---|
| `schema_version` | the contract with consumers |
| `tool_version` + commit | reproducibility |
| `scenario` (canonical form + hash) | defines the question |
| `contract.wasm_sha256`, `size` | the bytes measured |
| `network`, `protocol_version` | the rules |
| `limits.snapshot_hash` | the limits used, verifiable independently |
| `environment` | OS, arch, Rust, SDK, host build — differences must be visible |
| `rungs[]` | every N, every measurement, every outcome |
| `result.n_star`, `interval`, `binding_limit`, `runner_up` | the answer |
| `model` | marginal cost fit and its residuals |
| `measurement_hash` | over the measured part only (see 5.2) |
| `hash` | over the canonical form, with the parent hashes included |

### 5.2 Hash chain

```text
measurement_hash = H( canonical(scenario, contract, network, limits,
                                rungs, result, model) )
certificate.hash = H( canonical(certificate without hash) )
```

The two hashes answer different questions. `measurement_hash` excludes
`tool_version`, `environment` and anything else that describes *where* a run
happened, so two machines that measure the same thing produce the same
`measurement_hash` — that is the value the determinism contract (§6) promises to
reproduce. `certificate.hash` covers everything, so editing the recorded environment
is still detected. Wall-clock timings are never recorded inside a certificate;
the performance budget (§7) is checked by benchmarks, not by certificates.

The canonical form is sorted-key JSON with fixed number formatting. `verify`
recomputes it and compares. A certificate whose numbers were edited by hand fails
verification even if the edit looks plausible.

The chain also links:

- the **scenario hash**, so a certificate cannot be paired with a different question;
- the **limit snapshot hash**, so it cannot be re-labelled with different rules;
- the **parent certificate hash** for index entries that supersede an earlier run.

### 5.3 Verification

`headroom verify <certificate>` performs three checks, each of which can fail
independently:

1. **Integrity** — recompute the hash chain.
2. **Reproduction** — check the scenario, WASM and snapshot are the ones named, then
   re-run `N*` and the first failing rung and compare their reports exactly (integers, no tolerance: the host is deterministic).
3. **Drift** — report whether the pinned snapshot still matches current network
   settings, and whether the WASM hash still matches the artifact.

`verify` is the only command allowed to touch the network, and only for check 3, and
only when explicitly asked (`--check-network`).

---

## 6. Determinism contract

| Source of nondeterminism | How it is removed |
|---|---|
| randomness | seeded PRNG; seed in the scenario and certificate |
| wall clock | absent; TTL math uses ledgers |
| hash-map iteration order | ordered maps everywhere |
| address allocation | derived from seed + role + index |
| host cost settings | taken from the snapshot, recorded |
| environment | recorded; a difference is reported, not hidden |
| concurrency | none; single-threaded ladder |

Consequence: two people on two machines, with the same crates and the same snapshot,
produce byte-identical measurements. When they don't, the certificate names the
difference. Determinism is not a nice property here — it is what lets a reviewer
trust a number they did not compute.

---

## 7. Performance budget

| Operation | Target | Measured at v0.1 (release build, one core) |
|---|---|---|
| One rung at N = 1,000 with one setup step | < 250 ms | ~360 ms (`registry-persistent`) |
| Registry ladder, 19 rungs, N up to 3,808 | — | 14 s |
| Ladder to N = 20,000 (9 rungs, growth 2) | < 20 s for 12 rungs to 50,000 | 55 s – 2 min 16 s |
| `verify` | < 5 s | 0.05 s (payout), 1.7 s (registry), 70–90 s at N\* = 20,000 (rebuilds the whole population) |
| Six committed scenarios end to end | — | ~5 min |

The budget is **not met** above a few thousand units. Building a population is one host
invocation per unit, plus a ledger snapshot every 64 calls, so cost grows faster than
linearly. The next step is to seed population state directly instead of invoking a
contract N times (see `ROADMAP.md`), which is also what A4's 100,000 needs.

## 8. What is deliberately not built

- a plugin system (adapters are declarative first; native code only where a workload
  genuinely cannot be expressed)
- a database (certificates are files in git; the index is built from them)
- a web service (the report is a single self-contained HTML file)
- a scheduler (a ladder is fixed; adaptive search is a later, measurable feature)
- a chain client inside the runner (live access is a separate, optional module used
  only by `verify --check-network` and index snapshots)

Each omission is a place where a contributor could add complexity without adding
evidence. The project's credibility depends on the opposite.

---

## 9. Testing strategy

| Layer | What is tested | How |
|---|---|---|
| schema | every valid and invalid field, unknown keys, version handling | table-driven cases with golden errors |
| population | determinism across runs and machines | golden hashes of generated plans |
| ladder | boundary discovery against synthetic pass/fail curves | injectable executor |
| attribution | ranking, tie-breaking, zero-baseline behaviour | pure-function unit tests |
| certificate | canonicalisation stability, hash chain, tamper detection | golden certificates + deliberate edits |
| runner | known fixtures with hand-computed expectations | integration tests, `#[ignore]` offline suite |
| end-to-end | a fixture with a known cliff at a known N | the escrow and registry fixtures |

The end-to-end test is the one that matters: a fixture whose cliff is known from
first principles, asserted to within ±1. If that test drifts, the tool is wrong.
