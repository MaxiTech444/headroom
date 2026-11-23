//! `headroom`: capacity testing for Soroban contracts.
//!
//! Exit codes: 0 completed, 1 capacity policy failed, 2 could not execute,
//! 3 verification failed.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::{Parser, Subcommand, ValueEnum};
use headroom_core::certificate::{self, reproduce, Certificate, RunInputs};
use headroom_core::report;
use headroom_scenario::ladder::Phase;
use headroom_scenario::{LimitSnapshot, Limits, Scenario};
use serde_json::Value;

const EXIT_POLICY: u8 = 1;
const EXIT_CANNOT_RUN: u8 = 2;
const EXIT_VERIFY: u8 = 3;

const MAINNET_PASSPHRASE: &str = "Public Global Stellar Network ; September 2015";
const TESTNET_PASSPHRASE: &str = "Test SDF Network ; September 2015";

#[derive(Parser)]
#[command(
    name = "headroom",
    version,
    about = "Capacity testing for Soroban contracts: find the N at which a design stops working, and which protocol limit breaks first."
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Fetch live network settings with the Stellar CLI and pin them to a hashed snapshot
    Limits {
        /// Network name (`mainnet`, `testnet`, or one configured in the Stellar CLI)
        #[arg(long, default_value = "mainnet")]
        network: String,
        /// RPC endpoint; required for mainnet, which has no default
        #[arg(long)]
        rpc_url: Option<String>,
        /// Network passphrase (defaults for mainnet and testnet)
        #[arg(long)]
        network_passphrase: Option<String>,
        /// Write the snapshot here
        #[arg(long, conflicts_with = "check")]
        out: Option<PathBuf>,
        /// Compare a committed snapshot's values with the live network instead
        #[arg(long)]
        check: Option<PathBuf>,
    },
    /// Execute a scenario, climb the ladder, write a certificate and report
    Run {
        scenario: PathBuf,
        /// Use this limit snapshot instead of the scenario's `[limits].snapshot`
        #[arg(long)]
        limits: Option<PathBuf>,
        /// Directory for the certificate and report when the scenario sets no paths
        #[arg(long, default_value = "evidence")]
        out: PathBuf,
        /// Print rungs as they finish
        #[arg(long)]
        quiet: bool,
    },
    /// Render a certificate as Markdown, HTML or JSON
    Report {
        certificate: PathBuf,
        #[arg(long, value_enum, default_value_t = Format::Markdown)]
        format: Format,
        /// Write to this file instead of standard output
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Re-derive every hash and re-run the boundary rungs; fail if anything moved
    Verify {
        certificate: PathBuf,
        /// Also compare the pinned snapshot with current network settings (uses the network)
        #[arg(long)]
        check_network: bool,
        /// RPC endpoint for --check-network on mainnet
        #[arg(long)]
        rpc_url: Option<String>,
    },
    /// Validate committed certificates and rebuild the Capacity Index
    Index {
        /// Directory of `*.cert.json` files
        #[arg(long, default_value = "evidence")]
        evidence: PathBuf,
        /// Where the index is written
        #[arg(long, default_value = "index/index.json")]
        out: PathBuf,
        /// Fail if the committed index differs from a fresh build instead of writing it
        #[arg(long)]
        check: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Markdown,
    Html,
    Json,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Cmd::Limits {
            network,
            rpc_url,
            network_passphrase,
            out,
            check,
        } => limits(&network, rpc_url, network_passphrase, out, check),
        Cmd::Run {
            scenario,
            limits,
            out,
            quiet,
        } => run(&scenario, limits, &out, quiet),
        Cmd::Report {
            certificate,
            format,
            out,
        } => report_cmd(&certificate, format, out),
        Cmd::Verify {
            certificate,
            check_network,
            rpc_url,
        } => verify(&certificate, check_network, rpc_url),
        Cmd::Index {
            evidence,
            out,
            check,
        } => index(&evidence, &out, check),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err((code, message)) => {
            eprintln!("error: {message}");
            ExitCode::from(code)
        }
    }
}

type CmdResult = Result<u8, (u8, String)>;

fn cannot(message: impl std::fmt::Display) -> (u8, String) {
    (EXIT_CANNOT_RUN, message.to_string())
}

