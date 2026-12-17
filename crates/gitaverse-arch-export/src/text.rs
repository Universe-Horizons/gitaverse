//! Text rules of the export: Mermaid labels, Markdown table cells, evidence links, node ids
//! and the words for kinds.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use gitaverse_arch_model::{
    ActorKind, ArchModel, ComponentKind, Confidence, ContainerKind, ElementId, ElementKind,
    EnvKind, Evidence, ExternalCategory, JobKind, PipelineSystem, TriggerKind, mermaid_id,
};

/// The most characters of one line of a label.
pub(crate) const LABEL_CHARS: usize = 60;

/// One line of text: line breaks become spaces, and a line longer than [`LABEL_CHARS`] is cut
/// to that many characters, the last one an ellipsis.
pub(crate) fn one_line(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if matches!(c, '\n' | '\r') { ' ' } else { c })
        .collect();
    let flat = flat.trim();
    if flat.chars().count() <= LABEL_CHARS {
        return flat.to_owned();
    }
    let mut cut: String = flat.chars().take(LABEL_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// Text inside a quoted Mermaid flowchart label: `#` as `#35;`, `"` as `#quot;`, `<` and `>`
/// as `#lt;` and `#gt;`, so that the only tag a label holds is the `<br/>` the export adds; a
/// list marker at its start is defused (see [`list_marker`]).
pub(crate) fn mermaid_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in one_line(text).chars() {
        match c {
            '#' => out.push_str("#35;"),
            '"' => out.push_str("#quot;"),
            '<' => out.push_str("#lt;"),
            '>' => out.push_str("#gt;"),
            _ => out.push(c),
        }
    }
    match list_marker(&out) {
        Some((at, code)) => format!(
            "{}{code}{}",
            out.get(..at).unwrap_or(""),
            out.get(at + 1..).unwrap_or("")
        ),
        None => out,
    }
}

/// Where a label that starts like a Markdown list item ("+ new link", "- x", "1. x") has the
/// last character of its marker, and that character's entity code. Mermaid 11 reads a quoted
/// label as Markdown and shows such a label as "Unsupported markdown: list"; it decodes entity
/// codes after the Markdown is read, so writing the character as its code keeps the text.
pub(crate) fn list_marker(label: &str) -> Option<(usize, &'static str)> {
    // The marker is the first byte, or the byte after a leading number.
    let at = label.bytes().take_while(u8::is_ascii_digit).count();
    let code = match (at, label.as_bytes().get(at)?) {
        (0, b'+') => "#43;",
        (0, b'-') => "#45;",
        (0, b'*') => "#42;",
        (1.., b'.') => "#46;",
        (1.., b')') => "#41;",
        _ => return None,
    };
    matches!(label.as_bytes().get(at + 1), None | Some(b' ' | b'\t')).then_some((at, code))
}

