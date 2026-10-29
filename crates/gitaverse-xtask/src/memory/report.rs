//! `--report`: what each scenario is for, as metrics with their targets (docs/documentation/
//! testing.md, "Memory scenarios"), and the mappings of the app by category. Each metric is
//! computed per run and the median of the runs is reported. Targets are reported, never
//! asserted: only `--budget-mb` fails the task.

use std::fmt::Write as _;

use super::{Run, Sample, ScenarioResult, mb};

/// The mapping categories of the report, in order.
pub const CATEGORIES: [&str; 7] = [
    "binary",
    "GL/Mesa",
    "Vulkan ICDs",
    "fonts",
    "[heap]",
    "arenas+anon",
    "other",
];

/// The category of a mapping of [`super::breakdown`]: the measured binary, the GL and Mesa
/// driver libraries (LLVM and libdrm with them), the Vulkan loader and drivers, fonts, the main
/// heap, anonymous memory (the other malloc arenas, thread stacks, GPUI's buffers) and the
/// rest.
pub fn category(name: &str, binary: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if name == binary {
        "binary"
    } else if name == "[heap]" {
        "[heap]"
    } else if name == "[anon]" {
        "arenas+anon"
    } else if lower.contains("vulkan") {
        "Vulkan ICDs"
    } else if [
        "libgl", "libegl", "gallium", "glapi", "mesa", "_dri", "dri_", "nvidia", "libllvm",
        "libdrm", "libgbm",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        "GL/Mesa"
    } else if [".ttf", ".otf", ".ttc"].iter().any(|e| lower.ends_with(e)) {
        "fonts"
    } else {
        "other"
    }
}

/// The PSS of `breakdown` by [`CATEGORIES`], in kB, in that order.
pub fn categories(breakdown: &[(String, u64)], binary: &str) -> Vec<(&'static str, u64)> {
    let mut out: Vec<(&'static str, u64)> = CATEGORIES.iter().map(|c| (*c, 0)).collect();
    for (name, kb) in breakdown {
        let c = category(name, binary);
        if let Some(slot) = out.iter_mut().find(|(n, _)| *n == c) {
            slot.1 += kb;
        }
    }
    out
}

/// The least-squares slope of `points` (`x`, `y`); 0 with fewer than two distinct `x`.
pub fn slope(points: &[(f64, f64)]) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "a few hundred points")]
    let n = points.len() as f64;
    if points.len() < 2 {
        return 0.0;
    }
    let mx = points.iter().map(|p| p.0).sum::<f64>() / n;
    let my = points.iter().map(|p| p.1).sum::<f64>() / n;
    let sxx: f64 = points.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let sxy: f64 = points.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    if sxx == 0.0 { 0.0 } else { sxy / sxx }
}

/// The median of `values` (the mean of the middle two for an even count); `None` when empty.
pub fn median_f(values: &[f64]) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => sorted.get(n / 2).copied(),
        _ => Some((sorted.get(n / 2 - 1)? + sorted.get(n / 2)?) / 2.0),
    }
}

/// kB as MB (MiB).
#[expect(clippy::cast_precision_loss, reason = "memory sizes far below 2^52 kB")]
pub fn mib(kb: u64) -> f64 {
    kb as f64 / 1024.0
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq)]
pub struct Metric {
    /// The scenario's label (or `tabs` for the slope over the `tabs-<n>` scenarios).
    pub scenario: String,
    /// What is measured.
    pub name: String,
    /// The median over the runs; `None` when a phase or the reference scenario is missing.
    pub value: Option<f64>,
    /// Its unit.
    pub unit: &'static str,
    /// The target the value should stay at or under.
    pub target: Option<f64>,
}

impl Metric {
    fn new(scenario: &str, name: &str, value: Option<f64>, unit: &'static str) -> Self {
        Self {
            scenario: scenario.to_owned(),
            name: name.to_owned(),
            value,
            unit,
            target: None,
        }
    }

    fn at_most(mut self, target: f64) -> Self {
        self.target = Some(target);
        self
    }

    /// `meets`, `misses`, or `-` without a target or a value.
    pub fn verdict(&self) -> &'static str {
        match (self.value, self.target) {
            (Some(v), Some(t)) if v <= t => "meets",
            (Some(_), Some(_)) => "misses",
            _ => "-",
        }
    }
}

/// The sample of the phase `label` of a run.
pub fn phase<'a>(run: &'a Run, label: &str) -> Option<&'a Sample> {
    run.phases.iter().find(|(l, _)| l == label).map(|(_, s)| s)
}

