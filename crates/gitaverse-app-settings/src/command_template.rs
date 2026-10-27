//! Command templates for external tools (diff/merge tool, editor, terminal, file manager).
//! Port of `settings/command-template.ts`.
//!
//! A template is a command line such as `code --wait --diff "{local}" "{remote}"`. It is split
//! into arguments once (quotes group words, no shell is ever involved) and the placeholders are
//! substituted afterwards, one argument at a time, so a value can never add, remove or split
//! arguments. A [`LaunchCommandBuilder`] turns a template and a context into a spawn spec.

use gitaverse_kernel::{AppError, Message, Result};
use serde::{Deserialize, Serialize};

use crate::errors::{has_control_chars, invalid, js_len};

/// A placeholder a template may use (TS `TemplatePlaceholder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TemplatePlaceholder {
    /// `{file}`.
    File,
    /// `{repo}`.
    Repo,
    /// `{line}`.
    Line,
    /// `{local}`.
    Local,
    /// `{remote}`.
    Remote,
    /// `{base}`.
    Base,
    /// `{merged}`.
    Merged,
}

impl TemplatePlaceholder {
    /// The placeholder name (`file`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Repo => "repo",
            Self::Line => "line",
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Base => "base",
            Self::Merged => "merged",
        }
    }

    /// The placeholder called `name`.
    pub fn parse(name: &str) -> Option<Self> {
        TEMPLATE_PLACEHOLDERS
            .into_iter()
            .find(|p| p.as_str() == name)
    }
}

/// The placeholders a template may use, in documentation order (TS `templatePlaceholders`).
pub const TEMPLATE_PLACEHOLDERS: [TemplatePlaceholder; 7] = [
    TemplatePlaceholder::File,
    TemplatePlaceholder::Repo,
    TemplatePlaceholder::Line,
    TemplatePlaceholder::Local,
    TemplatePlaceholder::Remote,
    TemplatePlaceholder::Base,
    TemplatePlaceholder::Merged,
];

/// Values for placeholders; `line` is a positive integer (TS `LaunchContext`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchContext {
    /// `{file}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// `{repo}`; also the working directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// `{line}` (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    /// `{local}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<String>,
    /// `{remote}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// `{base}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// `{merged}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<String>,
}

/// Maximum template length (UTF-16 code units).
pub const MAX_TEMPLATE_LENGTH: usize = 2000;
/// Maximum template arguments.
pub const MAX_TEMPLATE_ARGS: usize = 64;

/// A parsed template: the literal executable and the argument templates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedTemplate {
    /// The program (literal, never a placeholder).
    pub executable: String,
    /// Argument templates.
    pub args: Vec<String>,
}

fn template_error(fallback: &'static str) -> AppError {
    invalid(Message::new("error.settings.template", fallback))
}

