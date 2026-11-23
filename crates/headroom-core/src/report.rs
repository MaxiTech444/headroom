//! Human-readable renderings of a certificate: Markdown and a single-file HTML page.

use headroom_scenario::ladder::{Phase, Stop};

use crate::certificate::Certificate;
use crate::metrics::Utilisation;
use crate::runner::Stage;

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(unit: &str, n: u32) -> String {
    if n == 1 || unit.ends_with('s') {
        unit.to_string()
    } else {
        format!("{unit}s")
    }
}

fn phase(p: Phase) -> &'static str {
    match p {
        Phase::Probe => "probe",
        Phase::Refine => "refine",
        Phase::Confirm => "confirm",
    }
}

fn util_cell(u: &Utilisation) -> String {
    format!(
        "{} / {} ({})",
        thousands(u.measured),
        thousands(u.limit_value),
        u.percent()
    )
}

/// The one-sentence answer, as the report's first line.
pub fn headline(c: &Certificate) -> String {
    let r = &c.result;
    let unit = &r.unit;
    let name = &c.scenario.definition.name;
    match (r.stop, r.first_failure, &r.binding) {
        (Stop::FailsAtStart, Some(at), Some(b)) => format!(
            "`{name}` fails at the first rung (N = {}): `{}` reaches {}.",
            thousands(u64::from(at)),
            b.limit,
            util_cell(b)
        ),
        (Stop::NoCliffBelowMax, _, binding) => {
            let closest = binding
                .as_ref()
                .map(|b| {
                    format!(
                        " The closest limit at N = {} is `{}` at {}.",
                        thousands(u64::from(r.n_star)),
                        b.limit,
                        b.percent()
                    )
                })
                .unwrap_or_default();
            format!(
                "`{name}`: no cliff found below N = {} {}.{closest}",
                thousands(u64::from(r.n_star)),
                plural(unit, r.n_star)
            )
        }
        (_, Some(at), Some(b)) => {
            let stage = match r.failing_stage {
                Some(Stage::Setup) => "building the population",
                _ => "the measured step",
            };
            format!(
                "`{name}` holds up to **{} {}**. At {} {} fails: `{}` reaches {}.",
                thousands(u64::from(r.n_star)),
                plural(unit, r.n_star),
                thousands(u64::from(at)),
                stage,
                b.limit,
                util_cell(b)
            )
        }
        _ => format!("`{name}`: N* = {}.", thousands(u64::from(r.n_star))),
    }
}