/// Text of a sequence diagram (a participant's name, a message, a condition): `#` and `;` as
/// entity codes (a `;` would end the statement), `"` as `'`, and `<` and `>` as `#lt;` and
/// `#gt;`, so that a text written by a language model (a flow's message or condition) shows as
/// plain text and never as a tag, a line break included.
pub(crate) fn sequence_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in one_line(text).chars() {
        match c {
            '#' => out.push_str("#35;"),
            ';' => out.push_str("#59;"),
            '"' => out.push('\''),
            '<' => out.push_str("#lt;"),
            '>' => out.push_str("#gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// An identifier of an entity diagram: letters, digits and `_`, never starting with a digit;
/// empty text gives `fallback`.
pub(crate) fn er_word(text: &str, fallback: &str) -> String {
    let mut out: String = text
        .chars()
        .filter(|c| *c != '?')
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if out.is_empty() {
        return fallback.to_owned();
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// True when `text` is a node id Mermaid accepts everywhere: `[A-Za-z_][A-Za-z0-9_]*`.
pub(crate) fn is_node_id(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A Markdown table cell: one line, with `\`, `|`, `<`, `>`, `*`, `[`, `]` and `` ` `` escaped.
pub(crate) fn cell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\r' => out.push(' '),
            '\\' | '|' | '*' | '[' | ']' | '`' => {
                out.push('\\');
                out.push(c);
            }
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Markdown text of a sentence or a heading: one line, with `\`, `*`, `[`, `]` and `` ` ``
/// escaped by a backslash (as [`cell`] does), so that a name or a note read from a repository
/// opens no emphasis, link or code span, and `<` and `>` as entities. The pipe and the
/// underscore stay as they are: outside a table a pipe is text, and GitHub does not read an
/// underscore inside a word as emphasis.
pub(crate) fn prose(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' | '\r' => out.push(' '),
            '\\' | '*' | '[' | ']' | '`' => {
                out.push('\\');
                out.push(c);
            }
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// A path for a link: every byte outside `[A-Za-z0-9._~/-]` percent-encoded (a space is `%20`).
pub(crate) fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'/' | b'-' | b'@' | b'+')
        {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The relative path from the folder `doc_dir` (repository-relative, `""` for the root) to the
/// repository-relative `path`.
pub(crate) fn relative(doc_dir: &str, path: &str) -> String {
    let ups = doc_dir
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .count();
    let mut out = "../".repeat(ups);
    out.push_str(path.trim_start_matches("./"));
    out
}

/// The link of an evidence: its file relative to `doc_dir`, with `#L<start>-L<end>` (or
/// `#L<start>`) when the target is not a Markdown file; the text names the file and its lines.
pub(crate) fn evidence_link(doc_dir: &str, evidence: &Evidence) -> String {
    let path: &str = &evidence.path;
    let markdown = std::path::Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("md"));
    let mut target = encode_path(&relative(doc_dir, path));
    let mut shown = path.to_owned();
    if let Some(span) = evidence.lines {
        let end = span.start.saturating_add(span.lines.max(1) - 1);
        if end > span.start {
            let _ = write!(shown, ":{}-{end}", span.start);
            if !markdown {
                let _ = write!(target, "#L{}-L{end}", span.start);
            }
        } else {
            let _ = write!(shown, ":{}", span.start);
            if !markdown {
                let _ = write!(target, "#L{}", span.start);
            }
        }
    }
    format!("[{}]({target})", cell(&shown))
}

/// The word of a confidence in a table.
pub(crate) const fn confidence_word(confidence: Confidence) -> &'static str {
    match confidence {
        Confidence::Exact => "exact",
        Confidence::Heuristic => "approximate",
        Confidence::Guess => "guess",
    }
}

/// True for an inferred confidence (heuristic or guess).
pub(crate) const fn inferred(confidence: Confidence) -> bool {
    !matches!(confidence, Confidence::Exact)
}

/// A name with "(approximate)" or "(guess)" after it when the confidence is inferred.
pub(crate) fn marked_name(name: &str, confidence: Confidence) -> String {
    match confidence {
        Confidence::Exact => name.to_owned(),
        Confidence::Heuristic => format!("{name} (approximate)"),
        Confidence::Guess => format!("{name} (guess)"),
    }
}

/// The words of a container's kind.
pub(crate) const fn container_kind(kind: ContainerKind) -> &'static str {
    match kind {
        ContainerKind::WebApp => "Web app",
        ContainerKind::Api => "API",
        ContainerKind::Worker => "Worker",
        ContainerKind::Job => "Job",
        ContainerKind::Cli => "Command-line program",
        ContainerKind::Desktop => "Desktop app",
        ContainerKind::Mobile => "Mobile app",
        ContainerKind::Function => "Function",
        ContainerKind::Tool => "Tool",
        ContainerKind::Database => "Database",
        ContainerKind::Cache => "Cache",
        ContainerKind::Queue => "Queue",
        ContainerKind::ObjectStorage => "Object storage",
        ContainerKind::Search => "Search",
        ContainerKind::Proxy => "Proxy",
        ContainerKind::Other => "Container",
    }
}

/// The words of an external system's category ("External payments").
pub(crate) const fn external_kind(category: ExternalCategory) -> &'static str {
    match category {
        ExternalCategory::Database => "External database",
        ExternalCategory::Cache => "External cache",
        ExternalCategory::Queue => "External queue",
        ExternalCategory::ObjectStorage => "External object storage",
        ExternalCategory::Search => "External search",
        ExternalCategory::Email => "External email",
        ExternalCategory::Sms => "External text messages",
        ExternalCategory::Payments => "External payments",
        ExternalCategory::Auth => "External authentication",
        ExternalCategory::Cdn => "External CDN",
        ExternalCategory::Dns => "External DNS",
        ExternalCategory::Analytics => "External analytics",
        ExternalCategory::Monitoring => "External monitoring",
        ExternalCategory::Ai => "External AI service",
        ExternalCategory::Hosting => "External hosting",
        ExternalCategory::Registry => "External registry",
        ExternalCategory::SourceHosting => "External source hosting",
        ExternalCategory::ThirdPartyApi => "External API",
        ExternalCategory::LocalProgram => "Local program",
        ExternalCategory::OsService => "Operating system service",
        ExternalCategory::Other => "External system",
    }
}

/// The words of an actor's kind.
pub(crate) const fn actor_kind(kind: ActorKind) -> &'static str {
    match kind {
        ActorKind::Person => "Actor · person",
        ActorKind::Developer => "Actor · developer",
        ActorKind::Operator => "Actor · operator",
        ActorKind::Scheduler => "Actor · schedule",
    }
}

/// The words of a component's kind.
pub(crate) const fn component_kind(kind: ComponentKind) -> &'static str {
    match kind {
        ComponentKind::Package => "Package",
        ComponentKind::Module => "Module",
    }
}

/// The words of a job's kind.
pub(crate) const fn job_kind(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Check => "Check job",
        JobKind::Build => "Build job",
        JobKind::Publish => "Publish job",
        JobKind::Deploy => "Deploy job",
        JobKind::Other => "Job",
    }
}

