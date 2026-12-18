//! The Pulumi detector: a project (`Pulumi.yaml`) and its stacks.
//!
//! A stack is a `Pulumi.<stack>.yaml` file beside the project. Stack files hold configuration
//! values and are never read: their names in the tree are the environments. Resources are
//! defined in program code, which this detector does not read (one note says so).

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, HostingFact, Note, NoteKind};

use crate::common::{Input, evidence, unreadable};
use crate::files::FileKind;
use crate::paths::{dir_of, file_name};
use crate::yaml;

/// The detector's name.
pub(crate) const NAME: &str = "pulumi";

/// The platform a Pulumi project deploys with.
const PLATFORM: &str = "Pulumi";

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    for file in input.files_of(&[FileKind::PulumiProject]) {
        let path: &str = &file.path;
        let root = match yaml::parse(&file.text) {
            Ok(docs) => docs.into_iter().find(|d| d.is_map()),
            Err(e) => {
                facts
                    .notes
                    .push(unreadable(path, e.line, "pulumi.project", "YAML"));
                continue;
            }
        };
        let Some(root) = root else {
            continue;
        };
        let name = root.get_str("name").map_or("", str::trim);
        let name_lines = root
            .entry("name")
            .map_or((root.first, root.first), yaml::Entry::lines);
        let dir = dir_of(path);
        let stacks = stacks(input, dir);
        if stacks.is_empty() {
            facts.hosting.push(hosting(
                path,
                dir,
                None,
                name_lines,
                &format!("project \"{name}\""),
            ));
        }
        for (stack, stack_path) in &stacks {
            facts.hosting.push(hosting(
                path,
                dir,
                Some(stack),
                name_lines,
                &format!("stack \"{stack}\" ({stack_path})"),
            ));
        }
        let runtime = root.entry("runtime");
        let runtime_name = runtime.and_then(|r| {
            if r.value.is_map() {
                r.value.get_str("name")
            } else {
                r.value.as_str()
            }
        });
        let (lines, matched) = match (runtime, runtime_name) {
            (Some(r), Some(rt)) => (r.lines(), format!("runtime \"{}\"", rt.trim())),
            _ => (name_lines, format!("project \"{name}\"")),
        };
        let what = match runtime_name {
            Some(rt) => format!("The Pulumi project {name} ({})", rt.trim()),
            None => format!("The Pulumi project {name}"),
        };
        facts.notes.push(Note {
            kind: NoteKind::Coverage,
            text: Arc::from(format!(
                "{what} in {path} defines its resources in program code, which is not read."
            )),
            about: Vec::new(),
            evidence: vec![evidence(
                path,
                lines,
                "pulumi.project",
                &matched,
                Confidence::Exact,
            )],
        });
    }
}

/// The stacks beside a project, by name: `(stack, path of its file)`.
fn stacks<'p>(input: &Input<'p>, dir: &str) -> Vec<(&'p str, &'p str)> {
    let mut out: Vec<(&str, &str)> = input
        .paths
        .iter()
        .filter(|p| dir_of(p) == dir)
        .filter_map(|p| {
            let stack = file_name(p)
                .strip_prefix("Pulumi.")?
                .strip_suffix(".yaml")
                .or_else(|| file_name(p).strip_prefix("Pulumi.")?.strip_suffix(".yml"))?;
            (!stack.is_empty()).then_some((stack, *p))
        })
        .collect();
    out.sort_unstable();
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn hosting(
    path: &str,
    dir: &str,
    environment: Option<&str>,
    lines: (u32, u32),
    matched: &str,
) -> HostingFact {
    HostingFact {
        platform: Arc::from(PLATFORM),
        region: None,
        root: Arc::from(dir),
        environment: environment.map(Arc::from),
        evidence: evidence(path, lines, "pulumi.stack", matched, Confidence::Exact),
    }
}

#[cfg(test)]
#[path = "pulumi_tests.rs"]
mod tests;