/// The median over the runs of `f`, skipping runs where it has no value.
fn per_run(r: &ScenarioResult, f: impl Fn(&Run) -> Option<f64>) -> Option<f64> {
    let values: Vec<f64> = r.runs.iter().filter_map(f).collect();
    median_f(&values)
}

fn pss(run: &Run, label: &str) -> Option<f64> {
    phase(run, label).map(|s| mib(s.total.pss_kb))
}

/// The metrics of every scenario of `results`. `history-*` and `diff` are compared with the
/// `100k` scenario (600 commits) when it ran too.
pub fn metrics(results: &[ScenarioResult]) -> Vec<Metric> {
    let base = results.iter().find(|r| r.label == "100k");
    let base_pss = base.and_then(|b| per_run(b, |run| pss(run, "settled")));
    let base_hwm =
        base.and_then(|b| per_run(b, |run| phase(run, "settled").map(|s| mib(s.peak_rss_kb))));
    let mut out = Vec::new();
    let mut tabs = Vec::new();
    for r in results {
        let l = r.label.as_str();
        if let Some(n) = l.strip_prefix("history-") {
            let loaded = per_run(r, |run| pss(run, "loaded"));
            let mut m = Metric::new(l, "settled PSS, whole history", loaded, "MB");
            if n == "100k" {
                m = m.at_most(250.0);
            }
            out.push(m);
            let anon = per_run(r, |run| {
                phase(run, "loaded").map(|s| mib(s.total.pss_anon_kb))
            });
            out.push(Metric::new(l, "anonymous PSS", anon, "MB"));
            let hwm = per_run(r, |run| phase(run, "refreshed").map(|s| mib(s.peak_rss_kb)));
            out.push(Metric::new(
                l,
                "peak RSS (VmHWM) after a refresh",
                hwm,
                "MB",
            ));
            let refresh = per_run(r, |run| Some(pss(run, "refreshed")? - pss(run, "loaded")?));
            out.push(Metric::new(l, "PSS growth after a refresh", refresh, "MB"));
            let per_k = per_run(r, |run| {
                #[expect(clippy::cast_precision_loss, reason = "commit counts")]
                let extra = run.commits?.checked_sub(600)? as f64 / 1000.0;
                (extra > 0.0).then_some((pss(run, "loaded")? - base_pss?) / extra)
            });
            out.push(Metric::new(
                l,
                "PSS per 1000 commits (vs 100k)",
                per_k,
                "MB",
            ));
            let ratio = per_run(r, |run| {
                let settled = pss(run, "loaded")? - base_pss?;
                let peak = mib(phase(run, "refreshed")?.peak_rss_kb) - base_hwm?;
                (settled > 0.0).then_some(peak / settled)
            });
            out.push(Metric::new(l, "peak delta / settled delta", ratio, "x").at_most(2.0));
        } else if l == "100k" {
            let settled = per_run(r, |run| pss(run, "settled"));
            out.push(
                Metric::new(l, "settled PSS, 600 commits loaded", settled, "MB").at_most(250.0),
            );
        } else if l == "diff" {
            let big = per_run(r, |run| pss(run, "big"));
            out.push(Metric::new(l, "PSS with the 500k-line diff", big, "MB"));
            let vs_base = base_pss.and_then(|b| big.map(|v| v - b));
            out.push(Metric::new(l, "delta against 100k", vs_base, "MB").at_most(60.0));
            let vs_ready = per_run(r, |run| Some(pss(run, "big")? - pss(run, "ready")?));
            out.push(Metric::new(
                l,
                "delta against the open repository",
                vs_ready,
                "MB",
            ));
            let hover = per_run(r, |run| Some(pss(run, "hover")? - pss(run, "big")?));
            out.push(Metric::new(l, "growth after the hover storm", hover, "MB").at_most(5.0));
            let lock = per_run(r, |run| pss(run, "lockfile"));
            out.push(Metric::new(
                l,
                "PSS with the rewritten lockfile",
                lock,
                "MB",
            ));
            let back = per_run(r, |run| Some(pss(run, "small")? - pss(run, "lockfile")?));
            out.push(Metric::new(l, "change after a small file", back, "MB"));
        } else if l == "cycle" {
            let first = per_run(r, |run| pss(run, "opened 0"));
            out.push(Metric::new(l, "PSS after the first open", first, "MB"));
            let per_cycle = per_run(r, |run| {
                let closed: Vec<(f64, f64)> = run
                    .phases
                    .iter()
                    .filter_map(|(label, s)| {
                        let i: f64 = label.strip_prefix("closed ")?.parse().ok()?;
                        Some((i, mib(s.total.pss_kb)))
                    })
                    .collect();
                (closed.len() >= 2).then(|| slope(&closed))
            });
            out.push(
                Metric::new(l, "PSS slope after each close", per_cycle, "MB/cycle").at_most(0.2),
            );
            let last = per_run(r, |run| {
                let (_, s) = run
                    .phases
                    .iter()
                    .rev()
                    .find(|(l, _)| l.starts_with("closed "))?;
                Some(mib(s.total.pss_kb) - pss(run, "opened 0")?)
            });
            out.push(Metric::new(l, "last close minus first open", last, "MB").at_most(3.0));
        } else if let Some(n) = l.strip_prefix("tabs-").and_then(|n| n.parse::<u32>().ok()) {
            let visited = per_run(r, |run| pss(run, "visited"));
            let mut m = Metric::new(l, "PSS with every tab visited", visited, "MB");
            if n >= 25 {
                m = m.at_most(250.0);
            }
            out.push(m);
            #[expect(clippy::cast_precision_loss, reason = "process counts")]
            let procs = per_run(r, |run| {
                phase(run, "visited").map(|s| (s.children + 1) as f64)
            });
            out.push(Metric::new(l, "processes (app and git)", procs, ""));
            if let Some(v) = visited {
                tabs.push((f64::from(n), v));
            }
        } else if l == "soak" {
            let first = per_run(r, |run| pss(run, "touch 0"));
            out.push(Metric::new(l, "PSS after the first refresh", first, "MB"));
            let plateau = per_run(r, |run| Some(pss(run, "idle")? - pss(run, "touch 0")?));
            out.push(
                Metric::new(l, "after the idle minus first refresh", plateau, "MB").at_most(10.0),
            );
            let second_half = per_run(r, |run| {
                let points: Vec<(f64, f64)> = run
                    .phases
                    .iter()
                    .filter_map(|(label, s)| {
                        let k: f64 = label.strip_prefix("touch ")?.parse().ok()?;
                        Some((k, mib(s.total.pss_kb)))
                    })
                    .collect();
                let half = points.last()?.0 / 2.0;
                let late: Vec<(f64, f64)> = points.into_iter().filter(|p| p.0 >= half).collect();
                (late.len() >= 2).then(|| slope(&late) * 100.0)
            });
            out.push(
                Metric::new(l, "PSS slope, second half", second_half, "MB/100 refreshes")
                    .at_most(1.0),
            );
        } else {
            let settled = per_run(r, |run| pss(run, "settled"));
            out.push(Metric::new(l, "settled PSS", settled, "MB"));
        }
    }
    if tabs.len() >= 2 {
        out.push(
            Metric::new("tabs", "PSS per open tab", Some(slope(&tabs)), "MB/tab").at_most(1.0),
        );
    }
    out
}

