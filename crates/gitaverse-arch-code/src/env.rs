//! Configuration names, never values: env files reduced to their names, and the names the code
//! reads (`process.env.NAME`, `std::env::var("NAME")`).

use std::sync::{Arc, OnceLock};

use gitaverse_arch_model::{Confidence, EnvNameFact, EnvSource, UseFact, UseVia};
use regex::Regex;

use crate::catalogue::Catalogue;
use crate::externals::use_fact;
use crate::lex::Lang;
use crate::source::Source;
use crate::text::{Lines, evidence, file_name, is_env_name};

/// The text of an env file with every value removed; see [`crate::env_names_only`].
pub(crate) fn env_names_only(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    // The quote of a value that continues on the next lines.
    let mut open: Option<char> = None;
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(q) = open {
            if closes(line, q) {
                open = None;
            }
            out.push(String::new());
            continue;
        }
        let Some((name, value)) = assignment(line) else {
            out.push(String::new());
            continue;
        };
        let value = value.trim_start();
        if let Some(q) = value
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'' | '`'))
            && !closes(value.get(1..).unwrap_or(""), q)
        {
            open = Some(q);
        }
        out.push(format!("{name}="));
    }
    out.join("\n")
}

/// `NAME=value` or `export NAME=value`: `(NAME, value)`.
fn assignment(line: &str) -> Option<(&str, &str)> {
    let t = line.trim_start();
    if t.starts_with('#') {
        return None;
    }
    let t = t
        .strip_prefix("export")
        .filter(|rest| rest.starts_with([' ', '\t']))
        .map_or(t, str::trim_start);
    let end = t
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(t.len());
    let name = t.get(..end)?;
    if !is_env_name(name) {
        return None;
    }
    let rest = t.get(end..)?.trim_start_matches([' ', '\t']);
    let value = rest.strip_prefix('=')?;
    Some((name, value))
}

/// Whether `text` holds the closing quote `q` (for `"`, one that no backslash escapes).
fn closes(text: &str, q: char) -> bool {
    if q != '"' {
        return text.contains(q);
    }
    let mut escaped = false;
    for c in text.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            return true;
        }
    }
    false
}

/// The environment variant an env file's name states: `staging` for `.env.staging.example`,
/// none for `.env`, `.env.example`, `.env.sample` and `.env.template`.
pub(crate) fn variant(path: &str) -> Option<Arc<str>> {
    let name = file_name(path);
    let rest = name.strip_prefix(".env")?;
    rest.split('.')
        .filter(|p| !p.is_empty())
        .map(str::to_ascii_lowercase)
        .find(|p| {
            !matches!(
                p.as_str(),
                "example" | "sample" | "template" | "dist" | "default" | "defaults"
            )
        })
        .map(Arc::from)
}

/// The names of an env file (already reduced to names, and reduced again here).
pub(crate) fn file_facts(
    path: &str,
    text: &str,
    cat: &Catalogue,
    names: &mut Vec<EnvNameFact>,
    uses: &mut Vec<UseFact>,
) {
    let variant = variant(path);
    for (i, line) in env_names_only(text).split('\n').enumerate() {
        let Some(name) = line.strip_suffix('=') else {
            continue;
        };
        let line_no = u32::try_from(i + 1).unwrap_or(u32::MAX);
        let lines = Some(gitaverse_arch_model::LineSpan {
            start: line_no,
            lines: 1,
        });
        names.push(EnvNameFact {
            name: Arc::from(name),
            source: EnvSource::EnvFile,
            variant: variant.clone(),
            evidence: evidence(path, lines, name, "env.file", Confidence::Exact),
        });
        if let Some(p) = cat.env(name) {
            uses.push(use_fact(
                p,
                UseVia::EnvName,
                evidence(path, lines, name, "externals.env", Confidence::Guess),
            ));
        }
    }
}

/// How a name is read in code.
#[derive(Debug, Clone, Copy)]
enum Read {
    ProcessEnv,
    MetaEnv,
    EnvVar,
    EnvMacro,
    OptionEnvMacro,
}

impl Read {
    fn matched(self, name: &str) -> String {
        match self {
            Self::ProcessEnv => format!("process.env.{name}"),
            Self::MetaEnv => format!("import.meta.env.{name}"),
            Self::EnvVar => format!("env::var(\"{name}\")"),
            Self::EnvMacro => format!("env!(\"{name}\")"),
            Self::OptionEnvMacro => format!("option_env!(\"{name}\")"),
        }
    }
}

struct Patterns {
    js_dot: Regex,
    js_index: Regex,
    js_destructure: Regex,
    rust_var: Regex,
    rust_macro: Regex,
}

