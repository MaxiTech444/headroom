# Repository Layout

> What lives where, why the boundaries are drawn there, and the rules a pull
> request must respect. This is the structure the project will have when the first
> line of implementation lands.

---

## 1. Tree

```text
headroom/
├── README.md, CONTRIBUTING.md, LICENSE-MIT, LICENSE-APACHE
├── Cargo.toml, Cargo.lock      workspace: three crates
├── rust-toolchain.toml         pinned (1.100.0, wasm32v1-none)
├── .github/workflows/
│   ├── ci.yml                  fmt, clippy, tests; fixture tests and WASM check; doc links
│   └── capacity.yml            verify every certificate, re-run every scenario, check the index
├── crates/
│   ├── headroom-scenario/src/  canonical.rs, error.rs, identity.rs, ladder.rs, limits.rs, scenario.rs
│   ├── headroom-core/src/      metrics.rs, runner.rs, certificate.rs, report.rs, index.rs
│   │   └── tests/fixtures.rs   the runner against the real fixture WASM
│   └── headroom-cli/src/       main.rs: limits | run | report | verify | index
├── contracts/fixtures/         a separate workspace
│   ├── registry-instance/      deliberately overflows instance storage
│   ├── registry-persistent/    the fix: one entry per member
│   ├── escrow/                 one entry per escrow
│   ├── token/                  balance per holder
│   ├── payout/                 batch credits, with and without events
│   └── wasm/                   the built WASM, committed; certificates name these bytes
├── scenarios/                  six scenarios
├── limits/                     mainnet-p30.json, testnet-p30.json
├── evidence/                   certificates (.cert.json) and reports (.md)
├── index/index.json            built from evidence/ by `headroom index`
├── docs/                       the specification; docs/testnet/ holds the live receipt
└── scripts/
    ├── build-fixtures.sh       build the fixtures; --check compares with wasm/
    ├── check-evidence.py       re-run every scenario, compare measurement hashes
    ├── check-links.py          relative Markdown links resolve
    └── testnet_proof.py        rebuild the registry boundary on testnet
```

---

## 2. Placement rules

| If you are adding... | It goes in... | It must not... |
|---|---|---|
| a new limit or resource | `headroom-scenario/src/limits` + `docs/LIMITS-AND-METRICS.md` | be hardcoded in core |
| a new workload family | a new declarative adapter | import `headroom-core` |
| a report format | `headroom-cli` or a renderer beside `certificate` | change the certificate |
| a fixture contract | `contracts/fixtures/<name>/` | contain production code |
| a measurement of a real contract | `index/entries/<contract>/` | be published without a certificate |
| a design note | `docs/` | live only in a PR description |

### Why fixtures are contracts, not mocks

Every fixture is a real Soroban contract with a known, documented cliff. A mock
would prove the harness works; a contract proves the *number* is right, because the
cliff can be checked independently with `stellar contract invoke` on testnet. The
fixtures are also small enough to read in one sitting, which makes them usable as
teaching material.

### Why `index/` is separate from `evidence/`

`evidence/` is the output of this repository's own scenarios: the project proving
itself. `index/` is measurements of **other people's contracts**, contributed by
their authors or by reviewers, each with a certificate and a reproduction command.
Keeping them apart means the project's self-proof cannot be confused with its
ecosystem claims.

At v0.1 no outside contract has been measured yet, so `index/index.json` is built from
the project's own `evidence/` certificates — the fixtures, named as such in
`docs/CAPACITY-INDEX.md`. Contributed measurements will live under `index/entries/`.

---

## 3. Crate boundaries

```text
headroom-cli  ──▶ headroom-core
      │                ▲
      └──▶ headroom-scenario ──┘
```

- `headroom-scenario` knows about schemas, seeds, and file formats. It must not
  import the host or the runner; a validation test should never execute code.
- `headroom-core` knows about the host, measurement, and certificates. It must not
  parse TOML or read environment variables; a measurement function should be a pure
  function of a plan.
- `headroom-cli` is the only place that touches the filesystem broadly, parses
  arguments, prints, and sets exit codes.

The rule of thumb: **a contributor's PR should touch one crate plus its tests plus
one document.** If a change needs all three, the boundary is wrong and the PR
description should say so before the code is written.

---

## 4. Naming

| Thing | Convention | Example |
|---|---|---|
| scenarios | `<design>-<question>.toml` | `escrow-open-escrows.toml` |
| certificates | same base name, `.cert.json` | `escrow-open-escrows.cert.json` |
| reports | same base name, `.md` | `escrow-open-escrows.md` |
| fixtures | the design noun | `registry`, `orderbook` |
| limits | `<network>-p<protocol>.json` | `mainnet-p30.json` |
| index entries | `<org>-<contract>` | `acme-escrow` |

The pattern is boring on purpose: a reader should be able to find the certificate for
a report without opening anything.

---

## 5. What must never be committed

- private keys, seeds, or funded account credentials (the tool needs none)
- certificates produced with `[limits].overrides` (they model hypothetical settings)
- certificates whose `verify` fails
- generated WASM artifacts larger than the repository's policy allows (build in CI;
  commit the SHA-256, not the bytes)
- reports without their certificate

The last two are the ones that erode trust quietly: a report whose certificate is
missing cannot be checked, and a certificate without the bytes it measured cannot be
reproduced.

---

## 6. Growth path

The layout is deliberately flat today. Three later additions have reserved homes:

| Later | Where it will live | Why it is not there now |
|---|---|---|
| live-contract snapshot capture | `headroom-cli snapshot` + `core/runner` | needs the snapshot format to stabilise first |
| HTML report with charts | `headroom-cli/report` | Markdown is enough to prove the idea |
| GitHub Action wrapper | `.github/actions/headroom` | the CLI with a pinned version is sufficient |

Nothing else is planned. A capacity tool that grows a plugin ecosystem before it has
a correct number has optimised the wrong thing.
