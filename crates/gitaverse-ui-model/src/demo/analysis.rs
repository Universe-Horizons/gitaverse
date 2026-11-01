//! A hand-written analysis of the demo's changes (Rust addition, ADR-0007): boards B, C and D
//! offline, with no key and no bridge.
//!
//! The evidence is built from the demo diffs ([`diff_for`]), so every id a claim cites exists
//! and every hunk range matches what the diff view shows; the texts follow the shape of those
//! diffs (a ranking function that gains a limit, a threshold that changes, a test file, a
//! removed legacy opener). It always includes one approximate link, one candidate dashed node,
//! one hunk the tour leaves out and, when a file is deleted, one removed public symbol.

use std::collections::BTreeSet;
use std::sync::Arc;

use super::{diff_for, hash, layer_map};
use crate::analysis::{
    AiRisk, Analysis, AnalysisPlan, AnalysisTarget, Catalogue, Chain, ChainStep, Chapter,
    ChapterKind, Claim, Confidence, ConsentAsk, ConsentReason, Cuts, DependentClaim, Dropped,
    Effort, Enabled, Entry, ExcludeReason, ExcludedFile, ImpactMap, KeyBackend, KeySource,
    KeyStatus, Ledger, LineRange, ModelInfo, PlannedFile, ReadMode, RemovedPublic, Signals, Tour,
    TourStep, Usage, Verdict,
};
use crate::types::{FileChange, FileStatus, LineKind};

/// The unchanged file of the demo's candidate dashed node.
pub const DEMO_CANDIDATE_PATH: &str = "src/palette/PaletteList.tsx";

fn a(s: &str) -> Arc<str> {
    Arc::from(s)
}

fn claim_id(board: &str, title: &str) -> Arc<str> {
    Arc::from(format!("{:08x}{:08x}", hash(board), hash(title)).as_str())
}

/// The function name the demo diff gives `path` (its `export function {name}` line).
fn fn_name(path: &str) -> String {
    diff_for(path, FileStatus::Modified)
        .first()
        .and_then(|h| h.h.rsplit("export function ").next().map(str::to_owned))
        .filter(|n| !n.starts_with("@@"))
        .unwrap_or_else(|| "run".to_owned())
}

/// The old and new ranges of a demo hunk, from its lines.
fn ranges(lines: &[crate::types::DiffLine]) -> (LineRange, LineRange) {
    let span = |nums: Vec<u32>| match (nums.iter().min(), nums.iter().max()) {
        (Some(&lo), Some(&hi)) => LineRange::new(lo, hi - lo + 1),
        _ => LineRange::new(0, 0),
    };
    (
        span(lines.iter().filter_map(|l| l.old).collect()),
        span(lines.iter().filter_map(|l| l.new).collect()),
    )
}

struct FileIds {
    file: Arc<str>,
    path: Arc<str>,
    status: FileStatus,
    hunks: Vec<Arc<str>>,
    /// The main symbol (the ranking function, the test, the removed opener).
    main: Option<Arc<str>>,
    /// `DEFAULTS` of a modified file.
    defaults: Option<Arc<str>>,
}