/// A run of `{name}` placeholders (`\{([a-z]+)\}`) in `word`: `(start, end, name)` byte ranges.
fn placeholders(word: &str) -> Vec<(usize, usize, &str)> {
    let bytes = word.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'{') {
            let start = i + 1;
            let mut j = start;
            while bytes.get(j).is_some_and(u8::is_ascii_lowercase) {
                j += 1;
            }
            if j > start && bytes.get(j) == Some(&b'}') {
                out.push((i, j + 1, word.get(start..j).unwrap_or("")));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

fn has_brace(s: &str) -> bool {
    s.contains(['{', '}'])
}

/// Splits `template` into words. Double and single quotes group; inside double quotes `\"` and
/// `\\` are escapes (other backslashes stay literal, so Windows paths work). Outside quotes
/// backslashes are literal.
///
/// # Errors
///
/// `InvalidArgument` (`error.settings.template`, `.template-executable`,
/// `.template-placeholder`) for an unterminated quote, an empty template, control characters,
/// an unknown placeholder, unbalanced braces or a placeholder in the executable.
pub fn parse_command_template(template: &str) -> Result<ParsedTemplate> {
    if js_len(template) > MAX_TEMPLATE_LENGTH {
        return Err(template_error("The command template is too long."));
    }
    if has_control_chars(&template.replace(['\t', '\n', '\r'], " ")) {
        return Err(template_error(
            "The command template contains control characters.",
        ));
    }
    let chars: Vec<char> = template.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut i = 0;
    while let Some(&ch) = chars.get(i) {
        match quote {
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    in_word = true;
                } else if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                    if in_word {
                        words.push(std::mem::take(&mut current));
                    }
                    current.clear();
                    in_word = false;
                } else {
                    current.push(ch);
                    in_word = true;
                }
            }
            Some(q) if ch == q => quote = None,
            Some('"') if ch == '\\' && matches!(chars.get(i + 1), Some('"' | '\\')) => {
                if let Some(&next) = chars.get(i + 1) {
                    current.push(next);
                }
                i += 1;
            }
            Some(_) => current.push(ch),
        }
        i += 1;
    }
    if quote.is_some() {
        return Err(template_error(
            "The command template has an unterminated quote.",
        ));
    }
    if in_word {
        words.push(current);
    }
    let mut words = words.into_iter();
    let executable = match words.next() {
        Some(e) if !e.is_empty() => e,
        _ => return Err(template_error("The command template is empty.")),
    };
    let args: Vec<String> = words.collect();
    if args.len() > MAX_TEMPLATE_ARGS {
        return Err(template_error(
            "The command template has too many arguments.",
        ));
    }
    if has_brace(&executable) {
        return Err(invalid(Message::new(
            "error.settings.template-executable",
            "The program of a command template must be literal.",
        )));
    }
    for word in &args {
        let found = placeholders(word);
        for (_, _, name) in &found {
            if TemplatePlaceholder::parse(name).is_none() {
                return Err(invalid(
                    Message::new(
                        "error.settings.template-placeholder",
                        "Unknown placeholder {name}.",
                    )
                    .with_param("name", *name),
                ));
            }
        }
        let mut stripped = String::with_capacity(word.len());
        let mut at = 0;
        for (start, end, _) in &found {
            stripped.push_str(word.get(at..*start).unwrap_or(""));
            at = *end;
        }
        stripped.push_str(word.get(at..).unwrap_or(""));
        if has_brace(&stripped) {
            return Err(invalid(Message::new(
                "error.settings.template-placeholder",
                "Unbalanced braces in the command template.",
            )));
        }
    }
    Ok(ParsedTemplate { executable, args })
}

/// What to spawn (TS `LaunchCommand`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchCommand {
    /// The program.
    pub executable: String,
    /// Its arguments.
    pub args: Vec<String>,
    /// Working directory (`ctx.repo` when given).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

fn context_error(message: Message) -> AppError {
    invalid(message)
}

fn value_of(ctx: &LaunchContext, name: TemplatePlaceholder) -> Result<Option<String>> {
    let v = match name {
        TemplatePlaceholder::Line => {
            let line = ctx.line.unwrap_or(1);
            if !(1..=100_000_000).contains(&line) {
                return Err(context_error(Message::new(
                    "error.settings.launch-context",
                    "The line number is not valid.",
                )));
            }
            return Ok(Some(line.to_string()));
        }
        TemplatePlaceholder::File => &ctx.file,
        TemplatePlaceholder::Repo => &ctx.repo,
        TemplatePlaceholder::Local => &ctx.local,
        TemplatePlaceholder::Remote => &ctx.remote,
        TemplatePlaceholder::Base => &ctx.base,
        TemplatePlaceholder::Merged => &ctx.merged,
    };
    let Some(v) = v else {
        return Ok(None);
    };
    if v.is_empty() || v.contains(['\0', '\r', '\n']) {
        return Err(context_error(
            Message::new(
                "error.settings.launch-context",
                "The value of {name} is not a valid path.",
            )
            .with_param("name", name.as_str()),
        ));
    }
    Ok(Some(v.clone()))
}

