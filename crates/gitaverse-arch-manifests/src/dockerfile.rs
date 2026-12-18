//! The Dockerfile detector: the image a Dockerfile builds for its directory.

use std::sync::Arc;

use gitaverse_arch_model::{Confidence, Facts, ImageFact};

use crate::common::{Input, clean_command, evidence, is_env_name, push_unique};
use crate::files::FileKind;
use crate::paths::dir_of;

/// The detector's name.
pub(crate) const NAME: &str = "dockerfile";

/// The most ports a range in `EXPOSE` adds.
const MAX_RANGE: u16 = 64;

/// One instruction, its continuation lines joined.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Instruction {
    /// The keyword, upper case.
    pub(crate) keyword: String,
    /// The arguments.
    pub(crate) args: String,
    /// Its first line.
    pub(crate) first: u32,
    /// Its last line.
    pub(crate) last: u32,
}

/// Splits a Dockerfile into instructions: comments and blank lines skipped, lines that end with
/// the escape character (`\`, or the one an `# escape=` directive names) joined, here-documents
/// skipped.
pub(crate) fn instructions(text: &str) -> Vec<Instruction> {
    let mut escape = '\\';
    let mut out: Vec<Instruction> = Vec::new();
    let mut current: Option<Instruction> = None;
    let mut heredoc: Option<String> = None;
    let mut directives = true;
    for (i, raw) in text.split('\n').enumerate() {
        let line_no = u32::try_from(i + 1).unwrap_or(u32::MAX);
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if let Some(end) = &heredoc {
            if trimmed == end {
                heredoc = None;
            }
            if let Some(last) = out.last_mut() {
                last.last = line_no;
            }
            continue;
        }
        if directives {
            if let Some(d) = trimmed.strip_prefix('#') {
                if let Some((key, value)) = d.split_once('=')
                    && key.trim().eq_ignore_ascii_case("escape")
                {
                    escape = value.trim().chars().next().unwrap_or('\\');
                }
                continue;
            }
            directives = false;
        }
        if current.is_none() && (trimmed.is_empty() || trimmed.starts_with('#')) {
            continue;
        }
        if current.is_some() && (trimmed.is_empty() || trimmed.starts_with('#')) {
            // Docker drops comment and empty lines inside a continued instruction.
            continue;
        }
        let (body, continues) = match trimmed.strip_suffix(escape) {
            Some(body) => (body, true),
            None => (trimmed, false),
        };
        let mut instruction = current.take().unwrap_or_else(|| {
            let (keyword, args) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
            Instruction {
                keyword: keyword.to_ascii_uppercase(),
                args: String::new(),
                first: line_no,
                last: line_no,
            }
            .with_args(args)
        });
        if instruction.first != line_no {
            if !instruction.args.is_empty() {
                instruction.args.push(' ');
            }
            instruction.args.push_str(body.trim());
        }
        instruction.last = line_no;
        if continues {
            current = Some(instruction);
        } else {
            heredoc = heredoc_end(&instruction.args);
            out.push(instruction);
        }
    }
    if let Some(instruction) = current {
        out.push(instruction);
    }
    out
}

impl Instruction {
    fn with_args(mut self, args: &str) -> Self {
        args.trim().clone_into(&mut self.args);
        self
    }
}

/// The delimiter of a here-document the arguments open (`<<EOF`, `<<-"EOF"`).
fn heredoc_end(args: &str) -> Option<String> {
    let at = args.find("<<")?;
    let rest = args.get(at + 2..)?.trim_start_matches('-');
    let word: String = rest
        .trim_matches(|c| c == '"' || c == '\'')
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!word.is_empty()).then_some(word)
}

struct Stage<'i> {
    name: Option<String>,
    image: String,
    from: &'i Instruction,
    body: Vec<&'i Instruction>,
}

/// Runs the detector.
pub(crate) fn detect(input: &Input<'_>, facts: &mut Facts) {
    for file in input.files_of(&[FileKind::Dockerfile]) {
        if let Some(image) = image(&file.path, &file.text) {
            facts.images.push(image);
        }
    }
}