/// The report: the metrics with their targets, then the app's mappings by category.
pub fn format_report(results: &[ScenarioResult]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<13} {:<36} {:>10} {:<17} {:>8} {:>7}",
        "scenario", "metric", "value", "unit", "target", "verdict"
    );
    for m in metrics(results) {
        let value = m
            .value
            .map_or_else(|| "n/a".to_owned(), |v| format!("{v:.2}"));
        let target = m
            .target
            .map_or_else(|| "-".to_owned(), |t| format!("<= {t}"));
        let _ = writeln!(
            out,
            "{:<13} {:<36} {:>10} {:<17} {:>8} {:>7}",
            m.scenario,
            m.name,
            value,
            m.unit,
            target,
            m.verdict()
        );
    }
    let _ = write!(out, "\n{:<13}", "app MB PSS");
    for c in CATEGORIES {
        let _ = write!(out, " {c:>11}");
    }
    out.push('\n');
    for r in results {
        let _ = write!(out, "{:<13}", r.label);
        for (i, _) in CATEGORIES.iter().enumerate() {
            let kb: Vec<u64> = r
                .runs
                .iter()
                .filter_map(|run| run.categories.get(i).map(|c| c.1))
                .collect();
            let _ = write!(out, " {:>11}", mb(super::median(&kb)));
        }
        out.push('\n');
    }
    out
}
