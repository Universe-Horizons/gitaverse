//! A YAML reader on the event parser of `yaml-rust2`: a small tree of scalars, sequences and
//! mappings, each with its first and last line and its tag. Anchors and aliases are resolved (an
//! alias shares the anchored node), `<<` merge keys are applied, and a file may hold several
//! documents. A tag (`!Ref`, `!reference`) is kept beside the value it marks and changes nothing
//! of what the value reads as.
//!
//! A text that does not parse gives no tree and an error with its line, never a panic.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use yaml_rust2::parser::{Event, Parser, Tag};
use yaml_rust2::scanner::TScalarStyle;

/// Deeper nesting than this is refused: no real deployment file needs it, and it bounds the
/// recursion of dropping the tree.
const MAX_DEPTH: usize = 64;

/// A node and the lines it covers (1-based, inclusive).
#[derive(Debug)]
pub(crate) struct Node {
    /// What the node holds.
    pub(crate) value: Value,
    /// Its first line.
    pub(crate) first: u32,
    /// Its last line.
    pub(crate) last: u32,
    /// Its tag as written (`!Ref`, `!reference`; `tag:yaml.org,2002:str` for `!!str`).
    pub(crate) tag: Option<Arc<str>>,
}

/// A node's value.
#[derive(Debug)]
pub(crate) enum Value {
    /// A scalar: its text and whether it was written plain (unquoted).
    Scalar { text: String, plain: bool },
    /// A sequence.
    Seq(Vec<Arc<Node>>),
    /// A mapping, in the order of the file (merged entries after the explicit ones).
    Map(Vec<Entry>),
}

/// An entry of a mapping.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    /// The key.
    pub(crate) key: Arc<Node>,
    /// The value.
    pub(crate) value: Arc<Node>,
}

impl Entry {
    /// The key's text, when the key is a scalar.
    pub(crate) fn key_str(&self) -> Option<&str> {
        match &self.key.value {
            Value::Scalar { text, .. } => Some(text),
            _ => None,
        }
    }

    /// The first line of the key and the last of the value (of the key when the value is left
    /// empty: the parser places an empty value where the next token starts).
    pub(crate) fn lines(&self) -> (u32, u32) {
        if self.value.is_implicit_null() {
            return (self.key.first, self.key.last);
        }
        let first = self.key.first.min(self.value.first);
        (first, self.value.last.max(self.key.last))
    }
}

/// Why a text is not YAML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct YamlError {
    /// The line of the error (1-based).
    pub(crate) line: u32,
}

impl Node {
    /// The scalar's text, `None` for a null or a collection.
    pub(crate) fn as_str(&self) -> Option<&str> {
        match &self.value {
            Value::Scalar { text, plain } => {
                (!(*plain && is_null_text(text))).then_some(text.as_str())
            }
            _ => None,
        }
    }

    /// True for a value left empty (`key:` with nothing after it).
    fn is_implicit_null(&self) -> bool {
        matches!(&self.value, Value::Scalar { text, plain: true } if text.is_empty())
    }

    /// The entries of a mapping (empty for anything else).
    pub(crate) fn entries(&self) -> &[Entry] {
        match &self.value {
            Value::Map(entries) => entries,
            _ => &[],
        }
    }

    /// The items of a sequence (empty for anything else).
    pub(crate) fn items(&self) -> &[Arc<Node>] {
        match &self.value {
            Value::Seq(items) => items,
            _ => &[],
        }
    }

    /// True for a mapping.
    pub(crate) fn is_map(&self) -> bool {
        matches!(self.value, Value::Map(_))
    }

    /// True for a sequence.
    pub(crate) fn is_seq(&self) -> bool {
        matches!(self.value, Value::Seq(_))
    }

    /// The first entry of a mapping whose key is `key`.
    pub(crate) fn entry(&self, key: &str) -> Option<&Entry> {
        self.entries().iter().find(|e| e.key_str() == Some(key))
    }

    /// The value of the first entry whose key is `key`.
    pub(crate) fn get(&self, key: &str) -> Option<&Arc<Node>> {
        self.entry(key).map(|e| &e.value)
    }