/// Render a certificate as Markdown.
pub fn markdown(c: &Certificate, certificate_path: &str) -> String {
    let r = &c.result;
    let def = &c.scenario.definition;
    let title = def
        .report
        .title
        .clone()
        .or_else(|| def.summary.clone())
        .unwrap_or_else(|| def.name.clone());
    let mut md = String::new();
    md.push_str(&format!("# {title}\n\n"));
    if c.hypothetical {
        md.push_str("> **HYPOTHETICAL**: this run overrides network limits. It is not a capacity figure and is never indexed.\n\n");
    }
    md.push_str(&format!("{}\n\n", headline(c)));
    md.push_str("```bash\n");
    md.push_str(&format!(
        "headroom verify {certificate_path}      # re-derive hashes, re-run the boundary\n"
    ));
    md.push_str(&format!(
        "headroom run {}                        # re-run the whole ladder\n",
        c.scenario.path
    ));
    md.push_str("```\n\n");

    md.push_str("| | |\n|---|---|\n");
    if let Some(b) = &r.binding {
        md.push_str(&format!(
            "| N\\* | **{}** {} |\n",
            thousands(u64::from(r.n_star)),
            plural(&r.unit, r.n_star)
        ));
        if let Some(f) = r.first_failure {
            md.push_str(&format!(
                "| Interval | passes at {}, fails at {} |\n",
                thousands(u64::from(r.n_star)),
                thousands(u64::from(f))
            ));
        }
        md.push_str(&format!("| Binding limit | `{}` |\n", b.limit));
    }
    if let Some(ru) = &r.runner_up {
        md.push_str(&format!(
            "| Runner-up at N\\* | `{}` at {} |\n",
            ru.limit,
            ru.percent()
        ));
    }
    if !r.non_monotonic.is_empty() {
        md.push_str(&format!("| **Non-monotonic** | rungs above the boundary passed: {:?}; N\\* is the lowest boundary found |\n", r.non_monotonic));
    }
    md.push_str(&format!(
        "| Contract | `{}` ({} bytes, sha256 `{}`) |\n",
        c.contract.wasm_path, c.contract.size, c.contract.wasm_sha256
    ));
    md.push_str(&format!(
        "| Limits | {} protocol {} at ledger {}, snapshot `{}` (sha256 `{}`) |\n",
        c.network.name,
        c.network.protocol_version,
        c.network.snapshot_ledger,
        c.limits.snapshot_path,
        c.limits.snapshot_hash
    ));
    md.push_str(&format!(
        "| Host | soroban-sdk {} (protocol {}), auth {} |\n",
        c.host.soroban_sdk, c.host.protocol_version, c.host.auth_mode
    ));
    md.push_str(&format!(
        "| Measurement hash | `{}` |\n| Certificate hash | `{}` |\n\n",
        c.measurement_hash, c.hash
    ));

    md.push_str(
        "## Ladder\n\n| # | N | Phase | Outcome | Highest utilisation |\n|---:|---:|---|---|---|\n",
    );
    for (i, rung) in c.rungs.iter().enumerate() {
        let rep = &rung.report;
        let (outcome, top) = match &rep.failure {
            Some(f) => {
                let stage = match f.stage {
                    Stage::Setup => "setup",
                    Stage::Measure => "measure",
                };
                (
                    format!("**fail** ({stage})"),
                    f.exceeded
                        .first()
                        .map(|u| format!("`{}` {}", u.limit, util_cell(u)))
                        .unwrap_or_default(),
                )
            }
            None => (
                "pass".to_string(),
                rep.ranking()
                    .first()
                    .map(|u| format!("`{}` {}", u.limit, util_cell(u)))
                    .unwrap_or_default(),
            ),
        };
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            i + 1,
            thousands(u64::from(rep.n)),
            phase(rung.phase),
            outcome,
            top
        ));
    }

    if !r.at_n_star.is_empty() {
        md.push_str(&format!("\n## Every limit at N\\* = {}\n\n| Limit | Measured | Limit value | Utilisation | Margin |\n|---|---:|---:|---:|---:|\n", thousands(u64::from(r.n_star))));
        for u in &r.at_n_star {
            md.push_str(&format!(
                "| `{}` | {} | {} | {} | {} |\n",
                u.limit,
                thousands(u.measured),
                thousands(u.limit_value),
                u.percent(),
                u.margin
            ));
        }
        md.push_str("\n`tx_max_size_bytes` is not measured offline: the transaction envelope is not built.\n");
    }

    if let Some(failure) = r
        .first_failure
        .and_then(|n| c.rung(n))
        .and_then(|rep| rep.failure.as_ref())
    {
        md.push_str(&format!(
            "\n## What fails at N = {}\n\n",
            thousands(u64::from(r.first_failure.unwrap_or(0)))
        ));
        md.push_str(&format!("Step `{}`", failure.step));
        if let Some(u) = failure.unit {
            md.push_str(&format!(" (unit {u})"));
        }
        md.push_str(" crosses:\n\n");
        for u in &failure.exceeded {
            md.push_str(&format!(
                "- `{}`: {} — over by {}\n",
                u.limit,
                util_cell(u),
                thousands(u.measured.saturating_sub(u.limit_value))
            ));
        }
        if let Some(e) = &failure.entry {
            md.push_str(&format!(
                "\nResponsible entry: {} key `{}` ({} B key, {} B entry).\n",
                e.durability,
                e.key,
                e.key_bytes,
                thousands(e.entry_bytes)
            ));
        }
    }

    if !c.model.is_empty() {
        md.push_str("\n## Marginal cost (least squares over passing rungs)\n\n| Metric | Per unit | Intercept | R² | Points |\n|---|---:|---:|---:|---:|\n");
        for f in &c.model {
            md.push_str(&format!(
                "| `{}` | {} | {} | {} | {} |\n",
                f.metric, f.per_unit, f.intercept, f.r2, f.points
            ));
        }
    }

    if let Some(policy) = &c.policy {
        md.push_str(&format!(
            "\n## CI policy: {}\n\n",
            if policy.passed {
                "passed"
            } else {
                "**failed**"
            }
        ));
        for v in &policy.violations {
            md.push_str(&format!("- {v}\n"));
        }
        if policy.violations.is_empty() {
            md.push_str("Every `fail_if` rule holds.\n");
        }
    }
    md.push_str(&format!(
        "\n---\nGenerated by headroom {} on {}/{}.\n",
        c.tool.version, c.environment.os, c.environment.arch
    ));
    md
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Inline formatting for the small subset of Markdown the report uses.
fn inline(s: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    let mut bold = false;
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            out.push_str(if code { "</code>" } else { "<code>" });
            code = !code;
        } else if !code && chars[i] == '*' && chars.get(i + 1) == Some(&'*') {
            out.push_str(if bold { "</strong>" } else { "<strong>" });
            bold = !bold;
            i += 1;
        } else if !code && chars[i] == '\\' && chars.get(i + 1) == Some(&'*') {
            out.push('*');
            i += 1;
        } else {
            out.push_str(&escape(&chars[i].to_string()));
        }
        i += 1;
    }
    out
}