/// The words of a pipeline's system.
pub(crate) const fn pipeline_system(system: PipelineSystem) -> &'static str {
    match system {
        PipelineSystem::GitHubActions => "GitHub Actions",
        PipelineSystem::GitLabCi => "GitLab CI",
        PipelineSystem::Other => "CI",
    }
}

/// The words of a trigger's kind.
pub(crate) const fn trigger_kind(kind: TriggerKind) -> &'static str {
    match kind {
        TriggerKind::Push => "Push",
        TriggerKind::PullRequest => "Pull request",
        TriggerKind::Tag => "Tag",
        TriggerKind::Schedule => "Schedule",
        TriggerKind::Manual => "Manual start",
        TriggerKind::WorkflowCall => "Call from a workflow",
        TriggerKind::Release => "Release",
        TriggerKind::Other => "Other trigger",
    }
}

/// The words of an environment's kind.
pub(crate) const fn env_kind(kind: EnvKind) -> &'static str {
    match kind {
        EnvKind::Local => "local",
        EnvKind::Test => "test",
        EnvKind::Preview => "preview",
        EnvKind::Staging => "staging",
        EnvKind::Production => "production",
        EnvKind::Other => "other",
    }
}

/// The words of an element's kind in the table of changes.
pub(crate) const fn element_kind(kind: ElementKind) -> &'static str {
    match kind {
        ElementKind::System => "system",
        ElementKind::Actor => "actor",
        ElementKind::External => "external system",
        ElementKind::Container => "container",
        ElementKind::Component => "component",
        ElementKind::Entity => "entity",
        ElementKind::Relation => "link",
        ElementKind::Environment => "environment",
        ElementKind::Pipeline => "pipeline",
        ElementKind::Job => "job",
        ElementKind::Flow => "flow",
        ElementKind::ConfigKey => "configuration name",
    }
}

/// `kind` and `detail` joined with " · ", or `kind` alone.
pub(crate) fn kind_line(kind: &str, detail: &[&str]) -> String {
    let detail: Vec<&str> = detail
        .iter()
        .copied()
        .filter(|d| !d.trim().is_empty())
        .collect();
    if detail.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind} · {}", detail.join(", "))
    }
}

