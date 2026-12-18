//! Tolerant scans of texts that are not read with a full parser: numbered lines, quoted strings
//! and `name = value` lines of INI files.

/// The lines of `text` with their 1-based numbers, without a trailing `\r`.
pub(crate) fn numbered_lines(text: &str) -> impl Iterator<Item = (u32, &str)> {
    text.split('\n').enumerate().map(|(i, line)| {
        (
            u32::try_from(i + 1).unwrap_or(u32::MAX),
            line.strip_suffix('\r').unwrap_or(line),
        )
    })
}

/// The strings quoted with `"` or `'` in `text` that stay on one line, with the byte offset of
/// their first character inside the quotes. A backslash escapes the next character.
pub(crate) fn quoted_strings(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut open: Option<(char, usize)> = None;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        match open {
            Some((quote, start)) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == quote {
                    if let Some(s) = text.get(start..i) {
                        out.push((start, s));
                    }
                    open = None;
                } else if c == '\n' {
                    open = None;
                }
            }
            None if c == '"' || c == '\'' => open = Some((c, i + 1)),
            None => {}
        }
    }
    out
}

/// One `key = value` (or `key: value`) entry of an INI file, with its continuation lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IniEntry<'a> {
    /// The section, as written between the brackets.
    pub(crate) section: &'a str,
    /// The key.
    pub(crate) key: &'a str,
    /// The values: the text after `=` when it holds something, then each continuation line,
    /// trimmed, each with its line.
    pub(crate) values: Vec<(u32, &'a str)>,
    /// The line of the key.
    pub(crate) line: u32,
}

/// The entries of an INI text (`setup.cfg`): `[section]` headers, `key = value` lines and the
/// indented lines that continue a value. Comments (`#`, `;`) and blank lines are skipped.
pub(crate) fn ini_entries(text: &str) -> Vec<IniEntry<'_>> {
    let mut entries: Vec<IniEntry<'_>> = Vec::new();
    let mut section = "";
    for (number, line) in numbered_lines(text) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        let indented = line.starts_with([' ', '\t']);
        if indented && let Some(last) = entries.last_mut() {
            last.values.push((number, trimmed));
            continue;
        }
        if let Some(name) = trimmed
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name.trim();
            continue;
        }
        let Some(at) = trimmed.find(['=', ':']) else {
            continue;
        };
        let key = trimmed.get(..at).unwrap_or("").trim();
        let value = trimmed.get(at + 1..).unwrap_or("").trim();
        if key.is_empty() {
            continue;
        }
        entries.push(IniEntry {
            section,
            key,
            values: if value.is_empty() {
                Vec::new()
            } else {
                vec![(number, value)]
            },
            line: number,
        });
    }
    entries
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
