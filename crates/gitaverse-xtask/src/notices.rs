//! `notices`: the licence files every package ships next to the binaries, regenerated from
//! `Cargo.lock` (third-party-licences.md, "Regenerating the notices").
//!
//! - `THIRD-PARTY-LICENSES.txt`: every crate compiled into the shipped programs ([`BINARIES`]:
//!   `gitaverse` and `gitaverse-core`) for every target that `about.toml` lists, grouped by
//!   licence text, with the crates that use each text. cargo-about [`ABOUT_VERSION`] lists the
//!   crates of each program (`--format json`); this task merges the lists into one file, laid
//!   out as cargo-about's own text output is. A crate under the Mozilla Public License also gets
//!   a line saying where its source code is published, which MPL-2.0 section 3.2 asks for.
//! - `LICENSE-MIT` and `LICENSE-APACHE`: copies of the repository's own licence files, so every
//!   package carries Gitaverse's licence next to the third-party ones.
//!
//! cargo-about runs offline (`--frozen`, after `cargo fetch --locked`), so the output depends
//! only on `Cargo.lock` and the files the crates ship. `--check` regenerates in memory and fails
//! when a committed file differs: the command for a CI job.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::process::Command;

use gitaverse_kernel::{AppError, ErrorCode, Result};
use serde_json::Value;

use crate::{Args, cargo_program, io_error, read_text, xtask_error};

/// The cargo-about release the notices are generated with. Another release may find or group
/// licence texts differently, so the task runs only with this one.
pub const ABOUT_VERSION: &str = "0.9.3";

/// The packages whose programs are shipped, with the program each builds.
pub const BINARIES: [(&str, &str); 2] = [
    ("gitaverse-desktop", "gitaverse"),
    ("gitaverse-cli", "gitaverse-core"),
];

/// cargo-about's configuration (accepted licences and targets), from the repository root.
pub const ABOUT_CONFIG: &str = "crates/gitaverse-desktop/packaging/about/about.toml";

/// The folder every package installs, from the repository root.
pub const LICENCES_DIR: &str = "crates/gitaverse-desktop/packaging/licences";

/// The generated notices, in [`LICENCES_DIR`].
pub const NOTICES_FILE: &str = "THIRD-PARTY-LICENSES.txt";

/// Gitaverse's own licence files, copied from the repository root into [`LICENCES_DIR`].
pub const OWN_LICENCES: [&str; 2] = ["LICENSE-MIT", "LICENSE-APACHE"];

const HEAVY_RULE: &str =
    "================================================================================";
const LIGHT_RULE: &str =
    "--------------------------------------------------------------------------------";

/// A crate that uses a licence text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crate {
    /// cargo's package id, the order of the crates in a section (as in cargo-about).
    pub id: String,
    /// Crate name.
    pub name: String,
    /// Crate version.
    pub version: String,
    /// Where its source code is published: the repository (without a trailing `.git`), else
    /// the homepage.
    pub source: Option<String>,
}

/// One licence text and the crates that use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Licence {
    /// Full name ("Apache License 2.0").
    pub name: String,
    /// SPDX identifier ("Apache-2.0").
    pub id: String,
    /// The text as the crates ship it, copyright lines included.
    pub text: String,
    /// The crates, sorted by package id, each once.
    pub used_by: Vec<Crate>,
}

fn parse_error(text: String) -> AppError {
    xtask_error(ErrorCode::ParseError, "xtask.notices.parse", text)
}

fn str_field<'a>(value: &'a Value, key: &str, what: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| parse_error(format!("cargo-about output: {what} has no string `{key}`")))
}