/// A line chart of each rung's highest utilisation against N.
fn chart(c: &Certificate) -> String {
    let mut points: Vec<(u32, u64, bool)> = c
        .rungs
        .iter()
        .map(|r| {
            let rep = &r.report;
            let top = rep
                .failure
                .as_ref()
                .and_then(|f| f.exceeded.first())
                .or(rep.ranking().first())
                .map_or(0, |u| u.utilisation_ppm);
            (rep.n, top, rep.passed)
        })
        .collect();
    points.sort_by_key(|p| p.0);
    points.dedup_by_key(|p| p.0);
    let (w, h, pad) = (760.0, 300.0, 48.0);
    let max_n = points.iter().map(|p| p.0).max().unwrap_or(1).max(1) as f64;
    let max_u = points
        .iter()
        .map(|p| p.1)
        .max()
        .unwrap_or(1_000_000)
        .max(1_100_000) as f64;
    let x = |n: u32| pad + (f64::from(n) / max_n) * (w - 2.0 * pad);
    let y = |u: u64| h - pad - (u as f64 / max_u) * (h - 2.0 * pad);
    let mut svg = format!(
        "<svg viewBox=\"0 0 {w} {h}\" role=\"img\" aria-label=\"Highest utilisation by N\">"
    );
    let limit_y = y(1_000_000);
    svg.push_str(&format!("<line x1=\"{pad}\" x2=\"{}\" y1=\"{limit_y:.1}\" y2=\"{limit_y:.1}\" class=\"limit\"/><text x=\"{}\" y=\"{:.1}\" class=\"lbl\" text-anchor=\"end\">limit</text>", w - pad, w - pad, limit_y - 6.0));
    svg.push_str(&format!(
        "<line x1=\"{pad}\" x2=\"{}\" y1=\"{}\" y2=\"{}\" class=\"axis\"/>",
        w - pad,
        h - pad,
        h - pad
    ));
    let path: Vec<String> = points
        .iter()
        .map(|p| format!("{:.1},{:.1}", x(p.0), y(p.1)))
        .collect();
    svg.push_str(&format!(
        "<polyline points=\"{}\" class=\"line\"/>",
        path.join(" ")
    ));
    for p in &points {
        svg.push_str(&format!("<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"4\" class=\"{}\"><title>N = {}: {}.{:02}%</title></circle>", x(p.0), y(p.1), if p.2 { "pass" } else { "fail" }, p.0, p.1 / 10_000, (p.1 % 10_000) / 100));
    }
    svg.push_str(&format!("<text x=\"{pad}\" y=\"{}\" class=\"lbl\">0</text><text x=\"{}\" y=\"{}\" class=\"lbl\" text-anchor=\"end\">N = {}</text>", h - pad + 18.0, w - pad, h - pad + 18.0, thousands(max_n as u64)));
    svg.push_str("</svg>");
    svg
}

