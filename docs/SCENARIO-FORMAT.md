# Scenario Format v1

> The scenario file is the whole input to a capacity run: what contract, which
> population, which operations, how far to climb, and under which limits. This
> document specifies v1 as implemented in `crates/headroom-scenario/src/scenario.rs`.

The schema version is `1` and is declared in every file. A breaking change
increments it; additive optional fields do not.

---

## 1. Format choice

TOML. Comments survive review, and hand-edited capacity scenarios are more common
than machine-generated ones. JSON is accepted as an alternative input (`.json`
extension) with identical semantics. The scenario hash in a certificate is computed
over the parsed scenario's canonical JSON form, so comments and layout never change it.

---

## 2. Complete example

[`scenarios/escrow-open-escrows.toml`](../scenarios/escrow-open-escrows.toml):

```toml
schema = 1
name = "escrow-open-escrows"
summary = "Open escrows held by one contract, one persistent entry each"

[contract]
adapter = "raw"
wasm = "../contracts/fixtures/wasm/escrow.wasm"

[population]
unit = "escrow"
seed = "escrow-v1"
max_units = 20000

[actors]
buyer = { kind = "account", per_unit = true }
seller = { kind = "account", per_unit = true }
arbiter = { kind = "account" }

[workload.setup]
steps = [{ op = "create", args = [{ u64 = "$unit.id" }, { address = "$buyer" }, { address = "$seller" }, { address = "$arbiter" }, { i128 = 100 }] }]

[workload.measure]
steps = [
  { op = "create", id = "open-one-more", args = [{ u64 = "$unit.id" }, { address = "$buyer" }, { address = "$seller" }, { address = "$arbiter" }, { i128 = 100 }] },
  { op = "release", id = "release-it", args = [{ u64 = "$unit.id" }, { address = "$buyer" }] },
]

[ladder]
start = 100
growth = 2.0
max = 20000

[limits]
snapshot = "../limits/mainnet-p30.json"

[fail_if]
n_star_below = 20000
```

At rung N, setup creates escrows for units `0..N`, then the two measured steps open and
release escrow N.

---

## 3. Top-level fields

| Field | Type | Required | Meaning |
|---|---|---|---|
| `schema` | integer | yes | must be `1` |
| `name` | string | yes | kebab-case; names the certificate and the index entry |
| `summary` | string | no | one sentence for the report header and the index |
| `contract` | table | yes | what is measured |
| `population` | table | yes | what grows |
| `actors` | table | no | named addresses referenced by steps |
| `workload` | table | yes | setup and measured steps |
| `ladder` | table | yes | how N is searched |
| `limits` | table | yes | which pinned snapshot applies |
| `report` | table | no | where artifacts go |
| `fail_if` | table | no | CI policy; absent means report-only |

Unknown keys **anywhere** are errors: a typo in `growth` that silently defaults would
produce a plausible-looking wrong answer.

---

## 4. `[contract]`

| Field | Type | Required | Meaning |
|---|---|---|---|
| `adapter` | string | yes | must be `raw` in v0.1 |
| `wasm` | path | yes | WASM deployed fresh at every rung, relative to the scenario file |
| `constructor` | list of args | no | constructor arguments (`$n` and per-unit references are not available) |

With the `raw` adapter, each step's `op` is a contract method name and `args` are its
positional, typed arguments. Declarative adapters that map generic intents (`create`,
`release`, `mint`) onto a contract's methods are deferred (see §12): the roadmap's
"adapter creep" risk applied, and `raw` expresses all six v0.1 scenarios.

---

## 5. `[population]`

| Field | Type | Default | Meaning |
|---|---|---|---|
| `unit` | string | `"unit"` | the noun in reports ("1,486 registrants") |
| `seed` | string | required | input to every derived identity; changing it changes the run |
| `max_units` | integer | 100000 | hard ceiling; the ladder never exceeds it |

---

## 6. `[actors]`

| Field | Type | Meaning |
|---|---|---|
| `kind` | `account` \| `contract` | the kind of address |
| `per_unit` | boolean (default `false`) | one address per unit, or one shared address |

Addresses are derived from SHA-256 over length-prefixed `(seed, role, index)` for
per-unit actors and `(seed, role)` for shared ones
(`crates/headroom-scenario/src/identity.rs`). Actor *i* is the same address in every run
and at every rung, so entry keys — and therefore entry sizes — are stable across rungs.
`scripts/testnet_proof.py` derives the same addresses to rebuild the registry state on
testnet.

---

## 7. `[workload]`

| Field | Type | Default | Meaning |
|---|---|---|---|
| `measured_unit` | `next` \| `last` | `next` | which unit the measured steps act on |
| `setup.steps` | list of steps | empty | builds the population |
| `measure.steps` | list of steps | required, non-empty | the measured calls |

`measured_unit` decides what "rung N" means:

- `next`: setup builds units `0..N`; measured steps act on unit `N` — "operate on a full
  population of N", e.g. add a newcomer, transfer from a new holder.
- `last`: setup builds units `0..N-1`; measured steps act on unit `N-1` — "the operation
  that creates the N-th unit", which is what a registry's question means.

Each setup step is invoked once per unit, or once per chunk of units when it sets
`chunk`. Each measured step is invoked once, on a host rebuilt from the ledger so it
holds only what the call touches.

### Steps

| Field | Type | Required | Meaning |
|---|---|---|---|
| `op` | string | yes | contract method (≤ 32 chars of `[A-Za-z0-9_]`) |
| `args` | list of args | no | positional, typed arguments |
| `id` | string | no | label in reports; defaults to `op#index`; unique across the workload |
| `chunk` | integer | no, setup only | invoke once per `chunk` units, with `$chunk.start` and `$chunk.len` |

