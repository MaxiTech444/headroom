# Limits and Metrics

> Every resource Headroom measures, every limit it compares against, where each
> number comes from, and how the comparison is made. This document is the
> project's factual foundation: if a number here is wrong, every certificate is
> wrong.

**Snapshot:** Stellar mainnet, protocol 30, read at ledger 65,637,489 on
2026-11-23 with `headroom limits` (which runs `stellar network settings` and
`stellar ledger latest`). The values below are copied from
[`limits/mainnet-p30.json`](../limits/mainnet-p30.json); the names are the network's
own setting names, so every value traces to the setting it came from.

**Limits are network settings, not constants.** Validators vote on them. Any number
below may be stale. That is why Headroom
never hardcodes them: it consumes a **pinned, hashed snapshot** and refuses to run
against a mismatched one.

---

## 1. Per-transaction limits

| Limit | Value | Unit | What it actually constrains |
|---|---:|---|---|
| `tx_max_instructions` | 400,000,000 | CPU instructions | total compute of the whole invocation tree |
| `tx_memory_limit` | 41,943,040 (40 MiB) | bytes | host + guest memory during execution |
| `tx_max_footprint_entries` | 400 | entries | distinct ledger entries read or written in one transaction |
| `tx_max_disk_read_entries` | 200 | entries | entries fetched from disk: classic entries (accounts, trustlines) and archived Soroban entries being restored |
| `tx_max_disk_read_bytes` | 200,000 | bytes | serialized size of those entries |
| `tx_max_write_ledger_entries` | 200 | entries | distinct entries written |
| `tx_max_write_bytes` | 132,096 | bytes | serialized size written |
| `tx_max_size_bytes` | 132,096 | bytes | full envelope including the declared footprint |
| `tx_max_contract_events_size_bytes` | 16,384 | bytes | contract/system events plus the top-level return value |

Note the overlap deliberately: **footprint 400** is the outermost bound, **write 200**
is the practical one for writes, and **write bytes 132,096** can bind before write
entries if the values are large. A batch operation must satisfy all of them at once,
which is why its ceiling is the minimum of several curves.

**Live Soroban state is read from memory, not disk.** Since Protocol 23, live
contract data and code are held in memory: reading them counts toward the footprint
but not toward `tx_max_disk_read_entries` or `tx_max_disk_read_bytes`. Those caps only
bind on classic entries and on archived entries being restored. A query that reads
many live contract entries therefore hits **footprint 400**, not disk-read 200.
(Source: `InvocationResources` in `soroban-env-host` 28.0.1, `host/invocation_metering.rs`,
which documents `disk_read_entries` as "most of the time … 0 or almost 0" and counts
live entries as `memory_read_entries`.)

## 2. Per-ledger limits

| Limit | Value | What it constrains |
|---|---:|---|
| `ledger_max_disk_read_entries` | 2,000 | read entries across all Soroban transactions in a ledger |
| `ledger_max_write_ledger_entries` | 2,000 | written entries across the ledger |
| `ledger_max_write_bytes` | 297,000 | written bytes across the ledger |
| `ledger_max_tx_count` | 2,000 | Soroban transactions per ledger |
| `ledger_max_txs_size_bytes` | 864,000 | total Soroban transaction bytes |
| `ledger_max_dependent_tx_clusters` | 3 | independent clusters a stage may apply in parallel; transactions with conflicting footprints share one cluster |

These do not fail a single transaction; they shape **throughput**. They matter to
Headroom for exactly one output: the contention analysis (see §6), where a
population of writes against one entry is forced into a single cluster and applied
sequentially, rather than failing against any per-transaction budget.

## 3. Entry-level limits

| Limit | Value | Consequence |
|---|---:|---|
| `contract_data_entry_size_bytes` | 65,536 | a single contract-data entry cannot exceed this; the whole instance storage is one such entry |
| `contract_data_key_size_bytes` | 250 | the serialized key, including fixed fields |
| `contract_max_size_bytes` | 131,072 | deployed WASM size (not measured by Headroom; listed for completeness) |

The instance-storage cliff is arithmetic:

```text
available = 65,536 − key bytes − entry metadata (TTL field, discriminant, length)
```

