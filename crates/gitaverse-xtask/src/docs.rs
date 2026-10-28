//! `check-docs`: the Markdown checks of the repository, which replace the Prettier and
//! `format:check` scripts of the retired TypeScript tooling (Prettier ignored `docs/`,
//! `README.md` and `CHANGELOG.md`, so it never formatted the documentation; nothing replaces
//! it as a formatter).
//!
//! - Every relative link of every Markdown file (`[text](path)`, `![alt](path)` and reference
//!   definitions `[id]: path`) points at a file or directory that exists. URLs with a scheme
//!   (`https:`, `mailto:`) and links inside code spans and fenced code blocks are not checked.
//! - The fragment of a link to a Markdown file (`file.md#section`, or `#section` for the same
//!   file) names one of its headings, by GitHub's anchor rule ([`anchor_of`]).
//! - `docs/` holds only Markdown files.
//!
//! Markdown files are searched from the repository root, skipping `target/`, `.git/`, `.cache/`
//! and other hidden directories except `.github/`.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use gitaverse_kernel::Result;
use regex::Regex;

use crate::{Args, io_error};

/// One problem found by the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The file, relative to the repository root, with `/` separators.
    pub file: String,
    /// The 1-based line, or 0 for a finding about the whole file.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

/// The result of the check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Markdown files read.
    pub files: usize,
    /// Relative links checked.
    pub links: usize,
    /// Heading anchors (`#fragment`) checked.
    pub anchors: usize,
    /// Broken links and anchors, and non-Markdown files under `docs/`.
    pub findings: Vec<Finding>,
}

static INLINE_LINK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)"#).ok());
static REFERENCE_DEFINITION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s{0,3}\[[^\]]+\]:\s*<?(\S+?)>?(?:\s|$)").ok());
static SCHEME: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*:").ok());

/// The lines of a Markdown text outside fenced code blocks, with their 1-based numbers.
fn prose_lines(text: &str) -> Vec<(usize, &str)> {
    let mut lines = Vec::new();
    let mut fence: Option<String> = None;
    for (index, line) in text.lines().enumerate() {
        let marker: String = line
            .trim_start()
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .collect();
        let first = marker.chars().next();
        if marker.len() >= 3 && marker.chars().all(|c| Some(c) == first) {
            match &fence {
                Some(open) if marker.starts_with(open.as_str()) => fence = None,
                Some(_) => {}
                None => fence = Some(marker),
            }
            continue;
        }
        if fence.is_none() {
            lines.push((index + 1, line));
        }
    }
    lines
}

/// The link targets of a Markdown text with their 1-based lines, outside fenced code blocks
/// and code spans.
pub fn link_targets(text: &str) -> Vec<(usize, String)> {
    let (Some(inline), Some(reference)) = (INLINE_LINK.as_ref(), REFERENCE_DEFINITION.as_ref())
    else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for (number, line) in prose_lines(text) {
        let prose = without_code_spans(line);
        for caps in inline.captures_iter(&prose) {
            targets.push((number, caps[1].to_owned()));
        }
        if let Some(caps) = reference.captures(&prose) {
            targets.push((number, caps[1].to_owned()));
        }
    }
    targets
}

/// The anchor GitHub gives a heading: lower case, every character that is not a letter, a
/// digit, `-`, `_` or a space removed, spaces turned into `-` (`15.8 Build environment` →
/// `158-build-environment`).
pub fn anchor_of(heading: &str) -> String {
    heading
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' '))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// The anchors of the ATX headings (`# ...` to `###### ...`) of a Markdown text, outside fenced
/// code blocks; a repeated anchor gets `-1`, `-2`, ... as on GitHub.
pub fn heading_anchors(text: &str) -> HashSet<String> {
    let mut anchors = HashSet::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for (_, line) in prose_lines(text) {
        let hashes = line.chars().take_while(|c| *c == '#').count();
        let Some(rest) = line.get(hashes..) else {
            continue;
        };
        if !(1..=6).contains(&hashes) || !rest.starts_with([' ', '\t']) {
            continue;
        }
        let title = rest.trim().trim_end_matches('#').trim_end();
        let anchor = anchor_of(title);
        let count = seen.entry(anchor.clone()).or_insert(0);
        if *count == 0 {
            anchors.insert(anchor);
        } else {
            anchors.insert(format!("{anchor}-{count}"));
        }
        *count += 1;
    }
    anchors
}