fn image(path: &str, text: &str) -> Option<ImageFact> {
    let instructions = instructions(text);
    let mut stages: Vec<Stage<'_>> = Vec::new();
    let mut env_names: Vec<Arc<str>> = Vec::new();
    for instruction in &instructions {
        match instruction.keyword.as_str() {
            "FROM" => {
                let words: Vec<&str> = instruction
                    .args
                    .split_whitespace()
                    .filter(|w| !w.starts_with("--"))
                    .collect();
                let Some(image) = words.first() else {
                    continue;
                };
                let name = match (words.get(1), words.get(2)) {
                    (Some(a), Some(n)) if a.eq_ignore_ascii_case("as") => Some((*n).to_owned()),
                    _ => None,
                };
                stages.push(Stage {
                    name,
                    image: (*image).to_owned(),
                    from: instruction,
                    body: Vec::new(),
                });
            }
            "ENV" => env_names.extend(env_instruction_names(&instruction.args)),
            "ARG" => env_names.extend(arg_names(&instruction.args)),
            _ => {
                if let Some(stage) = stages.last_mut() {
                    stage.body.push(instruction);
                }
            }
        }
    }
    let mut unique: Vec<Arc<str>> = Vec::new();
    for name in env_names {
        push_unique(&mut unique, name);
    }
    // The final stage and the stages it is built from, base first.
    let mut chain: Vec<&Stage<'_>> = Vec::new();
    let mut at = stages.len().checked_sub(1)?;
    loop {
        let stage = stages.get(at)?;
        chain.push(stage);
        let parent = stages.get(..at).and_then(|earlier| {
            earlier.iter().rposition(|s| {
                s.name
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&stage.image))
            })
        });
        match parent {
            Some(p) if chain.len() <= stages.len() => at = p,
            _ => break,
        }
    }
    chain.reverse();
    let base = chain.first()?.image.clone();
    let mut ports: Vec<u16> = Vec::new();
    let mut entrypoint: Option<(String, bool)> = None;
    let mut cmd: Option<(String, bool)> = None;
    for stage in &chain {
        for instruction in &stage.body {
            match instruction.keyword.as_str() {
                "EXPOSE" => {
                    for port in expose_ports(&instruction.args) {
                        push_unique(&mut ports, port);
                    }
                }
                "CMD" => cmd = Some(command_form(&instruction.args)),
                "ENTRYPOINT" => {
                    entrypoint = Some(command_form(&instruction.args));
                    cmd = None;
                }
                _ => {}
            }
        }
    }
    let command = match (entrypoint, cmd) {
        (Some((entry, true)), Some((cmd, true))) => Some(format!("{entry} {cmd}")),
        (Some((entry, _)), _) => Some(entry),
        (None, Some((cmd, _))) => Some(cmd),
        (None, None) => None,
    };
    let last = chain.last()?;
    let matched = match &last.name {
        Some(name) => format!("FROM {} AS {name}", last.image),
        None => format!("FROM {}", last.image),
    };
    Some(ImageFact {
        dockerfile: Arc::from(path),
        root: Arc::from(dir_of(path)),
        base_images: vec![Arc::from(base)],
        ports,
        command: command.as_deref().and_then(clean_command),
        env_names: unique,
        evidence: evidence(
            path,
            (last.from.first, last.from.last),
            "dockerfile.from",
            &matched,
            Confidence::Exact,
        ),
    })
}

/// The text of a `CMD` or `ENTRYPOINT` and whether it is in exec form (a JSON array).
fn command_form(args: &str) -> (String, bool) {
    if args.starts_with('[')
        && let Ok(words) = serde_json::from_str::<Vec<String>>(args)
    {
        return (words.join(" "), true);
    }
    (args.to_owned(), false)
}

/// The ports of an `EXPOSE`: `80`, `80/tcp`, `8000-8002`; variables are skipped.
pub(crate) fn expose_ports(args: &str) -> Vec<u16> {
    let mut ports = Vec::new();
    for word in args.split_whitespace() {
        let number = word.split('/').next().unwrap_or("");
        ports.extend(port_range(number));
    }
    ports
}

/// `3000` or `8000-8002` as ports (a range is cut at [`MAX_RANGE`] ports).
pub(crate) fn port_range(text: &str) -> Vec<u16> {
    match text.split_once('-') {
        Some((a, b)) => match (a.trim().parse::<u16>(), b.trim().parse::<u16>()) {
            (Ok(a), Ok(b)) if a <= b => (a..=b).take(usize::from(MAX_RANGE)).collect(),
            _ => Vec::new(),
        },
        None => text.trim().parse::<u16>().ok().into_iter().collect(),
    }
}

/// Splits on white space outside quotes.
fn words(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in args.chars() {
        if escaped {
            word.push(c);
            escaped = false;
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '\\' => escaped = true,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            Some(_) | None => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The names an `ENV` sets: `A=1 B=2`, or the legacy `A value`.
fn env_instruction_names(args: &str) -> Vec<Arc<str>> {
    let words = words(args);
    let Some(first) = words.first() else {
        return Vec::new();
    };
    if !first.contains('=') {
        return names([first.as_str()]);
    }
    names(
        words
            .iter()
            .filter_map(|w| w.split_once('=').map(|(n, _)| n)),
    )
}

/// The names an `ARG` declares: `A`, `A=default`, several on one line.
fn arg_names(args: &str) -> Vec<Arc<str>> {
    let words = words(args);
    names(
        words
            .iter()
            .map(|w| w.split_once('=').map_or(w.as_str(), |(n, _)| n)),
    )
}

fn names<'a>(candidates: impl IntoIterator<Item = &'a str>) -> Vec<Arc<str>> {
    candidates
        .into_iter()
        .filter(|n| is_env_name(n))
        .map(Arc::from)
        .collect()
}

#[cfg(test)]
#[path = "dockerfile_tests.rs"]
mod tests;
