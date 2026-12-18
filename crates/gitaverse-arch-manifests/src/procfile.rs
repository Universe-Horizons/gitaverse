//! The Procfile detector: one process per `name: command` line.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, ProcessFact};

use crate::common::{Input, clean_command, evidence};
use crate::files::FileKind;
use crate::paths::dir_of;

/// The detector's name.
pub(crate) const NAME: &str = "procfile";

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    for file in input.files_of(&[FileKind::Procfile]) {
        for (i, line) in file.text.split('\n').enumerate() {
            let line_no = u32::try_from(i + 1).unwrap_or(u32::MAX);
            let Some((name, command)) = process(line) else {
                continue;
            };
            let Some(command) = clean_command(command) else {
                continue;
            };
            facts.processes.push(ProcessFact {
                file: Arc::clone(&file.path),
                root: Arc::from(dir_of(&file.path)),
                name: Arc::from(name),
                command,
                evidence: evidence(
                    &file.path,
                    (line_no, line_no),
                    "procfile.process",
                    &format!("process {name}"),
                    Confidence::Exact,
                ),
            });
        }
    }
}

/// `name: command`, where the name is letters, digits, `-` and `_`.
pub(crate) fn process(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (name, command) = line.split_once(':')?;
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then_some((name, command.trim()))
}

#[cfg(test)]
#[path = "procfile_tests.rs"]
mod tests;