fn patterns() -> Option<&'static Patterns> {
    static P: OnceLock<Option<Patterns>> = OnceLock::new();
    P.get_or_init(|| {
        Some(Patterns {
            js_dot: Regex::new(r"\b(process\s*\.\s*env|import\s*\.\s*meta\s*\.\s*env)\s*\.\s*([A-Za-z_][A-Za-z0-9_]*)").ok()?,
            js_index: Regex::new(r#"\bprocess\s*\.\s*env\s*\[\s*['"`]([A-Za-z_][A-Za-z0-9_]*)['"`]\s*\]"#).ok()?,
            js_destructure: Regex::new(r"\{([^{}]*)\}\s*=\s*process\s*\.\s*env\b").ok()?,
            rust_var: Regex::new(r#"\benv\s*::\s*var(?:_os)?\s*\(\s*"([A-Za-z_][A-Za-z0-9_]*)"\s*\)"#).ok()?,
            rust_macro: Regex::new(r#"\b(option_env|env)\s*!\s*\(\s*"([A-Za-z_][A-Za-z0-9_]*)""#).ok()?,
        })
    })
    .as_ref()
}

/// The names a source file reads.
pub(crate) fn code_facts(
    src: &Source<'_>,
    cat: &Catalogue,
    names: &mut Vec<EnvNameFact>,
    uses: &mut Vec<UseFact>,
) {
    let Some(p) = patterns() else {
        return;
    };
    let mut found: Vec<(usize, &str, Read)> = Vec::new();
    let code = src.lexed.code.as_str();
    let text = src.lexed.no_comments.as_str();
    match src.lang {
        Lang::Js => {
            for c in p.js_dot.captures_iter(code) {
                if let (Some(how), Some(n)) = (c.get(1), c.get(2)) {
                    let read = if how.as_str().starts_with("import") {
                        Read::MetaEnv
                    } else {
                        Read::ProcessEnv
                    };
                    found.push((n.start(), n.as_str(), read));
                }
            }
            for c in p.js_index.captures_iter(text) {
                if let (Some(all), Some(n)) = (c.get(0), c.get(1))
                    && src.lexed.is_code(all.start())
                {
                    found.push((n.start(), n.as_str(), Read::ProcessEnv));
                }
            }
            for c in p.js_destructure.captures_iter(code) {
                let Some(list) = c.get(1) else { continue };
                let mut offset = list.start();
                for part in list.as_str().split(',') {
                    let key = part.split(':').next().unwrap_or("").trim();
                    let key = key.split('=').next().unwrap_or("").trim();
                    if is_env_name(key) {
                        let at = part.find(key).map_or(offset, |k| offset + k);
                        found.push((at, key, Read::ProcessEnv));
                    }
                    offset += part.len() + 1;
                }
            }
        }
        Lang::Rust => {
            for c in p.rust_var.captures_iter(text) {
                if let (Some(all), Some(n)) = (c.get(0), c.get(1))
                    && src.lexed.is_code(all.start())
                {
                    found.push((n.start(), n.as_str(), Read::EnvVar));
                }
            }
            for c in p.rust_macro.captures_iter(text) {
                if let (Some(all), Some(m), Some(n)) = (c.get(0), c.get(1), c.get(2))
                    && src.lexed.is_code(all.start())
                {
                    let read = if m.as_str() == "env" {
                        Read::EnvMacro
                    } else {
                        Read::OptionEnvMacro
                    };
                    found.push((n.start(), n.as_str(), read));
                }
            }
        }
    }
    found.sort_by_key(|&(at, name, _)| (at, name));
    for (at, name, read) in found {
        let lines = Some(src.lines.at(at));
        let matched = read.matched(name);
        names.push(EnvNameFact {
            name: Arc::from(name),
            source: EnvSource::Code,
            variant: None,
            evidence: evidence(src.path, lines, &matched, "env.code", Confidence::Heuristic),
        });
        if let Some(prod) = cat.env(name) {
            uses.push(use_fact(
                prod,
                UseVia::EnvName,
                evidence(
                    src.path,
                    lines,
                    &matched,
                    "externals.env",
                    Confidence::Guess,
                ),
            ));
        }
    }
}

/// The names a Prisma schema reads (`env("DATABASE_URL")`).
pub(crate) fn prisma_facts(path: &str, text: &str, lines: &Lines, names: &mut Vec<EnvNameFact>) {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(re) = RE
        .get_or_init(|| Regex::new(r#"\benv\s*\(\s*"([A-Za-z_][A-Za-z0-9_]*)"\s*\)"#).ok())
        .as_ref()
    else {
        return;
    };
    for c in re.captures_iter(text) {
        let Some(n) = c.get(1) else { continue };
        names.push(EnvNameFact {
            name: Arc::from(n.as_str()),
            source: EnvSource::Code,
            variant: None,
            evidence: evidence(
                path,
                Some(lines.at(n.start())),
                &format!("env(\"{}\")", n.as_str()),
                "env.prisma",
                Confidence::Exact,
            ),
        });
    }
}

#[cfg(test)]
mod tests;