/// `line` with every code span (`` `x` ``, ``` ``x`` ```) blanked out.
fn without_code_spans(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        out.push_str(&rest[..start]);
        let run = rest[start..].chars().take_while(|c| *c == '`').count();
        let delimiter = &rest[start..start + run];
        let after = &rest[start + run..];
        let Some(end) = after.find(delimiter) else {
            out.push_str(&rest[start..]);
            return out;
        };
        out.push(' ');
        rest = &after[end + run..];
    }
    out.push_str(rest);
    out
}

/// A relative link target split into its path and its fragment, both percent-decoded; the path
/// is empty for a link into the same file (`#section`). `None` for URLs and empty targets.
pub fn split_target(target: &str) -> Option<(String, Option<String>)> {
    if SCHEME.as_ref().is_some_and(|re| re.is_match(target)) {
        return None;
    }
    let (before, fragment) = match target.split_once('#') {
        Some((before, fragment)) => (before, Some(percent_decode(fragment))),
        None => (target, None),
    };
    let path = before.split('?').next().unwrap_or_default();
    if path.is_empty() && fragment.as_deref().is_none_or(str::is_empty) {
        return None;
    }
    Some((percent_decode(path), fragment.filter(|f| !f.is_empty())))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Joins `relative` to `base` and removes `.` and `..` components without touching the file
/// system (so a link through a missing directory is reported, not resolved through symlinks).
fn resolve(base: &Path, relative: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for component in base.join(relative).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn skipped_dir(name: &str) -> bool {
    matches!(name, "target" | "node_modules") || (name.starts_with('.') && name != ".github")
}

/// Every file under `dir`, skipping build output and hidden directories, sorted.
fn files_under(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| io_error(&e, &format!("list {}", dir.display())))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| io_error(&e, &format!("list {}", dir.display())))?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path.is_dir() {
            if !skipped_dir(&name) {
                files_under(&path, out)?;
            }
        } else {
            out.push(path);
        }
    }
    Ok(())
}

fn relative_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "md")
}

/// Checks the Markdown files of the repository at `root`.
///
/// # Errors
///
/// `Io` when a directory cannot be listed or a Markdown file cannot be read.
pub fn check(root: &Path) -> Result<Report> {
    let mut files = Vec::new();
    files_under(root, &mut files)?;
    let mut report = Report::default();
    let mut anchors: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    for path in &files {
        let name = relative_name(root, path);
        if name.starts_with("docs/") && !is_markdown(path) {
            report.findings.push(Finding {
                file: name.clone(),
                line: 0,
                message: "docs/ holds only Markdown (.md) files".to_owned(),
            });
        }
        if !is_markdown(path) {
            continue;
        }
        report.files += 1;
        let text = crate::read_text(path)?;
        let dir = path.parent().unwrap_or(root);
        for (line, target) in link_targets(&text) {
            let Some((link, fragment)) = split_target(&target) else {
                continue;
            };
            let resolved = if link.is_empty() {
                path.clone()
            } else {
                report.links += 1;
                match link.strip_prefix('/') {
                    Some(from_root) => resolve(root, from_root),
                    None => resolve(dir, &link),
                }
            };
            if !resolved.exists() {
                report.findings.push(Finding {
                    file: name.clone(),
                    line,
                    message: format!("broken relative link `{target}`"),
                });
                continue;
            }
            let Some(fragment) = fragment else {
                continue;
            };
            if !is_markdown(&resolved) || !resolved.is_file() {
                continue;
            }
            report.anchors += 1;
            if !anchors.contains_key(&resolved) {
                let target_text = crate::read_text(&resolved)?;
                anchors.insert(resolved.clone(), heading_anchors(&target_text));
            }
            let known = anchors
                .get(&resolved)
                .is_some_and(|set| set.contains(&fragment.to_lowercase()));
            if !known {
                report.findings.push(Finding {
                    file: name.clone(),
                    line,
                    message: format!("no heading for the anchor of `{target}`"),
                });
            }
        }
    }
    Ok(report)
}

/// `cargo xtask check-docs`: prints the summary and one line per finding; exit 1 on findings.
///
/// # Errors
///
/// Usage errors, and the I/O errors of [`check`].
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    args.finish()?;
    let report = check(root)?;
    write_report(&report, out).map_err(|e| io_error(&e, "write the report"))?;
    Ok(u8::from(!report.findings.is_empty()))
}

fn write_report(report: &Report, out: &mut dyn Write) -> std::io::Result<()> {
    writeln!(
        out,
        "check-docs: {} Markdown files, {} relative links, {} anchors, {} problems",
        report.files,
        report.links,
        report.anchors,
        report.findings.len()
    )?;
    for f in &report.findings {
        if f.line == 0 {
            writeln!(out, "  {}: {}", f.file, f.message)?;
        } else {
            writeln!(out, "  {}:{}: {}", f.file, f.line, f.message)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
