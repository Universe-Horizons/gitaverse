//! A TOML reader on the spanned document parser of `toml`: tables and keys with the line of
//! each key and the lines each value covers.

use toml::de::{DeTable, DeValue};

use crate::lines::LineIndex;

/// Deeper values than this are kept as [`Value::Other`].
const MAX_DEPTH: usize = 32;

/// A value and its place.
#[derive(Debug)]
pub(crate) struct Node {
    /// The value.
    pub(crate) value: Value,
    /// The line of its key (of the value itself for an array element or the document).
    pub(crate) key_line: u32,
    /// The last line of the value (a table's last key or value).
    pub(crate) last: u32,
}

/// A TOML value.
#[derive(Debug)]
pub(crate) enum Value {
    /// A string.
    Str(String),
    /// A boolean.
    Bool(bool),
    /// An array.
    Array(Vec<Node>),
    /// A table, its keys in the order of the file.
    Table(Vec<(String, Node)>),
    /// A number or a date.
    Other,
}

/// Why a text is not TOML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TomlError {
    /// The line of the error (1-based).
    pub(crate) line: u32,
}

impl Node {
    /// The string's text.
    pub(crate) fn as_str(&self) -> Option<&str> {
        match &self.value {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The boolean.
    pub(crate) fn as_bool(&self) -> Option<bool> {
        match self.value {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// The entries of a table (empty for anything else).
    pub(crate) fn entries(&self) -> &[(String, Node)] {
        match &self.value {
            Value::Table(entries) => entries,
            _ => &[],
        }
    }

    /// The items of an array (empty for anything else).
    pub(crate) fn items(&self) -> &[Node] {
        match &self.value {
            Value::Array(items) => items,
            _ => &[],
        }
    }

    /// True for a table.
    pub(crate) fn is_table(&self) -> bool {
        matches!(self.value, Value::Table(_))
    }

    /// The value at `key` of a table.
    pub(crate) fn get(&self, key: &str) -> Option<&Node> {
        self.entries()
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// The string at `key`.
    pub(crate) fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Node::as_str)
    }
}

/// Parses a TOML document into its root table.
pub(crate) fn parse(text: &str) -> Result<Node, TomlError> {
    let index = LineIndex::new(text);
    match DeTable::parse(text) {
        Ok(doc) => {
            let entries = table(&index, doc.get_ref(), 0);
            let last = entries.iter().map(|(_, n)| n.last).max().unwrap_or(1);
            Ok(Node {
                value: Value::Table(entries),
                key_line: 1,
                last,
            })
        }
        Err(error) => Err(TomlError {
            line: error
                .span()
                .map_or(1, |s| index.line_of(s.start))
                .min(crate::lines::last_line(text)),
        }),
    }
}

fn table(index: &LineIndex, table: &DeTable<'_>, depth: usize) -> Vec<(String, Node)> {
    let mut entries: Vec<(String, Node)> = table
        .iter()
        .map(|(key, value)| {
            let key_line = index.line_of(key.span().start);
            let node = node(index, value.get_ref(), &value.span(), key_line, depth);
            (key.get_ref().to_string(), node)
        })
        .collect();
    entries.sort_by(|a, b| a.1.key_line.cmp(&b.1.key_line).then_with(|| a.0.cmp(&b.0)));
    entries
}

fn node(
    index: &LineIndex,
    value: &DeValue<'_>,
    span: &std::ops::Range<usize>,
    key_line: u32,
    depth: usize,
) -> Node {
    let own_last = index.line_of(span.end.saturating_sub(1).max(span.start));
    let (value, children_last) = if depth >= MAX_DEPTH {
        (Value::Other, 0)
    } else {
        match value {
            DeValue::String(s) => (Value::Str(s.to_string()), 0),
            DeValue::Boolean(b) => (Value::Bool(*b), 0),
            DeValue::Table(t) => {
                let entries = table(index, t, depth + 1);
                let last = entries.iter().map(|(_, n)| n.last).max().unwrap_or(0);
                (Value::Table(entries), last)
            }
            DeValue::Array(a) => {
                let items: Vec<Node> = a
                    .iter()
                    .map(|item| {
                        let line = index.line_of(item.span().start);
                        node(index, item.get_ref(), &item.span(), line, depth + 1)
                    })
                    .collect();
                let last = items.iter().map(|n| n.last).max().unwrap_or(0);
                (Value::Array(items), last)
            }
            DeValue::Integer(_) | DeValue::Float(_) | DeValue::Datetime(_) => (Value::Other, 0),
        }
    };
    Node {
        value,
        key_line,
        last: own_last.max(children_last).max(key_line),
    }
}

#[cfg(test)]
#[path = "toml_doc_tests.rs"]
mod tests;
