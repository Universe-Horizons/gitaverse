//! A Mermaid flowchart in colour: nodes with one class each, subgraphs, links with their
//! `linkStyle`, and the size limit.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::color::{Paint, Style, class_def, class_name, link_style};
use crate::text::mermaid_text;

/// The most characters of one Mermaid block.
pub(crate) const MAX_BLOCK_CHARS: usize = 45_000;

/// The outline of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// A rectangle: a service, a component, a job.
    Box,
    /// Rounded ends: an actor, a trigger.
    Stadium,
    /// A cylinder: a data store.
    Cylinder,
    /// A hexagon: an external system.
    Hexagon,
}

/// A node.
#[derive(Debug, Clone)]
pub(crate) struct Node {
    /// Its id in the block.
    pub(crate) id: String,
    /// Its outline.
    pub(crate) shape: Shape,
    /// The first line: the name.
    pub(crate) name: String,
    /// The second line: the kind in words and the technology (empty only in the legend).
    pub(crate) kind: String,
    /// What its colour stands for: its kind, or its layer (a component, a folded group).
    pub(crate) paint: Paint,
    /// How it wears its colours.
    pub(crate) style: Style,
    /// It is inferred (heuristic or guess).
    pub(crate) inferred: bool,
    /// The subgraph that holds it.
    pub(crate) group: Option<usize>,
}

impl Node {
    /// A node of `paint`, plain or dashed by `inferred`, with "≈ " before an inferred kind line.
    pub(crate) fn new(
        id: String,
        shape: Shape,
        name: &str,
        kind: &str,
        paint: Paint,
        inferred: bool,
    ) -> Self {
        Self {
            id,
            shape,
            name: name.to_owned(),
            kind: kind.to_owned(),
            paint,
            style: if inferred {
                Style::Approx
            } else {
                Style::Plain
            },
            inferred,
            group: None,
        }
    }

    fn class(&self) -> String {
        class_name(self.paint, self.style)
    }

    fn label(&self) -> String {
        let mut second = String::new();
        match self.style {
            Style::New => second.push_str("NEW · "),
            Style::Changed => second.push_str("CHANGED · "),
            Style::Removed => second.push_str("REMOVED · "),
            Style::Plain | Style::Approx => {}
        }
        if self.inferred {
            second.push_str("≈ ");
        }
        if self.kind.is_empty() {
            // A legend entry: its name is all it says.
            return mermaid_text(&self.name);
        }
        second.push_str(&self.kind);
        format!("{}<br/>{}", mermaid_text(&self.name), mermaid_text(&second))
    }

    fn render(&self) -> String {
        let (open, close) = match self.shape {
            Shape::Box => ("[", "]"),
            Shape::Stadium => ("([", "])"),
            Shape::Cylinder => ("[(", ")]"),
            Shape::Hexagon => ("{{", "}}"),
        };
        format!("{}{open}\"{}\"{close}", self.id, self.label())
    }
}

/// A link.
#[derive(Debug, Clone)]
pub(crate) struct Link {
    /// Where it starts.
    pub(crate) from: String,
    /// Where it ends.
    pub(crate) to: String,
    /// Its label.
    pub(crate) label: Option<String>,
    /// Dotted: inferred.
    pub(crate) dotted: bool,
    /// New, changed or removed (`Plain` otherwise).
    pub(crate) style: Style,
    /// Not drawn: it only places its ends side by side (the legend's rows).
    pub(crate) invisible: bool,
}

impl Link {
    /// A plain link.
    pub(crate) fn new(from: String, to: String, label: Option<String>, dotted: bool) -> Self {
        Self {
            from,
            to,
            label,
            dotted,
            style: Style::Plain,
            invisible: false,
        }
    }

    /// A link that is not drawn and only places `to` beside `from`.
    pub(crate) fn invisible(from: String, to: String) -> Self {
        Self {
            invisible: true,
            ..Self::new(from, to, None, false)
        }
    }

    fn render(&self) -> String {
        if self.invisible {
            return format!("{} ~~~ {}", self.from, self.to);
        }
        let arrow = if self.dotted { "-.->" } else { "-->" };
        let prefix = match self.style {
            Style::New => "+ ",
            Style::Removed => "− ",
            Style::Changed => "~ ",
            Style::Plain | Style::Approx => "",
        };
        let label = match &self.label {
            Some(l) if !l.trim().is_empty() => Some(format!("{prefix}{l}")),
            _ if !prefix.is_empty() => Some(prefix.trim().to_owned()),
            _ => None,
        };
        match label {
            Some(l) => format!(
                "{} {arrow}|\"{}\"| {}",
                self.from,
                mermaid_text(&l),
                self.to
            ),
            None => format!("{} {arrow} {}", self.from, self.to),
        }
    }
}