/// The source location of a crate from its cargo metadata (`repository`, else `homepage`).
pub fn source_of(krate: &Value) -> Option<String> {
    let field = |key: &str| {
        krate
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    field("repository")
        .map(|r| r.strip_suffix(".git").unwrap_or(r).to_owned())
        .or_else(|| field("homepage").map(str::to_owned))
}

/// Merges cargo-about JSON outputs (`--format json`) into one list, ordered as cargo-about
/// orders a single one: one entry per licence name and text (texts differ in their copyright
/// lines), sorted by SPDX identifier, each with its crates sorted by package id and without
/// repeats.
///
/// # Errors
///
/// `ParseError` when an output is not cargo-about's JSON.
pub fn merge(outputs: &[Value]) -> Result<Vec<Licence>> {
    type Users = BTreeMap<String, Crate>;
    let mut texts: BTreeMap<(String, String), (String, Users)> = BTreeMap::new();
    for output in outputs {
        let licences = output
            .get("licenses")
            .and_then(Value::as_array)
            .ok_or_else(|| parse_error("cargo-about output has no `licenses` list".to_owned()))?;
        for licence in licences {
            let name = str_field(licence, "name", "a licence")?;
            let id = str_field(licence, "id", "a licence")?;
            let text = str_field(licence, "text", "a licence")?;
            let users = licence
                .get("used_by")
                .and_then(Value::as_array)
                .ok_or_else(|| parse_error(format!("licence {id} has no `used_by` list")))?;
            let entry = texts
                .entry((name.to_owned(), text.to_owned()))
                .or_insert_with(|| (id.to_owned(), BTreeMap::new()));
            for user in users {
                let krate = user
                    .get("crate")
                    .ok_or_else(|| parse_error(format!("a user of {id} has no `crate`")))?;
                let found = Crate {
                    id: str_field(krate, "id", "a crate")?.to_owned(),
                    name: str_field(krate, "name", "a crate")?.to_owned(),
                    version: str_field(krate, "version", "a crate")?.to_owned(),
                    source: source_of(krate),
                };
                entry.1.insert(found.id.clone(), found);
            }
        }
    }
    let mut merged: Vec<Licence> = texts
        .into_iter()
        .map(|((name, text), (id, users))| Licence {
            name,
            id,
            text,
            used_by: users.into_values().collect(),
        })
        .collect();
    // Stable, so texts of one licence keep their name-and-text order, as in cargo-about.
    merged.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(merged)
}

/// The targets of cargo-about's configuration: the one-line `targets = ["...", ...]` array.
///
/// # Errors
///
/// `ParseError` when the configuration has no such line or the array is empty.
pub fn config_targets(config: &str) -> Result<Vec<String>> {
    let missing = || parse_error(format!("{ABOUT_CONFIG} has no one-line `targets = [...]`"));
    let line = config
        .lines()
        .map(str::trim)
        .find(|l| {
            l.strip_prefix("targets")
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        })
        .ok_or_else(missing)?;
    let list = line
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(inside, _)| inside)
        .ok_or_else(missing)?;
    let targets: Vec<String> = list
        .split(',')
        .map(|t| t.trim().trim_matches('"').to_owned())
        .filter(|t| !t.is_empty())
        .collect();
    if targets.is_empty() {
        return Err(missing());
    }
    Ok(targets)
}

/// The opening paragraph of the notices: what they cover and how they are made.
pub fn header(targets: &[String]) -> String {
    let programs: Vec<&str> = BINARIES.iter().map(|(_, program)| *program).collect();
    let mut text = format!(
        "Third-party licences of the Rust crates compiled into Gitaverse's programs\n\
         ({}) for these targets:\n",
        programs.join(" and ")
    );
    // Writing into a String cannot fail.
    for target in targets {
        let _ = writeln!(text, "  {target}");
    }
    let _ = write!(
        text,
        "A crate that only some of these targets build is listed too; build and dev dependencies\n\
         are not. Where a crate offers a choice (for example \"MIT OR Apache-2.0\"), the licence\n\
         listed is the one Gitaverse uses it under. The crates under the Mozilla Public License\n\
         2.0 also say where their source code is published.\n\
         Generated with cargo-about {ABOUT_VERSION} from Cargo.lock by `cargo xtask notices`; do not\n\
         edit by hand.\n"
    );
    text
}

/// The text of `THIRD-PARTY-LICENSES.txt`: `header`, an overview of the licences by how many
/// crates use them, then every licence text with its crates. The layout is that of
/// cargo-about's handlebars output; line endings are LF (`.gitattributes` stores text so).
pub fn render(header: &str, licences: &[Licence]) -> String {
    let mut overview: BTreeMap<&str, (&str, usize)> = BTreeMap::new();
    for licence in licences {
        let entry = overview
            .entry(licence.id.as_str())
            .or_insert((licence.name.as_str(), 0));
        entry.1 += licence.used_by.len();
    }
    let mut overview: Vec<(&str, (&str, usize))> = overview.into_iter().collect();
    // Stable: licences used by as many crates stay in identifier order.
    overview.sort_by_key(|(_, (_, count))| std::cmp::Reverse(*count));

    // Writing into a String cannot fail.
    let mut out = String::from(header);
    out.push_str("\nOverview:\n");
    for (id, (name, count)) in &overview {
        let _ = writeln!(out, "  {name} ({id}), crates: {count}");
    }
    for licence in licences {
        let users: Vec<String> = licence
            .used_by
            .iter()
            .map(|c| format!("{} {}", c.name, c.version))
            .collect();
        let _ = writeln!(
            out,
            "{HEAVY_RULE}\n{} ({})\nUsed by: {}",
            licence.name,
            licence.id,
            users.join(", ")
        );
        if licence.id.starts_with("MPL-") {
            for c in &licence.used_by {
                let _ = write!(
                    out,
                    "{name} {version} source: https://crates.io/crates/{name}/{version}",
                    name = c.name,
                    version = c.version
                );
                if let Some(source) = &c.source {
                    let _ = write!(out, " ({source})");
                }
                out.push('\n');
            }
        }
        out.push_str(LIGHT_RULE);
        out.push_str("\n\n");
        out.push_str(&licence.text);
        out.push('\n');
    }
    out.replace("\r\n", "\n")
}

