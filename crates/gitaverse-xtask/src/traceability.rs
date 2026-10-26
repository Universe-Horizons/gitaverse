//! Feature traceability check (port of `packages/tooling/src/traceability.ts` and
//! `scripts/check-traceability.ts`): every feature in `docs/documentation/features.md` targeted
//! at a version up to `max_version` must have an owner row in section 7 of
//! `docs/management/implementation-plan.md`.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::sync::LazyLock;

use gitaverse_kernel::Result;
use regex::Regex;

use crate::markdown::{cells, is_separator};
use crate::{Args, io_error, read_text, usage_error};

/// A feature row from the catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueFeature {
    /// `F-001`.
    pub id: String,
    /// The `Target version` cell (`0.1.0`, `post-1.0`, ...).
    pub target: String,
}

/// A row of the traceability table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceabilityRow {
    /// The feature ids of the row, ranges expanded.
    pub ids: Vec<String>,
    /// The `Owner module(s)` cell.
    pub owners: String,
}

/// Result of comparing the catalogue with the traceability table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceabilityReport {
    /// Features targeted at `<= max_version`.
    pub checked: usize,
    /// In-scope features without an owner row, in catalogue order.
    pub missing: Vec<CatalogueFeature>,
    /// Owned ids that the catalogue does not list, sorted.
    pub unknown: Vec<String>,
}

fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

// `[0-9]` instead of `\d`: JavaScript's `\d` is ASCII only, Rust's is Unicode.
static FEATURE_ID: LazyLock<Option<Regex>> = LazyLock::new(|| regex("^F-[0-9]{3}$"));
static ID_OR_RANGE: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"F-([0-9]{3})\s*(?:–|—|-|\.\.)\s*F-([0-9]{3})|F-([0-9]{3})"));
static HEADING_2: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"^##\s"));
static TRACEABILITY_HEADING: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)^##\s+[0-9]*\.?\s*Traceability"));
static VERSION: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"^([0-9]+)\.([0-9]+)(?:\.[0-9]+)?$"));

fn matches(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|re| re.is_match(text))
}

/// Where the catalogue parser is: waiting for a table header, inside a table with the wanted
/// columns, or inside an unrelated table.
#[derive(Clone, Copy)]
enum TableState {
    Header,
    Columns { id: usize, target: usize },
    Unrelated,
}

/// Parses every Markdown table of the feature catalogue that has `ID` and `Target version`
/// columns.
pub fn parse_feature_catalogue(markdown: &str) -> Vec<CatalogueFeature> {
    let mut features = Vec::new();
    let mut state = TableState::Header;
    for line in markdown.lines() {
        let row = cells(line);
        if row.is_empty() {
            state = TableState::Header;
            continue;
        }
        if is_separator(&row) {
            continue;
        }
        match state {
            TableState::Header => {
                let id = row.iter().position(|c| c.to_lowercase() == "id");
                let target = row
                    .iter()
                    .position(|c| c.to_lowercase().starts_with("target"));
                state = match (id, target) {
                    (Some(id), Some(target)) => TableState::Columns { id, target },
                    _ => TableState::Unrelated,
                };
            }
            TableState::Unrelated => {}
            TableState::Columns { id, target } => {
                if let (Some(id), Some(target)) = (row.get(id), row.get(target))
                    && matches(&FEATURE_ID, id)
                {
                    features.push(CatalogueFeature {
                        id: id.clone(),
                        target: target.clone(),
                    });
                }
            }
        }
    }
    features
}

/// The feature ids of a cell: single ids and ranges (`F-010–F-012`, `F-020..F-021`).
fn expand_ids(cell: &str) -> Vec<String> {
    let Some(re) = ID_OR_RANGE.as_ref() else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for m in re.captures_iter(cell) {
        let number = |i: usize| m.get(i).and_then(|g| g.as_str().parse::<u32>().ok());
        if let (Some(from), Some(to)) = (number(1), number(2)) {
            ids.extend((from..=to).map(|n| format!("F-{n:03}")));
        } else if let Some(single) = m.get(3) {
            ids.push(format!("F-{}", single.as_str()));
        }
    }
    ids
}