    /// The text of the scalar at `key`.
    pub(crate) fn get_str(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(|n| n.as_str())
    }
}

fn is_null_text(text: &str) -> bool {
    matches!(text, "" | "~" | "null" | "Null" | "NULL")
}

/// Parses every document of `text`.
pub(crate) fn parse(text: &str) -> Result<Vec<Arc<Node>>, YamlError> {
    let mut builder = Builder::new(text);
    let mut parser = Parser::new_from_str(text);
    // Every event consumes input, so a parser that keeps answering without progress is a defect
    // of the parser; the cap turns it into an error rather than a loop.
    let cap = text.len().saturating_mul(4).saturating_add(64);
    for _ in 0..cap {
        match parser.next_token() {
            Ok((event, mark)) => {
                let line = u32::try_from(mark.line()).unwrap_or(u32::MAX).max(1);
                if event == Event::StreamEnd {
                    builder.flush(line);
                    return Ok(builder.docs);
                }
                builder.on_event(event, line)?;
            }
            Err(error) => {
                let line = u32::try_from(error.marker().line())
                    .unwrap_or(u32::MAX)
                    .clamp(1, crate::lines::last_line(text));
                return Err(YamlError { line });
            }
        }
    }
    Err(YamlError {
        line: crate::lines::last_line(text),
    })
}

enum Frame {
    Seq {
        anchor: usize,
        tag: Option<Arc<str>>,
        first: u32,
        items: Vec<Arc<Node>>,
    },
    Map {
        anchor: usize,
        tag: Option<Arc<str>>,
        first: u32,
        entries: Vec<Entry>,
        key: Option<Arc<Node>>,
    },
}

struct PendingScalar {
    text: String,
    plain: bool,
    anchor: usize,
    tag: Option<Arc<str>>,
    line: u32,
}

struct Builder<'t> {
    lines: Vec<&'t str>,
    stack: Vec<Frame>,
    anchors: HashMap<usize, Arc<Node>>,
    pending: Option<PendingScalar>,
    docs: Vec<Arc<Node>>,
}

impl<'t> Builder<'t> {
    fn new(text: &'t str) -> Self {
        Self {
            lines: text.split('\n').collect(),
            stack: Vec::new(),
            anchors: HashMap::new(),
            pending: None,
            docs: Vec::new(),
        }
    }

