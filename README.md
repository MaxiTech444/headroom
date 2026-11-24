# Headroom

**Capacity testing for Soroban contracts — find the N at which a design stops working, and which protocol limit breaks first.**

```text
$ headroom run scenarios/registry-instance-overflow.toml
`registry-instance-overflow` holds up to 1,486 registrants. At 1,487 the measured step fails:
`contract_data_entry_size_bytes` reaches 65,564 / 65,536 (100.04%).
```

That number was predicted from the XDR encoding before the tool ran, measured offline to the
byte, and then **confirmed on Stellar testnet**: a contract holding 1,486 registrants accepted
them, and the 1,487th registration was rejected by the network with *"ContractData size
exceeds network config maximum size: 65564 > 65536"* —
[the receipt](docs/testnet/registry-instance-overflow.json) links every transaction.

> **Status: v0.1.** Five fixture contracts, six scenarios, six committed certificates, a
> Capacity Index built from them, and a live testnet cross-check. Every number in this
> README comes from a committed certificate or the testnet receipt.

---

## The question nobody answers

Every Soroban tool in the ecosystem answers a question about **one invocation, right now**:

- How much CPU did `deposit()` use?
- Did this pull request make `swap()` more expensive?
- Is this storage entry about to expire?

None of them answer the question that actually kills contracts in production:

> **At what number of users, escrows, listings or entries does this design stop working — and what breaks first?**

A registry with 40 members and one with 4,000 run the *same code*. The 40-member version
passes every test, every budget assertion and every audit. At 1,487 members the design above
stops accepting writes forever, and the failure is not a fee spike — it is a structural
rejection that no amount of fee bumping fixes. CPU at that point is **0.87%** of its budget.

Headroom measures that boundary instead of assuming it away.

### Three numbers, not one

| Number | Meaning | Why a contract team needs it |
|---|---|---|
| **N\*** | The largest population at which the scenario still succeeds | Whether the design survives your own roadmap |
| **Binding limit** | Which protocol limit fails first, and by how much | *What to change*: storage layout, batching, events |
| **Marginal cost** | Resource cost added per additional unit | How costs grow before anything fails |

---

## What v0.1 measured

Six scenarios against five fixture contracts, under mainnet limits read from the network at
ledger 65,637,489 (protocol 30). Each row links its certificate; `headroom verify <certificate>`
re-derives it.

| Scenario | Design | N\* | Binding limit at the boundary | CPU at N\* |
|---|---|---:|---|---:|
| [`registry-instance-overflow`](evidence/registry-instance-overflow.md) | every member in one instance-storage `Vec` | **1,486** | `contract_data_entry_size_bytes` 65,564 / 65,536 | 0.87% |
| [`registry-persistent`](evidence/registry-persistent.md) | one persistent entry per member | no cliff below **20,000** | closest: key size 46.4% | 0.07% |
| [`escrow-open-escrows`](evidence/escrow-open-escrows.md) | one persistent entry per escrow | no cliff below **20,000** | closest: key size 33.6% | 0.11% |
| [`token-holder-balances`](evidence/token-holder-balances.md) | balance per holder | no cliff below **20,000** | closest: key size 46.4% | 0.10% |
| [`payout-batch-size`](evidence/payout-batch-size.md) | N recipients credited in one transaction | **200** | `tx_max_write_ledger_entries` 201 / 200 | 6.36% |
| [`payout-batch-events`](evidence/payout-batch-events.md) | the same, one event per recipient | **136** | `tx_max_contract_events_size_bytes` 16,448 / 16,384 | 3.63% |

Three findings worth stating plainly:

1. **Instance storage is a hard ceiling, not a cost.** The registry fails at 1,487 members
   with CPU under 1%. Moving the same data to one persistent entry per member removes the
   ceiling entirely (no cliff below 20,000, flat cost per registration).
2. **Events bind before writes.** Adding one ~120-byte event per recipient lowers a batch
   payout's ceiling from 200 to 136. The write cap is the limit people watch; the event
   budget is the one that fails first.
3. **CPU never bound.** Across all six scenarios the highest CPU utilisation at N\* is 6.4%.
   A tool that only reports CPU would have called every one of these designs safe.

The two no-cliff designs and the token are deliberate negative results: a tool that finds a
cliff everywhere is measuring its own assumptions.

---

## How the 1,486 was predicted before measuring

The registry stores each member as an account `Address` inside one `Vec`. In XDR, an
`ScVal::Address(ScAddress::Account(...))` is 4 (value tag) + 4 (address tag) + 4 (key type) +
32 (key) = **44 bytes**. The rest of the instance `LedgerEntry` — ledger framing, contract
address, WASM hash, the `MEMBERS` key and the `Vec` header — is **136 bytes**. So:

```text
entry(N) = 136 + 44·N  ≤  65,536   ⟹   N ≤ 1,486
```