/// The demo analysis of `files` (a demo commit's files, or one side of the demo working copy)
/// made for `target`; `None` when there are no files.
pub fn analysis_for(files: &[FileChange], target: AnalysisTarget) -> Option<Analysis> {
    if files.is_empty() {
        return None;
    }
    let layers = layer_map();
    let mut files: Vec<&FileChange> = files.iter().collect();
    files.sort_by(|x, y| x.p.cmp(&y.p));
    files.dedup_by(|x, y| x.p == y.p);

    let mut entries = Vec::new();
    let mut ids: Vec<FileIds> = Vec::new();
    let (mut h_n, mut s_n) = (0, 0);
    for (fi, f) in files.iter().enumerate() {
        let file: Arc<str> = Arc::from(format!("F{}", fi + 1).as_str());
        let path = a(&f.p);
        let hunks = diff_for(&f.p, f.s);
        let (add, del) = hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .fold((0, 0), |(ad, de), l| match l.kind {
                LineKind::Add => (ad + 1, de),
                LineKind::Del => (ad, de + 1),
                LineKind::Context => (ad, de),
            });
        entries.push(Entry::File {
            id: Arc::clone(&file),
            path: Arc::clone(&path),
            status: f.s,
            layer: a(layers.layer_of(&f.p)),
            add,
            del,
        });
        let mut hunk_ids = Vec::new();
        let mut hunk_ranges = Vec::new();
        for (index, h) in hunks.iter().enumerate() {
            h_n += 1;
            let id: Arc<str> = Arc::from(format!("H{h_n}").as_str());
            let (old, new) = ranges(&h.lines);
            entries.push(Entry::Hunk {
                id: Arc::clone(&id),
                file: Arc::clone(&file),
                path: Arc::clone(&path),
                index: u32::try_from(index).unwrap_or(0),
                old,
                new,
                pure_deletion: h.lines.iter().all(|l| l.kind == LineKind::Del),
            });
            hunk_ids.push(id);
            hunk_ranges.push((old, new));
        }
        let mut symbol = |name: &str,
                          kind: &str,
                          change: &str,
                          public: bool,
                          old: Option<LineRange>,
                          new: Option<LineRange>,
                          confidence: Confidence| {
            s_n += 1;
            let id: Arc<str> = Arc::from(format!("S{s_n}").as_str());
            entries.push(Entry::Symbol {
                id: Arc::clone(&id),
                file: Arc::clone(&file),
                path: Arc::clone(&path),
                name: a(name),
                kind: a(kind),
                change: a(change),
                public,
                old,
                new,
                confidence,
            });
            id
        };
        let (main, defaults) = match f.s {
            FileStatus::Added => (
                Some(symbol(
                    "rank tests",
                    "fn",
                    "added",
                    false,
                    None,
                    Some(LineRange::new(1, 7)),
                    Confidence::Exact,
                )),
                None,
            ),
            FileStatus::Deleted => (
                Some(symbol(
                    "openOldPalette",
                    "fn",
                    "removed",
                    true,
                    Some(LineRange::new(2, 4)),
                    None,
                    Confidence::Exact,
                )),
                None,
            ),
            _ => {
                let name = fn_name(&f.p);
                let main = symbol(
                    &name,
                    "fn",
                    "modified",
                    true,
                    Some(LineRange::new(14, 4)),
                    Some(LineRange::new(14, 6)),
                    Confidence::Exact,
                );
                // The first modified file's constant is scanned, not parsed: the demo's
                // approximate evidence.
                let first = !ids.iter().any(|i| i.defaults.is_some());
                let defaults = symbol(
                    "DEFAULTS",
                    "const",
                    "modified",
                    true,
                    Some(LineRange::new(41, 3)),
                    Some(LineRange::new(43, 4)),
                    if first {
                        Confidence::Heuristic
                    } else {
                        Confidence::Exact
                    },
                );
                (Some(main), Some(defaults))
            }
        };
        ids.push(FileIds {
            file,
            path,
            status: f.s,
            hunks: hunk_ids,
            main,
            defaults,
        });
    }

    // Links.
    let mut e_n = 0;
    let mut link = |entries: &mut Vec<Entry>,
                    from: &Arc<str>,
                    to: &Arc<str>,
                    kind: &str,
                    path: &Arc<str>,
                    line: u32,
                    confidence: Confidence| {
        e_n += 1;
        let id: Arc<str> = Arc::from(format!("E{e_n}").as_str());
        entries.push(Entry::Link {
            id: Arc::clone(&id),
            from: Arc::clone(from),
            to: Arc::clone(to),
            kind: a(kind),
            path: Arc::clone(path),
            line,
            confidence,
        });
        id
    };
    let modified: Vec<&FileIds> = ids.iter().filter(|i| i.defaults.is_some()).collect();
    let mut uses = Vec::new();
    for (k, m) in modified.iter().enumerate() {
        let (Some(main), Some(defaults)) = (&m.main, &m.defaults) else {
            continue;
        };
        let confidence = if k == 0 {
            Confidence::Heuristic
        } else {
            Confidence::Exact
        };
        uses.push(link(
            &mut entries,
            main,
            defaults,
            "uses",
            &m.path,
            16,
            confidence,
        ));
    }
    let first_main = modified.first().and_then(|m| m.main.clone());
    let test = ids.iter().find(|i| i.status == FileStatus::Added);
    let tests_link = match (test, &first_main) {
        (Some(t), Some(target)) => t.main.as_ref().map(|from| {
            link(
                &mut entries,
                from,
                target,
                "tests",
                &t.path,
                6,
                Confidence::Exact,
            )
        }),
        _ => None,
    };
    let calls_link = match (modified.get(1), &first_main) {
        (Some(m), Some(target)) => m.main.as_ref().map(|from| {
            link(
                &mut entries,
                from,
                target,
                "calls",
                &m.path,
                17,
                Confidence::Exact,
            )
        }),
        _ => None,
    };

    // The candidate dashed node.
    let mut dependents = Vec::new();
    if let Some(symbol) = &first_main
        && !files.iter().any(|f| f.p == DEMO_CANDIDATE_PATH)
    {
        let name = modified
            .first()
            .map_or_else(String::new, |m| fn_name(&m.path));
        entries.push(Entry::Dependent {
            id: a("D1"),
            symbol: Arc::clone(symbol),
            path: a(DEMO_CANDIDATE_PATH),
            line: 88,
            label: a(&format!("{name}(results, query) in PaletteList")),
            strength: a("qualified"),
        });
        dependents.push(DependentClaim {
            claim_id: claim_id("impact", "D1"),
            id: a("D1"),
            why: a(&format!(
                "PaletteList calls {name} without a limit, so it now shows at most 50 rows."
            )),
            evidence: vec![a("D1"), Arc::clone(symbol)],
        });
    }

    // Chains of effect.
    let mut chains = Vec::new();
    let first_uses = uses.first().cloned();
    let chain_head = tests_link.clone().or_else(|| calls_link.clone());
    if let (Some(head), Some(tail)) = (chain_head, first_uses) {
        let by_test = tests_link.is_some();
        chains.push(Chain {
            claim_id: claim_id("chain", "ranking"),
            title: a("The new ranking reaches the defaults"),
            steps: vec![
                ChainStep {
                    text: a(if by_test {
                        "The new test calls the ranking function with a short query."
                    } else {
                        "A second ranking function now delegates to the first."
                    }),
                    evidence: vec![head],
                },
                ChainStep {
                    text: a("The ranking reads DEFAULTS, whose threshold rose to 0.35."),
                    evidence: vec![tail],
                },
            ],
        });
    }

    // Ledger.
    let mut ledger = Ledger::default();
    if let Some(t) = test
        && let Some(s) = &t.main
    {
        ledger.gained.push(Claim {
            claim_id: claim_id("gained", "tests"),
            title: a("Tests for word-start ranking"),
            detail: a("A new test checks that a two-letter query prefers word starts."),
            extra: a(""),
            evidence: vec![Arc::clone(s), Arc::clone(&t.file)],
        });
    }
    let deleted = ids.iter().find(|i| i.status == FileStatus::Deleted);
    if let Some(d) = deleted
        && let Some(s) = &d.main
    {
        ledger.lost.push(Claim {
            claim_id: claim_id("lost", "openOldPalette"),
            title: a("The old palette opener"),
            detail: a("openOldPalette and its CSS class toggle are gone."),
            extra: a("the Palette component"),
            evidence: vec![Arc::clone(s)],
        });
        ledger.removed_public.push(RemovedPublic {
            symbol: Arc::clone(s),
            name: a("openOldPalette"),
            path: Arc::clone(&d.path),
            mentioned: true,
        });
    }
    for m in modified.iter().take(3) {
        let Some(s) = &m.main else { continue };
        let name = fn_name(&m.path);
        ledger.changed.push(Claim {
            claim_id: claim_id("changed", &m.path),
            title: a(&format!("{name} ranks by score")),
            detail: a("Items whose label contains the query, in list order."),
            extra: a("Items scored against the query, best first, at most 50."),
            evidence: vec![Arc::clone(s)],
        });
    }
    if let Some(m) = modified.first()
        && let Some(h) = m.hunks.get(1)
    {
        ledger.needs_review.push(Claim {
            claim_id: claim_id("review", "threshold"),
            title: a("Matching threshold raised to 0.35"),
            detail: a("Fewer results may match; check the palette's empty state."),
            extra: a(""),
            evidence: vec![Arc::clone(h)],
        });
    }

    // Tour: the ranking hunks, then the tests skimmed; the last file's DEFAULTS hunk is left out
    // (the automatic "Not covered" chapter lists it).
    let mut chapters = Vec::new();
    let core_steps: Vec<TourStep> = modified
        .iter()
        .filter_map(|m| {
            let h = m.hunks.first()?;
            Some(TourStep {
                hunk: Arc::clone(h),
                line_start: 14,
                line_end: 18,
                note: a(&format!(
                    "{} gains a limit and now scores items before filtering.",
                    fn_name(&m.path)
                )),
                question: a("Is 50 the right default for every caller?"),
                evidence: vec![Arc::clone(h)],
            })
        })
        .chain(modified.first().and_then(|m| {
            let h = m.hunks.get(1)?;
            Some(TourStep {
                hunk: Arc::clone(h),
                line_start: 44,
                line_end: 45,
                note: a("The threshold rises and recent items get a boost."),
                question: a("Does anything rely on the old 0.2 threshold?"),
                evidence: vec![Arc::clone(h)],
            })
        }))
        .collect();
    if !core_steps.is_empty() {
        chapters.push(Chapter {
            kind: ChapterKind::Core,
            title: a("Core: ranking"),
            mode: ReadMode::Read,
            steps: core_steps,
        });
    }
    if let Some(t) = test
        && let Some(h) = t.hunks.first()
    {
        chapters.push(Chapter {
            kind: ChapterKind::Tests,
            title: a("Tests"),
            mode: ReadMode::Skim,
            steps: vec![TourStep {
                hunk: Arc::clone(h),
                line_start: 4,
                line_end: 7,
                note: a("One case: a two-letter query."),
                question: a("Should a case cover the new limit?"),
                evidence: vec![Arc::clone(h)],
            }],
        });
    }
    if let Some(d) = deleted
        && let Some(h) = d.hunks.first()
    {
        chapters.push(Chapter {
            kind: ChapterKind::Other,
            title: a("Removed code"),
            mode: ReadMode::Read,
            steps: vec![TourStep {
                hunk: Arc::clone(h),
                line_start: 1,
                line_end: 6,
                note: a("The legacy opener is deleted with its file."),
                question: a("Is any caller of openOldPalette left?"),
                evidence: vec![Arc::clone(h)],
            }],
        });
    }
    let cited: BTreeSet<&Arc<str>> = chapters
        .iter()
        .flat_map(|c| c.steps.iter().map(|s| &s.hunk))
        .collect();
    let uncovered: Vec<Arc<str>> = ids
        .iter()
        .flat_map(|i| i.hunks.iter())
        .filter(|h| !cited.contains(h))
        .cloned()
        .collect();

    let catalogue = Catalogue::new(entries);
    let (symbols, approximate) = catalogue
        .entries()
        .iter()
        .fold((0_u32, 0_u32), |(n, ap), e| match e {
            Entry::Symbol { confidence, .. } | Entry::Link { confidence, .. } => {
                (n + 1, ap + u32::from(confidence.approximate()))
            }
            _ => (n, ap),
        });
    let signals = Signals {
        removed_public: u32::try_from(ledger.removed_public.len()).unwrap_or(0),
        uncovered_hunks: u32::try_from(uncovered.len()).unwrap_or(0),
        approximate_permille: (approximate * 1000).checked_div(symbols).unwrap_or(0),
        candidates: u32::try_from(dependents.len()).unwrap_or(0),
    };
    let verdict_evidence = first_main
        .clone()
        .or_else(|| ids.first().map(|i| Arc::clone(&i.file)))
        .into_iter()
        .collect();
    let key = format!("{:016x}", u64::from(hash(&target.key())) << 8);
    Some(Analysis {
        target,
        result_key: Arc::from(key.as_str()),
        model: ModelInfo {
            requested: a(crate::analysis::DEFAULT_MODEL),
            served: a(crate::analysis::DEFAULT_MODEL),
            fallback_used: false,
            effort: Effort::Medium,
        },
        verdict: Verdict {
            summary: a(
                "The palette's ranking now scores and limits results and matches less loosely. \
                 The change is small and tested in one case; the raised threshold and the new \
                 limit are the parts a reviewer should check against callers.",
            ),
            ai_risk: AiRisk::Medium,
            evidence: verdict_evidence,
            signals,
        },
        impact: ImpactMap { dependents, chains },
        ledger,
        tour: Tour {
            chapters,
            uncovered,
        },
        dropped: Dropped {
            ledger: 1,
            ..Dropped::default()
        },
        truncated_text: 0,
        usage: Usage {
            input: 6_120,
            output: 3_480,
            cache_creation: 0,
            cache_read: 2_150,
        },
        exact_input_tokens: Some(8_270),
        cost_usd: Some(0.094),
        created_at_ms: 0,
        cuts: Cuts {
            parsed: u32::try_from(ids.len()).unwrap_or(0),
            ..Cuts::default()
        },
        catalogue,
    })
}