/// Runs a cargo command in `root` and returns its standard output.
fn cargo_output(root: &Path, args: &[&str], what: &str) -> Result<Vec<u8>> {
    let output = Command::new(cargo_program())
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| io_error(&e, &format!("run `cargo {what}`")))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let mut error = xtask_error(
        ErrorCode::Io,
        "xtask.notices.cargo",
        format!("`cargo {what}` failed"),
    )
    .with_stderr_tail(String::from_utf8_lossy(&output.stderr));
    if let Some(code) = output.status.code() {
        error = error.with_exit_code(code);
    }
    Err(error)
}

/// Checks that cargo-about [`ABOUT_VERSION`] is installed.
fn check_about_version(root: &Path) -> Result<()> {
    let install =
        format!("cargo install --locked cargo-about --version {ABOUT_VERSION} --features cli");
    let version = cargo_output(root, &["about", "--version"], "about --version").map_err(|_| {
        xtask_error(
            ErrorCode::NotFound,
            "xtask.notices.about",
            format!("cargo-about is not installed: {install}"),
        )
    })?;
    let version = String::from_utf8_lossy(&version);
    if version.split_whitespace().nth(1) != Some(ABOUT_VERSION) {
        return Err(xtask_error(
            ErrorCode::Unsupported,
            "xtask.notices.aboutVersion",
            format!(
                "found {}, the notices are generated with cargo-about {ABOUT_VERSION}: {install}",
                version.trim()
            ),
        ));
    }
    Ok(())
}

/// The files the task writes, from the repository root, with their expected contents.
///
/// # Errors
///
/// `NotFound` or `Unsupported` without cargo-about [`ABOUT_VERSION`], `Io` when cargo fails or
/// a file cannot be read, `ParseError` for unexpected cargo-about output.
pub fn expected_files(root: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    check_about_version(root)?;
    let targets = config_targets(&read_text(&root.join(ABOUT_CONFIG))?)?;
    // The offline run below finds every crate's licence files only when all are downloaded.
    cargo_output(root, &["fetch", "--locked", "--quiet"], "fetch --locked")?;
    let mut outputs = Vec::new();
    for (package, _) in BINARIES {
        let manifest = format!("crates/{package}/Cargo.toml");
        let json = cargo_output(
            root,
            &[
                "about",
                "generate",
                "--frozen",
                "--format",
                "json",
                "--manifest-path",
                &manifest,
                "--config",
                ABOUT_CONFIG,
            ],
            &format!("about generate --manifest-path {manifest}"),
        )?;
        outputs.push(serde_json::from_slice::<Value>(&json).map_err(|e| {
            parse_error(format!("cargo-about output for {package} is not JSON: {e}"))
        })?);
    }
    let notices = render(&header(&targets), &merge(&outputs)?);
    let mut files = vec![(
        format!("{LICENCES_DIR}/{NOTICES_FILE}"),
        notices.into_bytes(),
    )];
    for name in OWN_LICENCES {
        let path = root.join(name);
        let bytes = std::fs::read(&path).map_err(|e| {
            io_error(&e, &format!("read {}", path.display())).with_path(path.display().to_string())
        })?;
        files.push((format!("{LICENCES_DIR}/{name}"), bytes));
    }
    Ok(files)
}

/// `notices [--check]`.
///
/// # Errors
///
/// `InvalidArgument` for unknown options; otherwise those of [`expected_files`], and `Io` when
/// a file cannot be written.
pub fn command(args: &mut Args, root: &Path, out: &mut dyn Write) -> Result<u8> {
    let check = args.flag("--check");
    args.finish()?;
    let mut changed = Vec::new();
    for (rel, bytes) in expected_files(root)? {
        let path = root.join(&rel);
        if std::fs::read(&path).is_ok_and(|current| current == bytes) {
            continue;
        }
        if !check {
            std::fs::write(&path, &bytes)
                .map_err(|e| io_error(&e, &format!("write {}", path.display())))?;
        }
        changed.push(rel);
    }
    // Writing into a String cannot fail.
    let mut report = String::new();
    if changed.is_empty() {
        report.push_str("notices: up to date\n");
    }
    for rel in &changed {
        let done = if check { "is out of date" } else { "written" };
        let _ = writeln!(report, "notices: {rel} {done}");
    }
    if check && !changed.is_empty() {
        report.push_str("notices: run `cargo xtask notices` and commit the result\n");
    }
    out.write_all(report.as_bytes())
        .map_err(|e| io_error(&e, "write the report"))?;
    Ok(u8::from(check && !changed.is_empty()))
}

#[cfg(test)]
mod tests;