The ladder measured `entry(1,486) = 65,520` and `entry(1,487) = 65,564`, the marginal-cost
model fitted exactly 44 bytes per registrant with R² = 1.0, and testnet reported 65,564 for
the rejected 1,487th registration. Prediction, offline measurement and network agree to the
byte. If they had not, the method would be wrong (see [`docs/EVIDENCE.md`](docs/EVIDENCE.md)).

---

## Quick start

```bash
git clone https://github.com/MaxiTech444/headroom && cd headroom
cargo build --release
target/release/headroom verify evidence/registry-instance-overflow.cert.json
target/release/headroom run scenarios/payout-batch-events.toml --out /tmp/headroom
```

No Docker, no funded account, no network: the fixture WASM and the limit snapshots are
committed. Only `headroom limits` (refreshing a snapshot) and `verify --check-network` use the
network, through the [Stellar CLI](https://developers.stellar.org/docs/tools/cli).

---

## How it works

```text
scenario.toml  (contract + actors + workload + ladder + pinned limits)
      │
      ├─ validate ──────────► unknown keys rejected, references and types checked,
      │                       snapshot hash verified
      ├─ generate(N) ───────► actors and ids derived from (seed, role, index)
      ├─ execute ───────────► in-process Soroban host (soroban-sdk 29), fresh ledger per
      │                       rung; each measured call runs on a host rebuilt from a
      │                       ledger snapshot, so it holds only that call's footprint
      ├─ meter ─────────────► CPU, memory, footprint, disk reads, writes, write bytes,
      │                       events + return value, written entry and key sizes
      ├─ attribute ─────────► every limit ranked by utilisation; the crossed limit, the
      │                       step, and the entry responsible (for instance storage, the
      │                       largest item inside it)
      ├─ ladder ────────────► geometric probe ─► bisection ─► monotonicity check
      └─ certificate ───────► JSON + Markdown, with a measurement hash that is identical
                              on every machine and a whole-document hash
```

## Interface

| Command | Purpose |
|---|---|
| `headroom limits` | Read live network settings with the Stellar CLI and pin a hashed snapshot (`--check` compares) |
| `headroom run <scenario>` | Climb the ladder, write a certificate and a Markdown report |
| `headroom report <certificate>` | Render Markdown, a single-file HTML page with a chart, or JSON |
| `headroom verify <certificate>` | Recompute both hashes and re-run the boundary rungs; `--check-network` reports limit drift |
| `headroom index` | Validate certificates and rebuild [`index/index.json`](index/index.json) (`--check` for CI) |

Exit codes: `0` completed, `1` a `fail_if` policy failed, `2` could not execute, `3`
verification failed.

---

## What Headroom deliberately does not do

- **Not a load tester.** It pushes *state* at a contract and finds a ceiling; it does not
  generate traffic or measure throughput.
- **Not a fuzzer, not an audit.** Passing every rung says nothing about correctness.
- **Not a fee estimator.** It reports resources.
- **Not the whole transaction.** The envelope (and so `tx_max_size_bytes`) is not built
  offline, and auth is mocked. See [`docs/LIMITATIONS.md`](docs/LIMITATIONS.md).

## Repository map

```text
crates/headroom-scenario   schema, snapshots, identities, ladder search (no host)
crates/headroom-core       runner, metering, attribution, certificates, reports, index
crates/headroom-cli        the `headroom` binary
contracts/fixtures         five contracts written to fail (or not) for a known reason,
                           with their committed WASM in contracts/fixtures/wasm
scenarios/                 six scenarios
limits/                    pinned mainnet and testnet snapshots (protocol 30)
evidence/                  committed certificates and reports
index/index.json           the Capacity Index, rebuilt from evidence/
docs/testnet/              the live testnet receipt
scripts/                   fixture build check, evidence check, testnet proof, link check
```

## Documentation

- [`docs/PROBLEM.md`](docs/PROBLEM.md), [`docs/LANDSCAPE.md`](docs/LANDSCAPE.md), [`docs/DECISIONS.md`](docs/DECISIONS.md) — why
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), [`docs/SCENARIO-FORMAT.md`](docs/SCENARIO-FORMAT.md), [`docs/LIMITS-AND-METRICS.md`](docs/LIMITS-AND-METRICS.md) — how
- [`docs/EVIDENCE.md`](docs/EVIDENCE.md), [`docs/CAPACITY-INDEX.md`](docs/CAPACITY-INDEX.md) — proof
- [`docs/ROADMAP.md`](docs/ROADMAP.md), [`docs/INTEGRATIONS.md`](docs/INTEGRATIONS.md), [`docs/LIMITATIONS.md`](docs/LIMITATIONS.md), [`docs/FAQ.md`](docs/FAQ.md), [`docs/GLOSSARY.md`](docs/GLOSSARY.md)

## Contributing

Start with [`CONTRIBUTING.md`](CONTRIBUTING.md). CI runs formatting, clippy and tests,
rebuilds the fixture WASM and checks it matches the committed bytes, and re-runs every
scenario to check every committed measurement hash.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Unless you state otherwise, any contribution you intentionally submit is dual-licensed on
the same terms, with no additional conditions.