Everything the contract stores under `storage().instance()` shares that one budget.
Values stored as a `Vec` or `Map` under a single key are read and rewritten **in
full** on every mutation, so both the size and the cost grow with the collection.

> One framing note. The SDK's `instance()` doc comment says the limit is "in the
> order of 100 KB serialized" — a stale approximation. The protocol setting is
> 65,536 B and the developer docs are explicit about it. Headroom measures and
> reports the protocol value from the snapshot, never the doc comment.

## 4. Time limits

| Limit | Mainnet | Testnet | Consequence |
|---|---:|---:|---|
| minimum persistent TTL | 2,073,600 ledgers (~120 days) | 120,960 (~7 days) | an entry not extended within this window is archived |
| maximum TTL | network setting | network setting | caps how far ahead an extension can reach |

TTL is not a capacity cliff in the same sense — it is a *cost and operations* axis.
Headroom models it because "your design supports 200,000 users" is only true if you
can also pay to keep 200,000 entries alive. The rent model is in §7.

## 5. The twelve recorded metrics

Headroom records these for every measured call (`crates/headroom-core/src/metrics.rs`).
A zero is a measurement; a value that could not be observed is `null` with a reason,
never zero.

| # | Key | Checked against | Source of truth |
|---:|---|---|---|
| 1 | `cpu_instructions` | `tx_max_instructions` | host metering (`InvocationResources.instructions`) |
| 2 | `memory_bytes` | `tx_memory_limit` | host metering (`mem_bytes`) |
| 3 | `footprint_entries` | `tx_max_footprint_entries` | disk reads + in-memory reads: every footprint entry once |
| 4 | `disk_read_entries` | `tx_max_disk_read_entries` | classic and restored entries (live Soroban reads are in memory) |
| 5 | `disk_read_bytes` | `tx_max_disk_read_bytes` | serialized size of those disk reads |
| 6 | `write_entries` | `tx_max_write_ledger_entries` | read-write entries |
| 7 | `write_bytes` | `tx_max_write_bytes` | serialized size of the entries written |
| 8 | `event_count` | — (context only) | contract events emitted |
| 9 | `event_return_bytes` | `tx_max_contract_events_size_bytes` | encoded events (host) **plus** the encoded return value (Headroom adds it; the host meters events only) |
| 10 | `tx_size_bytes` | `tx_max_size_bytes` | **not observed**: the envelope is not built offline |
| 11 | `entry_bytes` | `contract_data_entry_size_bytes` | largest contract-data `LedgerEntry` the call wrote, from a ledger diff |
| 12 | `key_bytes` | `contract_data_key_size_bytes` | largest contract-data `LedgerKey` the call wrote |

Two definitions are deliberately not the host's:

- **Footprint.** The host's own limit check counts read-write entries twice (once as a
  read, once as a write). The network's footprint is read-only plus read-write entries,
  so Headroom counts each entry once.
- **Written entries.** Entry and key sizes come from comparing the ledger before and
  after the call, which is the ground truth for what was written.

Measured calls run on a host rebuilt from a ledger snapshot, so the host holds only the
entries the call touches — as on the network. A long-lived test host keeps every entry
it ever created and meters map operations by size, which would inflate CPU with the
population (see `ARCHITECTURE.md` §4.1).

## 6. Attribution: from "it failed" to "this limit, on this key"

For each measured operation Headroom computes, for every limit:

```text
utilisation = measured / limit
margin      = limit − measured
```

and ranks them. The highest utilisation is the **binding limit** for that rung; the
second is the **runner-up**. A failure is only reported when a limit is actually
crossed (utilisation > 1.0), not when it is close.

Per-key attribution answers the question a stack trace does not: *which entry is
the problem?* It reports the exact key (encoded and decoded), its serialized size,
its durability, and its contribution to the aggregate.

### Contention model

> **Not implemented in v0.1.** Specified here; it needs the per-cluster bound
> derived first (see the open question below).

Contention is not a metered resource, so it is derived:

1. From the workload, collect the write set of each operation.
2. Group operations by the entries they write.
3. Transactions that write the same entry have conflicting footprints, so under
   parallel apply (CAP-0063) they are placed in one cluster and applied one after
   another. A hot entry's throughput is bounded by how much one cluster can execute
   sequentially within a ledger — not by `ledger_max_tx_count`, and not by one
   write per ledger.
4. Report the hot entries and the share of the workload that serialises on each.

**Open question before implementation:** the exact per-ledger bound for a single
cluster must be derived from CAP-0063 and the snapshot's ledger settings. Until that
derivation is written down and sourced, the analysis reports which entries
serialise, not a throughput number.

The output is a warning class, not a failure: `contention: single hot entry, all
writers serialise in one cluster`. It never fails a run, because no transaction fails. It
is the single most under-reported property in Soroban design, which is why it is on
the report at all.

## 7. Rent model (per-unit cost at scale)

> **Not implemented in v0.1.** The host already meters rent ledger-bytes per call;
> turning that into the outputs below is planned for v0.2.

Persistent and instance entries cost rent when created, when they grow, and when
their TTL is extended. Headroom does not attempt to reproduce the fee formula from
memory; it takes the state-size rent rate from the pinned snapshot and reports:

| Output | Meaning |
|---|---|
| `rent_per_entry_per_year` | cost of keeping one average entry alive for a year |
| `rent_at_N` | total annual rent for the population at the rung |
| `rent_per_user_per_year` | normalised to the scenario's unit, so designs compare |
| `rent_curve` | rent as a function of N, sampled at each rung |

Every rent figure is labelled **modelled**, and the model is documented next to the
certificate. It is presented as a planning number, never as a quote.

## 8. Snapshot files

A limit snapshot is a small JSON document committed under `limits/`, written by
`headroom limits --network <name> --out limits/<file>.json`:

- `network` and `network_passphrase`
- `protocol_version` and the `ledger` sequence the values were read at
- `limits`: the nineteen settings Headroom uses, under the network's own names
- `source`: the commands that produced the values
- `hash`: SHA-256 of the canonical JSON form without the `hash` field

Rules:

1. **No run without a snapshot.** Missing, unparsable, or hash-mismatched snapshots
   exit with code 2 before any execution.
2. **Snapshots are append-only.** A new protocol version adds a file; it never edits
   an old one, because old certificates reference old snapshots.
3. **Certificates carry the hash and the effective values.** The hash makes
   "measured under mainnet protocol 30 at ledger 65,637,489" a verifiable claim; the
   values make the certificate readable on its own.
4. **Drift is visible.** `headroom verify --check-network` reports when current network
   settings differ from the certificate's; `headroom limits --check <file>` reports the
   diff for a snapshot.

## 9. Which limit binds, by design pattern

Empirical expectations Headroom is built to test, stated in advance so the tool can
be shown to be right or wrong:

| Pattern | First limit to bind | Why |
|---|---|---|
| `Vec` of IDs in instance storage | entry size (65,536 B) | one entry holds everything |
| `Vec` of IDs in one persistent entry | entry size | same box, different durability |
| Batch of N transfers | write entries (200) | 2 entries per transfer |
| Batch of N small writes with wide values | write bytes (132,096) | size before count |
| Loop emitting one event per item | events + return (16,384 B) | ~200–500 B per event |
| "Read all and aggregate" query | footprint entries (400) | no iteration primitive exists; live reads are in memory, so disk-read caps do not bind |
| Token balance per holder, one transfer | nothing at any realistic N | footprint is constant |
| Global counter written by every call | contention, not a limit | serialised writes |

Rows 1, 2, 5 and 8 are the ones that surprise people. They are the reason the tool
reports *which* limit rather than *how much*.

## 10. Maintenance

- `docs/LIMITS-AND-METRICS.md` is updated when a protocol upgrade changes a value,
  with the date and source in the same commit.
- A snapshot is added for each new protocol version; old ones stay.
- The Capacity Index is re-run against the new snapshot, and the diff is published
  as a release note: *"SLP-0008 moved 14 of 61 indexed designs' ceilings; 3 designs
  gained capacity, 11 lost it."*
- If a limit's *meaning* changes (not just its value), the certificate schema version
  is bumped. Changing what a number means silently is the one failure mode this
  project cannot afford.