/// A subgraph.
#[derive(Debug, Clone)]
pub(crate) struct Group {
    /// Its id.
    pub(crate) id: String,
    /// Its title.
    pub(crate) title: String,
}

/// A flowchart.
#[derive(Debug, Clone)]
pub(crate) struct Flowchart {
    /// `LR` or `TB`.
    pub(crate) direction: &'static str,
    /// Its subgraphs, in order.
    pub(crate) groups: Vec<Group>,
    /// Its nodes, in order.
    pub(crate) nodes: Vec<Node>,
    /// Its links, in order.
    pub(crate) links: Vec<Link>,
}

impl Flowchart {
    /// An empty flowchart.
    pub(crate) fn new(direction: &'static str) -> Self {
        Self {
            direction,
            groups: Vec::new(),
            nodes: Vec::new(),
            links: Vec::new(),
        }
    }

    /// Adds a subgraph and returns its index.
    pub(crate) fn group(&mut self, id: String, title: &str) -> usize {
        self.groups.push(Group {
            id,
            title: title.to_owned(),
        });
        self.groups.len() - 1
    }

    /// True when the chart holds a node of id `id`.
    pub(crate) fn has(&self, id: &str) -> bool {
        self.nodes.iter().any(|n| n.id == id)
    }

    /// The block's text (without the fences): nodes, the classes it uses, the class of each
    /// node, the links and their styles.
    pub(crate) fn render(&self) -> String {
        let mut out = format!("flowchart {}\n", self.direction);
        // Nodes outside any subgraph come first when they come first in `nodes`; each subgraph
        // is written where its first node is.
        let mut written = BTreeSet::new();
        for node in &self.nodes {
            match node.group {
                None => {
                    let _ = writeln!(out, "  {}", node.render());
                }
                Some(g) => {
                    if !written.insert(g) {
                        continue;
                    }
                    let Some(group) = self.groups.get(g) else {
                        continue;
                    };
                    let _ = writeln!(
                        out,
                        "  subgraph {}[\"{}\"]",
                        group.id,
                        mermaid_text(&group.title)
                    );
                    for member in self.nodes.iter().filter(|n| n.group == Some(g)) {
                        let _ = writeln!(out, "    {}", member.render());
                    }
                    out.push_str("  end\n");
                }
            }
        }
        let classes: BTreeMap<String, (Paint, Style)> = self
            .nodes
            .iter()
            .map(|n| (n.class(), (n.paint, n.style)))
            .collect();
        for (paint, style) in classes.values() {
            let _ = writeln!(out, "  {}", class_def(*paint, *style));
        }
        for node in &self.nodes {
            let _ = writeln!(out, "  class {} {};", node.id, node.class());
        }
        for link in &self.links {
            let _ = writeln!(out, "  {}", link.render());
        }
        for style in [Style::New, Style::Removed, Style::Changed] {
            let indexes: Vec<String> = self
                .links
                .iter()
                .enumerate()
                .filter(|(_, l)| l.style == style)
                .map(|(i, _)| i.to_string())
                .collect();
            if let (false, Some(attrs)) = (indexes.is_empty(), link_style(style)) {
                let _ = writeln!(out, "  linkStyle {} {attrs}", indexes.join(","));
            }
        }
        out
    }

    /// The block's text within [`MAX_BLOCK_CHARS`], and how many nodes were left out for it:
    /// while it is too large, the less connected half of the nodes is dropped with its links.
    pub(crate) fn render_within_limit(mut self) -> (String, usize) {
        let mut left_out = 0usize;
        loop {
            let text = self.render();
            if text.chars().count() <= MAX_BLOCK_CHARS || self.nodes.len() <= 1 {
                return (text, left_out);
            }
            let mut degree: BTreeMap<&str, usize> = BTreeMap::new();
            for l in &self.links {
                *degree.entry(l.from.as_str()).or_default() += 1;
                *degree.entry(l.to.as_str()).or_default() += 1;
            }
            let mut ranked: Vec<(usize, usize)> = self
                .nodes
                .iter()
                .enumerate()
                .map(|(i, n)| (degree.get(n.id.as_str()).copied().unwrap_or(0), i))
                .collect();
            ranked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            let keep: BTreeSet<usize> = ranked
                .iter()
                .take(self.nodes.len() / 2)
                .map(|(_, i)| *i)
                .collect();
            let before = self.nodes.len();
            let mut index = 0usize;
            self.nodes.retain(|_| {
                let kept = keep.contains(&index);
                index += 1;
                kept
            });
            left_out += before - self.nodes.len();
            let ids: BTreeSet<String> = self.nodes.iter().map(|n| n.id.clone()).collect();
            self.links
                .retain(|l| ids.contains(&l.from) && ids.contains(&l.to));
        }
    }
}