/// Builder of a [`LaunchCommand`] (Builder pattern):
/// `LaunchCommandBuilder::new().template(t).context(ctx).build()`.
///
/// Safety: the executable is literal; every substituted value is a single argument; a value at
/// the start of an argument (`{file}`, `{file}:{line}`) that would make it start with `-` is
/// refused (it could be read as an option), as are values with NUL or line breaks.
#[derive(Debug, Clone, Default)]
pub struct LaunchCommandBuilder {
    template: Option<ParsedTemplate>,
    context: LaunchContext,
    template_error: Option<AppError>,
}

impl LaunchCommandBuilder {
    /// A builder without a template.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the template text (a parse failure is reported by [`build`](Self::build)).
    #[must_use]
    pub fn template(mut self, text: &str) -> Self {
        match parse_command_template(text) {
            Ok(parsed) => {
                self.template = Some(parsed);
                self.template_error = None;
            }
            Err(e) => {
                self.template = None;
                self.template_error = Some(e);
            }
        }
        self
    }

    /// Sets an already parsed template.
    #[must_use]
    pub fn parsed(mut self, template: ParsedTemplate) -> Self {
        self.template = Some(template);
        self.template_error = None;
        self
    }

    /// Sets (replaces) the placeholder values.
    #[must_use]
    pub fn context(mut self, ctx: LaunchContext) -> Self {
        self.context = ctx;
        self
    }

    /// The placeholders the template uses, in order of first use.
    pub fn used_placeholders(&self) -> Vec<TemplatePlaceholder> {
        let mut used = Vec::new();
        for word in self.template.iter().flat_map(|t| &t.args) {
            for (_, _, name) in placeholders(word) {
                if let Some(p) = TemplatePlaceholder::parse(name)
                    && !used.contains(&p)
                {
                    used.push(p);
                }
            }
        }
        used
    }

    /// The command.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` when no valid template was set, a used placeholder has no value, or a
    /// value is unsafe (`error.settings.launch-context`).
    pub fn build(&self) -> Result<LaunchCommand> {
        if let Some(e) = &self.template_error {
            return Err(e.clone());
        }
        let Some(template) = &self.template else {
            return Err(template_error("No command template was set."));
        };
        let mut args = Vec::with_capacity(template.args.len());
        for word in &template.args {
            let found = placeholders(word);
            // A value at the start of the word decides whether the argument looks like an
            // option.
            let leading = found.first().is_some_and(|(start, _, _)| *start == 0);
            let mut out = String::with_capacity(word.len());
            let mut at = 0;
            for (start, end, name) in found {
                out.push_str(word.get(at..start).unwrap_or(""));
                at = end;
                let Some(p) = TemplatePlaceholder::parse(name) else {
                    // parse_command_template only lets known placeholders through; a
                    // `parsed()` template may carry anything, which expands to nothing as an
                    // unknown name has no value.
                    return Err(missing_value(name));
                };
                match value_of(&self.context, p)? {
                    Some(v) => out.push_str(&v),
                    None => return Err(missing_value(p.as_str())),
                }
            }
            out.push_str(word.get(at..).unwrap_or(""));
            if leading && out.starts_with('-') {
                return Err(context_error(Message::new(
                    "error.settings.launch-context",
                    "A path must not start with \"-\".",
                )));
            }
            args.push(out);
        }
        Ok(LaunchCommand {
            executable: template.executable.clone(),
            args,
            cwd: self.context.repo.clone(),
        })
    }
}

fn missing_value(name: &str) -> AppError {
    context_error(
        Message::new(
            "error.settings.launch-context",
            "The value of {name} is required by the command.",
        )
        .with_param("name", name),
    )
}

#[cfg(test)]
#[path = "command_template_tests.rs"]
mod tests;