/// Render a certificate as one self-contained HTML page (no external assets).
pub fn html(c: &Certificate, certificate_path: &str) -> String {
    let md = markdown(c, certificate_path);
    let mut body = String::new();
    let mut in_table = false;
    let mut in_code = false;
    let mut in_list = false;
    for line in md.lines() {
        if line.starts_with("```") {
            body.push_str(if in_code { "</pre>" } else { "<pre>" });
            in_code = !in_code;
            continue;
        }
        if in_code {
            body.push_str(&format!("{}\n", escape(line)));
            continue;
        }
        if line.starts_with('|') {
            let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
            if cells
                .iter()
                .all(|c| c.chars().all(|ch| matches!(ch, '-' | ':')))
            {
                continue;
            }
            if !in_table {
                body.push_str("<table>");
                in_table = true;
            }
            body.push_str("<tr>");
            for cell in cells {
                body.push_str(&format!("<td>{}</td>", inline(cell)));
            }
            body.push_str("</tr>");
            continue;
        } else if in_table {
            body.push_str("</table>");
            in_table = false;
        }
        if let Some(item) = line.strip_prefix("- ") {
            if !in_list {
                body.push_str("<ul>");
                in_list = true;
            }
            body.push_str(&format!("<li>{}</li>", inline(item)));
            continue;
        } else if in_list {
            body.push_str("</ul>");
            in_list = false;
        }
        if let Some(t) = line.strip_prefix("# ") {
            body.push_str(&format!("<h1>{}</h1>", inline(t)));
        } else if let Some(t) = line.strip_prefix("## ") {
            if t == "Ladder" {
                body.push_str(&format!("<h2>Ladder</h2><figure>{}<figcaption>Highest utilisation at each rung; green passed, red failed.</figcaption></figure>", chart(c)));
            } else {
                body.push_str(&format!("<h2>{}</h2>", inline(t)));
            }
        } else if let Some(t) = line.strip_prefix("> ") {
            body.push_str(&format!("<blockquote>{}</blockquote>", inline(t)));
        } else if line == "---" {
            body.push_str("<hr>");
        } else if !line.trim().is_empty() {
            body.push_str(&format!("<p>{}</p>", inline(line)));
        }
    }
    if in_table {
        body.push_str("</table>");
    }
    if in_list {
        body.push_str("</ul>");
    }
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Headroom — {}</title><style>{}</style></head><body><main>{body}</main></body></html>\n",
        escape(&c.scenario.definition.name),
        STYLE
    )
}

const STYLE: &str = "\
:root{--bg:#0f1419;--fg:#e6e1cf;--muted:#8a9199;--accent:#ffb454;--ok:#7fd962;--bad:#f26d78;--line:#253340}\
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.55 ui-sans-serif,system-ui,sans-serif}\
main{max-width:980px;margin:0 auto;padding:40px 28px 64px}h1{font-size:28px;margin:0 0 16px}h2{font-size:19px;margin:36px 0 12px;color:var(--accent)}\
p{margin:10px 0}code{font:13px ui-monospace,monospace;background:#1a2330;padding:1px 5px;border-radius:4px;word-break:break-all}\
pre{background:#1a2330;padding:14px 16px;border-radius:8px;overflow:auto;font:13px/1.5 ui-monospace,monospace}\
table{border-collapse:collapse;width:100%;margin:10px 0;font-size:14px}td{border-bottom:1px solid var(--line);padding:7px 10px;vertical-align:top}\
tr:first-child td{color:var(--muted);font-weight:600}strong{color:var(--accent)}blockquote{margin:0 0 16px;padding:10px 14px;border-left:3px solid var(--bad);background:#2a1a1e}\
figure{margin:8px 0 18px}svg{width:100%;height:auto;background:#141c24;border-radius:8px}figcaption{color:var(--muted);font-size:13px;margin-top:6px}\
.line{fill:none;stroke:var(--accent);stroke-width:2}.axis{stroke:var(--line)}.limit{stroke:var(--bad);stroke-dasharray:6 5}\
.pass{fill:var(--ok)}.fail{fill:var(--bad)}.lbl{fill:var(--muted);font-size:12px}hr{border:0;border-top:1px solid var(--line);margin:32px 0 12px}";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_separators() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_362), "1,362");
        assert_eq!(thousands(65_536), "65,536");
        assert_eq!(thousands(1_000_000), "1,000,000");
    }

    #[test]
    fn inline_markup() {
        assert_eq!(
            inline("**1,362** `a<b` N\\*"),
            "<strong>1,362</strong> <code>a&lt;b</code> N*"
        );
    }
}