/// The Mermaid node ids of every element of the models: [`mermaid_id`], and when two collide,
/// the later in sorted order gets `_2`, `_3`…
#[derive(Debug, Default)]
pub(crate) struct NodeIds {
    ids: BTreeMap<ElementId, String>,
}

impl NodeIds {
    /// The node ids of the elements of `models`.
    pub(crate) fn new(models: &[&ArchModel]) -> Self {
        let mut all = BTreeSet::new();
        for m in models {
            all.extend(element_ids(m));
        }
        let mut taken = BTreeSet::new();
        let mut ids = BTreeMap::new();
        for id in all {
            let base = mermaid_id(&id);
            let mut node = base.clone();
            let mut n = 2u32;
            while taken.contains(&node) {
                node = format!("{base}_{n}");
                n = n.saturating_add(1);
            }
            taken.insert(node.clone());
            ids.insert(id, node);
        }
        Self { ids }
    }

    /// The node id of `id` ([`mermaid_id`] for an id no model holds).
    pub(crate) fn get(&self, id: &ElementId) -> String {
        self.ids.get(id).cloned().unwrap_or_else(|| mermaid_id(id))
    }
}

/// Every element id of `model`, flows' participants included.
fn element_ids(model: &ArchModel) -> BTreeSet<ElementId> {
    let mut out = BTreeSet::new();
    out.insert(model.system.id.clone());
    out.extend(model.actors.iter().map(|a| a.id.clone()));
    out.extend(model.externals.iter().map(|a| a.id.clone()));
    out.extend(model.containers.iter().map(|a| a.id.clone()));
    out.extend(model.components.iter().map(|a| a.id.clone()));
    out.extend(model.entities.iter().map(|a| a.id.clone()));
    out.extend(model.environments.iter().map(|a| a.id.clone()));
    for p in &model.pipelines {
        out.insert(p.id.clone());
        out.extend(p.jobs.iter().map(|j| j.id.clone()));
    }
    for f in &model.flows {
        out.extend(f.participants.iter().cloned());
        for s in f
            .steps
            .iter()
            .chain(f.branches.iter().flat_map(|b| &b.steps))
        {
            out.insert(s.from.clone());
            out.insert(s.to.clone());
        }
    }
    out
}

/// The name of the element `id` of `model` (a relation's label, a flow's title), or the id's
/// key when the model does not hold it.
pub(crate) fn name_of(model: &ArchModel, id: &ElementId) -> String {
    let found = match id.kind() {
        ElementKind::System => Some(model.system.name.to_string()),
        ElementKind::Actor => find(&model.actors, id, |a| &a.id, |a| &a.name),
        ElementKind::External => find(&model.externals, id, |a| &a.id, |a| &a.name),
        ElementKind::Container => find(&model.containers, id, |a| &a.id, |a| &a.name),
        ElementKind::Component => find(&model.components, id, |a| &a.id, |a| &a.name),
        ElementKind::Entity => find(&model.entities, id, |a| &a.id, |a| &a.name),
        ElementKind::Relation => find(&model.relations, id, |a| &a.id, |a| &a.label),
        ElementKind::Environment => find(&model.environments, id, |a| &a.id, |a| &a.name),
        ElementKind::Pipeline => find(&model.pipelines, id, |a| &a.id, |a| &a.name),
        ElementKind::Job => model
            .pipelines
            .iter()
            .flat_map(|p| &p.jobs)
            .find(|j| &j.id == id)
            .map(|j| j.name.to_string()),
        ElementKind::Flow => find(&model.flows, id, |a| &a.id, |a| &a.title),
        ElementKind::ConfigKey => Some(id.key().to_owned()),
    };
    found
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| id.key().to_owned())
}

fn find<T>(
    list: &[T],
    id: &ElementId,
    id_of: impl Fn(&T) -> &ElementId,
    name_of: impl Fn(&T) -> &std::sync::Arc<str>,
) -> Option<String> {
    list.iter()
        .find(|x| id_of(x) == id)
        .map(|x| name_of(x).to_string())
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