A batch — one transaction doing N things — is modelled as a contract method that takes
`$n`, as in [`payout-batch-size`](../scenarios/payout-batch-size.toml).

### Arguments

An argument is a one-key table naming its type: `{ u32 = ... }`, `{ u64 = ... }`,
`{ i128 = ... }`, `{ bool = ... }`, `{ symbol = ... }`, `{ string = ... }`,
`{ address = ... }`. The value is a literal or a reference:

| Form | Resolves to | Available in |
|---|---|---|
| `$n` | the rung's population size | setup and measured steps |
| `$unit.index` | the current unit's index | per-unit setup steps, measured steps |
| `$unit.id` | a 64-bit id derived from the seed and index (use `u64` or `i128`) | per-unit setup steps, measured steps |
| `$chunk.start`, `$chunk.len` | the current chunk | chunked setup steps |
| `$<role>` | an actor's address: per-unit actors resolve to the current unit's | wherever a unit exists (shared actors everywhere) |
| `literal:...` | the text after the prefix | anywhere |
| a number or plain text | itself | anywhere |

References are checked at validation time: an undefined actor, a reference used where
it has no value, an actor used as a non-address, or a literal that does not fit its type
(`u32 = -1`) is rejected before anything runs. There is no expression language.

---

## 8. `[ladder]`

| Field | Type | Default | Meaning |
|---|---|---|---|
| `start` | integer | 10 | first N (≥ 1) |
| `growth` | float | 1.6 | multiplier per probe rung; must be > 1.0 |
| `max` | integer | `population.max_units` | last N attempted |
| `resolution` | integer | 1 | stop bisecting when the interval is this small |
| `max_steps` | integer | 40 | hard cap on rungs, confirm rungs included |
| `confirm` | boolean | true | probe rungs above the first failure; flag `non_monotonic` if one passes |

The certificate always states how the search ended: `boundary`, `no_cliff_below_max`,
`fails_at_start` (N\* = 0) or `step_limit` (the interval is wider than `resolution`).

---

## 9. `[limits]`

| Field | Type | Meaning |
|---|---|---|
| `snapshot` | path | pinned snapshot under `limits/`, relative to the scenario file |
| `overrides` | table of `name = value` | hypothetical limits, by setting name |

A run with overrides is marked `hypothetical`, labelled as such in its report, and
refused by `headroom index`. An unknown override name is an error.

---

## 10. `[report]`

| Field | Default | Meaning |
|---|---|---|
| `certificate` | `<--out>/<name>.cert.json` | certificate path, relative to the scenario file |
| `markdown` | `<--out>/<name>.md` | report path, relative to the scenario file |
| `title` | `summary`, else `name` | report heading |

`--out` defaults to `evidence/` in the working directory. Artifacts are written to a
temporary file and renamed, so an interrupted run never leaves a half-written
certificate. HTML is rendered on demand with `headroom report --format html`.

---

## 11. `[fail_if]` — CI policy

| Field | Type | Meaning |
|---|---|---|
| `n_star_below` | integer | exit 1 when the measured N\* is lower |
| `binding_limit_in` | list of limit names | exit 1 when the binding limit is not one of these |

Policy is evaluated from the result, recorded in the certificate (and covered by its
measurement hash), and a failure names the rule that failed.

---

## 12. Validation rules

1. Unknown keys at any level.
2. `schema` other than 1; `name` not kebab-case; `adapter` other than `raw`.
3. `growth <= 1.0`, `start` or `resolution` of 0, `max_steps < 2`, `max < start`,
   `max > population.max_units`.
4. Empty `measure.steps`; a `chunk` on a measured step or of 0; a duplicate step `id`;
   an `op` that is not a valid method name.
5. A reserved or malformed actor role (`n`, `unit`, `chunk`).
6. Every reference rule in §7, and every literal that does not fit its type.
7. An unknown limit name in `fail_if.binding_limit_in` or `limits.overrides`.
8. A limit snapshot whose content does not match its hash (exit 2 at run time).

Each error names the field path, the problem, and the fix.

---

## 13. Deferred from the original specification

| Field | Why it is not in v1 |
|---|---|
| declarative adapters (`escrow`, `token`, ...) | `raw` covers every v0.1 scenario; each adapter is one more thing to trust |
| `contract.id` / `snapshot` (replay of deployed state) | planned for v0.2 as `headroom snapshot` |
| `population.preallocate = false` | measuring cost during growth is a different question; not yet needed |
| `actors.count`, `$<role>[i]` | per-unit actors already cover every scenario |
| step `batch`, `expect` | a batch is a method taking `$n`; any non-success is a finding or an error, never "expected" |
| `ladder.stop_after_failures` | the probe stops at the first failure and the confirm step checks what lies above |
| `fail_if.headroom_at_below` | utilisation at N\* is by definition near 100% for the binding limit, so the rule could never pass; a threshold at a chosen N is the useful version |
| `report.html` | rendered from the certificate on demand instead |

---

## 14. Versioning

| Change | Version |
|---|---|
| new optional field with a safe default | 1 (additive) |
| new adapter | 1 (additive) |
| changed meaning of an existing field | 2 |
| changed limit semantics | 2 |
| changed certificate canonicalisation | 2 |

---

## 15. Authoring guidance

- **One question per scenario.** "How many escrows" and "how fast is release" are two
  scenarios.
- **Choose `measured_unit` for the question.** "How many can it hold" is `last`;
  "does it still work for one more" is `next`.
- **Start below the expected cliff.** The first rung is a control.
- **Set `fail_if` only after the first run.** A gate you have not seen pass is a gate
  you cannot trust.