/// Write via a temporary file and rename, so an interrupted run never leaves
/// a half-written artifact that looks valid.
fn write_atomic(path: &Path, contents: &str) -> Result<(), (u8, String)> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| cannot(format!("{}: {e}", parent.display())))?;
    }
    let tmp = path.with_extension("tmp-headroom");
    std::fs::write(&tmp, contents).map_err(|e| cannot(format!("{}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, path).map_err(|e| cannot(format!("{}: {e}", path.display())))
}

/// Forward slashes and no leading `./`, so certificates read the same everywhere.
fn display_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    s.strip_prefix("./").unwrap_or(&s).to_string()
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir if out.file_name().is_some() => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn stellar(args: &[&str]) -> Result<Value, (u8, String)> {
    let output = Command::new("stellar")
        .args(args)
        .output()
        .map_err(|e| cannot(format!("could not run the Stellar CLI (`stellar`): {e}. Install it from https://developers.stellar.org/docs/tools/cli")))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(text.trim()).map_err(|_| {
        cannot(format!(
            "`stellar {}` did not return JSON: {}{}",
            args.join(" "),
            text.trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    })?;
    if let Some(err) = value.get("error") {
        return Err(cannot(format!(
            "`stellar {}` failed: {err}",
            args.join(" ")
        )));
    }
    if !output.status.success() {
        return Err(cannot(format!(
            "`stellar {}` exited with {}",
            args.join(" "),
            output.status
        )));
    }
    Ok(value)
}

fn fetch_snapshot(
    network: &str,
    rpc_url: Option<&str>,
    passphrase: Option<&str>,
) -> Result<LimitSnapshot, (u8, String)> {
    let passphrase = passphrase
        .map(str::to_string)
        .or_else(|| match network {
            "mainnet" => Some(MAINNET_PASSPHRASE.into()),
            "testnet" => Some(TESTNET_PASSPHRASE.into()),
            _ => None,
        })
        .ok_or_else(|| cannot(format!("pass --network-passphrase for network `{network}`")))?;
    let mut target: Vec<&str> = Vec::new();
    match rpc_url {
        Some(url) => target.extend(["--rpc-url", url, "--network-passphrase", &passphrase]),
        None => target.extend(["--network", network]),
    }
    let mut settings_args = vec!["network", "settings", "--output", "json"];
    settings_args.extend(&target);
    let settings = stellar(&settings_args)?;
    let mut latest_args = vec!["ledger", "latest", "--output", "json"];
    latest_args.extend(&target);
    let latest = stellar(&latest_args)?;
    let protocol = latest
        .get("protocolVersion")
        .and_then(Value::as_u64)
        .ok_or_else(|| cannot("`stellar ledger latest` returned no protocolVersion"))?;
    let sequence = latest
        .get("sequence")
        .and_then(Value::as_u64)
        .ok_or_else(|| cannot("`stellar ledger latest` returned no sequence"))?;
    let limits = Limits::from_stellar_settings(&settings).map_err(cannot)?;
    Ok(LimitSnapshot::new(
        network,
        passphrase,
        protocol as u32,
        sequence as u32,
        "stellar network settings --output json; stellar ledger latest --output json",
        limits,
    ))
}

fn limit_diff(pinned: &Limits, live: &Limits) -> Vec<String> {
    Limits::NAMES
        .iter()
        .filter_map(|name| {
            let (a, b) = (pinned.get(name)?, live.get(name)?);
            (a != b).then(|| format!("{name}: pinned {a}, live {b}"))
        })
        .collect()
}

fn limits(
    network: &str,
    rpc_url: Option<String>,
    passphrase: Option<String>,
    out: Option<PathBuf>,
    check: Option<PathBuf>,
) -> CmdResult {
    let live = fetch_snapshot(network, rpc_url.as_deref(), passphrase.as_deref())?;
    if let Some(path) = check {
        let pinned = LimitSnapshot::load(&path).map_err(cannot)?;
        let diff = limit_diff(&pinned.limits, &live.limits);
        if diff.is_empty() {
            println!(
                "{} matches {network} at ledger {} (protocol {})",
                display_path(&path),
                live.ledger,
                live.protocol_version
            );
            return Ok(0);
        }
        println!(
            "{} differs from {network} at ledger {}:",
            display_path(&path),
            live.ledger
        );
        for line in diff {
            println!("  {line}");
        }
        return Ok(EXIT_VERIFY);
    }
    let text = live.to_pretty_json();
    match out {
        Some(path) => {
            write_atomic(&path, &text)?;
            eprintln!(
                "wrote {} ({network}, protocol {}, ledger {}, sha256 {})",
                display_path(&path),
                live.protocol_version,
                live.ledger,
                live.hash
            );
        }
        None => print!("{text}"),
    }
    Ok(0)
}

fn run(
    scenario_path: &Path,
    limits_override: Option<PathBuf>,
    out_dir: &Path,
    quiet: bool,
) -> CmdResult {
    let scenario = Scenario::load(scenario_path).map_err(cannot)?;
    let wasm_path = normalize(&Scenario::resolve_path(
        scenario_path,
        &scenario.contract.wasm,
    ));
    let wasm = std::fs::read(&wasm_path)
        .map_err(|e| cannot(format!("contract.wasm {}: {e}", wasm_path.display())))?;
    let snapshot_path = limits_override.unwrap_or_else(|| {
        normalize(&Scenario::resolve_path(
            scenario_path,
            &scenario.limits.snapshot,
        ))
    });
    let snapshot = LimitSnapshot::load(&snapshot_path).map_err(cannot)?;
    snapshot
        .limits
        .with_overrides(&scenario.limits.overrides)
        .map_err(cannot)?;

    let cert_path = scenario
        .report
        .certificate
        .as_deref()
        .map(|p| normalize(&Scenario::resolve_path(scenario_path, p)))
        .unwrap_or_else(|| out_dir.join(format!("{}.cert.json", scenario.name)));
    let md_path = scenario
        .report
        .markdown
        .as_deref()
        .map(|p| normalize(&Scenario::resolve_path(scenario_path, p)))
        .unwrap_or_else(|| out_dir.join(format!("{}.md", scenario.name)));

    if !quiet {
        eprintln!(
            "headroom: {} — ladder from {} to {} (growth {})",
            scenario.name,
            scenario.ladder.start,
            scenario.ladder_max(),
            scenario.ladder.growth
        );
    }
    let inputs = RunInputs {
        scenario: &scenario,
        scenario_path: display_path(&normalize(scenario_path)),
        wasm: &wasm,
        wasm_path: display_path(&wasm_path),
        snapshot: &snapshot,
        snapshot_path: display_path(&normalize(&snapshot_path)),
    };
    let certificate = certificate::run(&inputs, |phase, rung| {
        if quiet {
            return;
        }
        let phase = match phase {
            Phase::Probe => "probe",
            Phase::Refine => "refine",
            Phase::Confirm => "confirm",
        };
        let (outcome, top) = match &rung.failure {
            Some(f) => ("FAIL", f.exceeded.first().cloned()),
            None => ("pass", rung.ranking().first().cloned()),
        };
        let top = top
            .map(|u| format!("{} {}", u.limit, u.percent()))
            .unwrap_or_default();
        eprintln!("  N={:<7} {phase:<7} {outcome}  {top}", rung.n);
    })
    .map_err(cannot)?;

    write_atomic(&cert_path, &certificate.to_pretty_json())?;
    let cert_display = display_path(&cert_path);
    write_atomic(&md_path, &report::markdown(&certificate, &cert_display))?;
    println!("{}", report::headline(&certificate).replace("**", ""));
    println!(
        "certificate: {cert_display}\nreport:      {}",
        display_path(&md_path)
    );
    match &certificate.policy {
        Some(policy) if !policy.passed => {
            for v in &policy.violations {
                eprintln!("policy: {v}");
            }
            Ok(EXIT_POLICY)
        }
        _ => Ok(0),
    }
}

fn load_certificate(path: &Path) -> Result<Certificate, (u8, String)> {
    let text =
        std::fs::read_to_string(path).map_err(|e| cannot(format!("{}: {e}", path.display())))?;
    Certificate::from_json(&text).map_err(|e| cannot(format!("{}: {e}", path.display())))
}

fn report_cmd(path: &Path, format: Format, out: Option<PathBuf>) -> CmdResult {
    let certificate = load_certificate(path)?;
    let problems = certificate.integrity_problems();
    if !problems.is_empty() {
        return Err((
            EXIT_VERIFY,
            format!(
                "{} fails integrity checks: {}",
                path.display(),
                problems.join("; ")
            ),
        ));
    }
    let shown = display_path(path);
    let text = match format {
        Format::Markdown => report::markdown(&certificate, &shown),
        Format::Html => report::html(&certificate, &shown),
        Format::Json => certificate.to_pretty_json(),
    };
    match out {
        Some(out) => {
            write_atomic(&out, &text)?;
            eprintln!("wrote {}", display_path(&out));
        }
        None => print!("{text}"),
    }
    Ok(0)
}

fn verify(path: &Path, check_network: bool, rpc_url: Option<String>) -> CmdResult {
    let certificate = load_certificate(path)?;
    let mut failed = false;
    let integrity = certificate.integrity_problems();
    if integrity.is_empty() {
        println!(
            "integrity     ok   measurement {}  certificate {}",
            &certificate.measurement_hash[..16],
            &certificate.hash[..16]
        );
    } else {
        failed = true;
        for p in &integrity {
            println!("integrity     FAIL {p}");
        }
    }

    let scenario = Scenario::load(Path::new(&certificate.scenario.path));
    let wasm = std::fs::read(&certificate.contract.wasm_path);
    let snapshot = LimitSnapshot::load(Path::new(&certificate.limits.snapshot_path));
    match (scenario, wasm, snapshot) {
        (Ok(scenario), Ok(wasm), Ok(snapshot)) => {
            match reproduce(&certificate, &scenario, &wasm, &snapshot) {
                Ok(rungs) => {
                    println!("reproduction  ok   re-ran N = {rungs:?}, identical measurements")
                }
                Err(problems) => {
                    failed = true;
                    for p in problems {
                        println!("reproduction  FAIL {p}");
                    }
                }
            }
        }
        (scenario, wasm, snapshot) => {
            failed = true;
            if let Err(e) = scenario {
                println!("reproduction  FAIL scenario: {e}");
            }
            if let Err(e) = wasm {
                println!(
                    "reproduction  FAIL contract {}: {e}",
                    certificate.contract.wasm_path
                );
            }
            if let Err(e) = snapshot {
                println!("reproduction  FAIL {e}");
            }
        }
    }

    if check_network {
        match fetch_snapshot(
            &certificate.network.name,
            rpc_url.as_deref(),
            Some(&certificate.network.passphrase),
        ) {
            Ok(live) => {
                let diff = limit_diff(&certificate.limits.effective, &live.limits);
                if diff.is_empty() {
                    println!(
                        "drift         none {} limits unchanged at ledger {} (protocol {})",
                        certificate.network.name, live.ledger, live.protocol_version
                    );
                } else {
                    println!("drift         WARN limits changed since the snapshot; the certificate is dated, not false:");
                    for d in diff {
                        println!("              {d}");
                    }
                }
            }
            Err((_, e)) => println!("drift         WARN could not read network settings: {e}"),
        }
    }

    if failed {
        Err((EXIT_VERIFY, format!("{} does not verify", path.display())))
    } else {
        println!(
            "verified: {}",
            report::headline(&certificate).replace("**", "")
        );
        Ok(0)
    }
}

fn index(evidence: &Path, out: &Path, check: bool) -> CmdResult {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(evidence)
        .map_err(|e| cannot(format!("{}: {e}", evidence.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.to_string_lossy().ends_with(".cert.json"))
        .collect();
    paths.sort();
    let mut certificates = Vec::new();
    for path in &paths {
        certificates.push((display_path(path), load_certificate(path)?));
    }
    let built = headroom_core::index::build(&certificates).map_err(|problems| {
        (
            EXIT_VERIFY,
            format!("index rejected:\n  {}", problems.join("\n  ")),
        )
    })?;
    let text = format!(
        "{}\n",
        serde_json::to_string_pretty(&built).expect("serializes")
    );
    if check {
        let committed =
            std::fs::read_to_string(out).map_err(|e| cannot(format!("{}: {e}", out.display())))?;
        if committed != text {
            return Err((
                EXIT_VERIFY,
                format!("{} is out of date; run `headroom index`", display_path(out)),
            ));
        }
        println!(
            "{} is up to date ({} entries)",
            display_path(out),
            certificates.len()
        );
        return Ok(0);
    }
    write_atomic(out, &text)?;
    println!(
        "wrote {} ({} entries)",
        display_path(out),
        certificates.len()
    );
    Ok(0)
}
