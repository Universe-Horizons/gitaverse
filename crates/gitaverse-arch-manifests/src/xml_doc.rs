//! An XML reader on `roxmltree` for `pom.xml`, `*.csproj` and `*.fsproj`: elements by their
//! local name (the POM namespace is ignored), their trimmed text and the lines they cover.

use roxmltree::{Document, Node};

use crate::lines::{LineIndex, last_line};

/// A parsed document and the line index of its text.
pub(crate) struct Xml<'a> {
    /// The document.
    pub(crate) doc: Document<'a>,
    index: LineIndex,
}

/// Why a text is not XML: the line of the error (1-based).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct XmlError {
    /// The line of the error.
    pub(crate) line: u32,
}

/// Parses `text` (no DTD, as the default options of `roxmltree` say).
pub(crate) fn parse(text: &str) -> Result<Xml<'_>, XmlError> {
    match Document::parse(text) {
        Ok(doc) => Ok(Xml {
            doc,
            index: LineIndex::new(text),
        }),
        Err(e) => Err(XmlError {
            line: e.pos().row.clamp(1, last_line(text)),
        }),
    }
}

impl Xml<'_> {
    /// The first and the last line of `node`.
    pub(crate) fn lines(&self, node: Node<'_, '_>) -> (u32, u32) {
        let range = node.range();
        (
            self.index.line_of(range.start),
            self.index
                .line_of(range.end.saturating_sub(1).max(range.start)),
        )
    }
}

/// The element children of `node` whose local name is `name`.
pub(crate) fn children<'a, 'i>(
    node: Node<'a, 'i>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

/// The first element child of `node` whose local name is `name`.
pub(crate) fn child<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> Option<Node<'a, 'i>> {
    children(node, name).next()
}

/// The trimmed text of an element, `None` when it is empty.
pub(crate) fn text<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.text().map(str::trim).filter(|t| !t.is_empty())
}

/// The trimmed text of the first child named `name`.
pub(crate) fn child_text<'a>(node: Node<'a, '_>, name: &'static str) -> Option<&'a str> {
    child(node, name).and_then(text)
}