    fn on_event(&mut self, event: Event, line: u32) -> Result<(), YamlError> {
        // A scalar ends where the next event starts: its last line is the one before, less
        // blank and comment lines.
        self.flush(line);
        match event {
            Event::Scalar(text, style, anchor, tag) => {
                self.pending = Some(PendingScalar {
                    text,
                    plain: style == TScalarStyle::Plain,
                    anchor,
                    tag: tag_text(tag),
                    line,
                });
            }
            Event::Alias(anchor) => {
                let node = self.anchors.get(&anchor).cloned().unwrap_or_else(|| {
                    Arc::new(Node {
                        value: Value::Scalar {
                            text: String::new(),
                            plain: true,
                        },
                        first: line,
                        last: line,
                        tag: None,
                    })
                });
                self.complete(node);
            }
            Event::SequenceStart(anchor, tag) => {
                self.push(Frame::Seq {
                    anchor,
                    tag: tag_text(tag),
                    first: line,
                    items: Vec::new(),
                })?;
            }
            Event::MappingStart(anchor, tag) => {
                self.push(Frame::Map {
                    anchor,
                    tag: tag_text(tag),
                    first: line,
                    entries: Vec::new(),
                    key: None,
                })?;
            }
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some(frame) = self.stack.pop() {
                    let (anchor, node) = finish(frame);
                    let node = Arc::new(node);
                    if anchor != 0 {
                        self.anchors.insert(anchor, Arc::clone(&node));
                    }
                    self.complete(node);
                }
            }
            Event::DocumentStart => {
                self.stack.clear();
            }
            Event::DocumentEnd | Event::StreamStart | Event::StreamEnd | Event::Nothing => {}
        }
        Ok(())
    }

    fn push(&mut self, frame: Frame) -> Result<(), YamlError> {
        if self.stack.len() >= MAX_DEPTH {
            let line = match &frame {
                Frame::Seq { first, .. } | Frame::Map { first, .. } => *first,
            };
            return Err(YamlError { line });
        }
        self.stack.push(frame);
        Ok(())
    }

    fn flush(&mut self, next_line: u32) {
        let Some(p) = self.pending.take() else {
            return;
        };
        let last = self.end_line(p.line, next_line);
        let node = Arc::new(Node {
            value: Value::Scalar {
                text: p.text,
                plain: p.plain,
            },
            first: p.line,
            last,
            tag: p.tag,
        });
        if p.anchor != 0 {
            self.anchors.insert(p.anchor, Arc::clone(&node));
        }
        self.complete(node);
    }

    /// The last line of a node that starts on `start` when the next event starts on `next`.
    fn end_line(&self, start: u32, next: u32) -> u32 {
        if next <= start {
            return start;
        }
        let mut last = next - 1;
        while last > start {
            let text = usize::try_from(last - 1)
                .ok()
                .and_then(|i| self.lines.get(i))
                .map_or("", |l| l.trim());
            if text.is_empty() || text.starts_with('#') || text == "---" || text == "..." {
                last -= 1;
            } else {
                break;
            }
        }
        last
    }

    fn complete(&mut self, node: Arc<Node>) {
        match self.stack.last_mut() {
            Some(Frame::Seq { items, .. }) => items.push(node),
            Some(Frame::Map { entries, key, .. }) => match key.take() {
                None => *key = Some(node),
                Some(k) => entries.push(Entry {
                    key: k,
                    value: node,
                }),
            },
            None => self.docs.push(node),
        }
    }
}

fn finish(frame: Frame) -> (usize, Node) {
    match frame {
        Frame::Seq {
            anchor,
            tag,
            first,
            items,
        } => {
            let last = items.iter().map(|n| n.last).fold(first, u32::max);
            (
                anchor,
                Node {
                    value: Value::Seq(items),
                    first,
                    last,
                    tag,
                },
            )
        }
        Frame::Map {
            anchor,
            tag,
            first,
            entries,
            key,
        } => {
            let mut last = entries.iter().map(|e| e.lines().1).fold(first, u32::max);
            if let Some(k) = &key {
                // A key without a value (the document ended): keep its line.
                last = last.max(k.last);
            }
            (
                anchor,
                Node {
                    value: Value::Map(merge(entries)),
                    first,
                    last,
                    tag,
                },
            )
        }
    }
}

/// A tag as one text: its handle and its suffix.
fn tag_text(tag: Option<Tag>) -> Option<Arc<str>> {
    tag.map(|t| Arc::from(format!("{}{}", t.handle, t.suffix)))
}

/// Applies `<<` merge keys: explicit entries win, then earlier merge sources over later ones.
fn merge(entries: Vec<Entry>) -> Vec<Entry> {
    let is_merge =
        |e: &Entry| matches!(&e.key.value, Value::Scalar { text, plain: true } if text == "<<");
    if !entries.iter().any(is_merge) {
        return entries;
    }
    let (merges, mut out): (Vec<Entry>, Vec<Entry>) = entries.into_iter().partition(is_merge);
    let mut taken: HashSet<String> = out
        .iter()
        .filter_map(|e| e.key_str().map(str::to_owned))
        .collect();
    for m in merges {
        let sources: Vec<Arc<Node>> = match &m.value.value {
            Value::Map(_) => vec![Arc::clone(&m.value)],
            Value::Seq(items) => items.clone(),
            Value::Scalar { .. } => Vec::new(),
        };
        for source in sources {
            for entry in source.entries() {
                let fresh = entry.key_str().is_none_or(|k| taken.insert(k.to_owned()));
                if fresh {
                    out.push(entry.clone());
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "yaml_tests.rs"]
mod tests;