/// A plan like the one the core prepares for `files`, for the consent dialog's screens (the
/// demo itself never asks: its analysis is offline). Consent is asked for the first time; a
/// lock file is left out (overridable) and an `.env` file is never sent.
pub fn plan_for(files: &[FileChange], target: AnalysisTarget) -> AnalysisPlan {
    let layers = layer_map();
    let included: Vec<PlannedFile> = files
        .iter()
        .map(|f| {
            let bytes: u64 = diff_for(&f.p, f.s)
                .iter()
                .flat_map(|h| h.lines.iter())
                .map(|l| l.text.len() as u64 + 2)
                .sum();
            PlannedFile {
                path: a(&f.p),
                bytes,
                est_tokens: bytes.div_ceil(4),
                layer: a(layers.layer_of(&f.p)),
            }
        })
        .collect();
    let bytes = included.iter().map(|f| f.bytes).sum::<u64>() + 7_600;
    let est_input_tokens = bytes * 2 / 7;
    AnalysisPlan {
        plan_id: a("d3m0"),
        target,
        included,
        excluded: vec![
            ExcludedFile {
                path: a("package-lock.json"),
                reason: ExcludeReason::Generated,
                rule: None,
                line: None,
                overridable: true,
            },
            ExcludedFile {
                path: a(".env.local"),
                reason: ExcludeReason::SecretPath,
                rule: Some(a("secret-path")),
                line: None,
                overridable: false,
            },
        ],
        bytes,
        est_input_tokens,
        est_output_tokens: (3_000, 16_000),
        est_cost_usd: Some((0.07, 0.33)),
        model: a(crate::analysis::DEFAULT_MODEL),
        effort: Effort::Medium,
        max_tokens: 16_000,
        consent: ConsentAsk {
            reasons: vec![ConsentReason::First],
            new_paths: 0,
        },
        enabled: Enabled::On,
        key: KeyStatus {
            source: KeySource::Demo,
            backend: KeyBackend::Unavailable(a("demo")),
        },
        cached: false,
        cuts: Cuts::default(),
    }
}