/// Parses the table under the `## 7. Traceability` heading of the implementation plan.
pub fn parse_traceability_table(markdown: &str) -> Vec<TraceabilityRow> {
    let mut rows = Vec::new();
    let mut in_section = false;
    for line in markdown.lines() {
        if matches(&HEADING_2, line) {
            in_section = matches(&TRACEABILITY_HEADING, line);
            continue;
        }
        if !in_section {
            continue;
        }
        let row = cells(line);
        if row.len() < 3 || is_separator(&row) {
            continue;
        }
        let ids = expand_ids(row.first().map_or("", String::as_str));
        if ids.is_empty() {
            continue;
        }
        rows.push(TraceabilityRow {
            ids,
            owners: row.get(2).cloned().unwrap_or_default(),
        });
    }
    rows
}

/// Parses `0.1.0`, `0.6`, `1.0.0` into a comparable number; anything else (e.g. `post-1.0`) is
/// `None`.
pub fn version_value(target: &str) -> Option<u64> {
    let caps = VERSION.as_ref()?.captures(target.trim())?;
    let major: u64 = caps.get(1)?.as_str().parse().ok()?;
    let minor: u64 = caps.get(2)?.as_str().parse().ok()?;
    major.checked_mul(1000)?.checked_add(minor)
}

/// The default `max_version` of [`check_traceability`].
pub const DEFAULT_MAX_VERSION: &str = "0.6";

/// Compares the catalogue with the table; features targeted at `<= max_version` need an owner
/// row.
pub fn check_traceability(
    catalogue: &[CatalogueFeature],
    table: &[TraceabilityRow],
    max_version: &str,
) -> TraceabilityReport {
    let limit = version_value(max_version).unwrap_or(0);
    let mut owned = BTreeSet::new();
    for row in table {
        let owner: String = row
            .owners
            .chars()
            .filter(|c| !matches!(c, '—' | '–' | '-'))
            .collect();
        if owner.trim().is_empty() {
            continue;
        }
        owned.extend(row.ids.iter().cloned());
    }
    let in_scope: Vec<&CatalogueFeature> = catalogue
        .iter()
        .filter(|f| version_value(&f.target).is_some_and(|v| v <= limit))
        .collect();
    let known: BTreeSet<&str> = catalogue.iter().map(|f| f.id.as_str()).collect();
    TraceabilityReport {
        checked: in_scope.len(),
        missing: in_scope
            .into_iter()
            .filter(|f| !owned.contains(&f.id))
            .cloned()
            .collect(),
        unknown: owned
            .into_iter()
            .filter(|id| !known.contains(id.as_str()))
            .collect(),
    }
}

/// `check-traceability [--strict] [--max-version 0.6]`: prints the gaps. Lenient by default
/// (exit 0); `--strict` exits 1 on gaps.
///
/// # Errors
///
/// `InvalidArgument` for unknown options, `Io` when a document cannot be read or the report
/// cannot be written.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let strict = args.flag("--strict");
    // As in TypeScript, `--max-version` without a value falls back to the default.
    let max_version = args
        .option_or_bare("--max-version")?
        .unwrap_or_else(|| DEFAULT_MAX_VERSION.to_owned());
    args.finish()?;
    if version_value(&max_version).is_none() {
        return Err(usage_error(&format!(
            "--max-version {max_version:?} is not a version such as 0.6 or 1.0.0"
        )));
    }
    let catalogue =
        parse_feature_catalogue(&read_text(&root.join("docs/documentation/features.md"))?);
    let table = parse_traceability_table(&read_text(
        &root.join("docs/management/implementation-plan.md"),
    )?);
    let report = check_traceability(&catalogue, &table, &max_version);
    write_report(&report, &max_version, out).map_err(|e| io_error(&e, "write the report"))?;
    Ok(u8::from(strict && !report.missing.is_empty()))
}

fn write_report(
    report: &TraceabilityReport,
    max_version: &str,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    writeln!(
        out,
        "traceability: {} features targeted at <= {max_version}, {} without an owner row",
        report.checked,
        report.missing.len()
    )?;
    for f in &report.missing {
        writeln!(out, "  missing owner: {} (target {})", f.id, f.target)?;
    }
    if !report.unknown.is_empty() {
        writeln!(
            out,
            "  note: owner rows for ids not in the catalogue: {}",
            report.unknown.join(", ")
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
