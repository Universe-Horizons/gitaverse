//! Change over time (F-199; ui-spec.md sections 8 and 15.3, design.md section 8): the **Since**
//! choice and its menu, the records the core answers about earlier commits, the comparison of a
//! baseline with the shown model, and the words of every status.
//!
//! A baseline is an earlier model: the saved one, the model of HEAD (uncommitted changes only),
//! of a commit some commits or days back, of a tag, or of a revision the user typed. The store
//! loads it through the bridge and keeps the comparison ([`compare`]) in
//! [`ArchView::diff`](super::ArchView::diff) and the model to draw, the shown model plus what was
//! removed, in [`ArchView::merged`](super::ArchView::merged). Status is never shown by colour
//! alone: every place that shows one also writes its word ([`status_word`]) and names it in the
//! accessible name ([`status_sentence`]).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use super::texts::{count, plural};
use super::{
    ArchModel, ArchSummary, ArchView, DiffCounts, ElementId, ElementKind, ModelDiff, Override,
    Status,
};

/// The commits-back choices of the menu.
pub const SINCE_COMMITS: [u32; 2] = [10, 50];
/// The days-back choices of the menu.
pub const SINCE_DAYS: [u32; 3] = [7, 30, 90];
/// The days back that [`Since::Auto`] chooses when nothing is saved.
pub const AUTO_DAYS: u32 = 30;
/// How many tags the menu lists (the core answers the newest).
pub const SINCE_TAGS: usize = 5;

/// The toast and the reason when a days-back baseline does not exist.
pub const NO_COMMIT_THAT_OLD: &str = "This repository has no commit that old.";
/// The excerpt of a removed part's evidence when the baseline is the saved model.
pub const ONLY_SAVED_TEXT: &str = "This part is only in the saved model.";
/// The note of a removed part's evidence: it is read from the baseline commit.
pub const BASELINE_EVIDENCE_TEXT: &str = "Read from the baseline commit.";
/// The live sentence when the changes are hidden.
pub const CHANGES_HIDDEN: &str = "Changes hidden.";
/// The menu's field for a typed revision.
pub const REV_FIELD: &str = "A commit or tag…";
/// The menu's heading of the tags.
pub const TAGS_HEADING: &str = "Tags";
/// The Last commit entry's second part.
pub const LAST_COMMIT_DETAIL: &str = "uncommitted changes only";
/// The heading of the menu.
pub const SINCE_HEADING: &str = "Since";

/// The baseline the change indicators compare with (ui-spec.md section 8).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum Since {
    /// Not chosen yet: the saved model when there is one, else [`AUTO_DAYS`] days ago when the
    /// history is that old, else nothing ([`resolve_auto`]).
    #[default]
    Auto,
    /// No baseline: the changes are hidden (ages still show).
    Nothing,
    /// The saved model (`.gitaverse/architecture.json`).
    Saved,
    /// The model of HEAD: uncommitted changes only.
    LastCommit,
    /// The model this many commits before HEAD (`HEAD~n`).
    CommitsAgo(u32),
    /// The model of the newest commit at least this many days before HEAD's date.
    DaysAgo(u32),
    /// The model of a tag.
    Tag(String),
    /// The model of a revision the user typed.
    Rev(String),
}

/// Where the baseline stands.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum BaselineState {
    /// No baseline ([`Since::Nothing`], or not chosen yet).
    #[default]
    None,
    /// The baseline is being read; the diagrams stay usable (with the earlier comparison).
    Loading,
    /// The baseline is compared.
    Ready {
        /// How the Since button names it ("30 days ago").
        label: String,
        /// Its commit; `None` for the saved model.
        oid: Option<String>,
        /// Its commit's date; `None` for the saved model.
        time_ms: Option<i64>,
    },
    /// The baseline could not be read: the reason.
    Unavailable(String),
}

/// The outline's status chips: which status the diagram shows at full strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StatusFilter {
    /// Every part.
    #[default]
    All,
    /// New parts (and the selection).
    New,
    /// Changed parts (and the selection).
    Changed,
    /// Removed parts (and the selection).
    Removed,
}

impl StatusFilter {
    /// The four chips, in order.
    pub const ALL: [Self; 4] = [Self::All, Self::New, Self::Changed, Self::Removed];

    /// The status it lets through; `None` for [`StatusFilter::All`].
    pub const fn status(self) -> Option<Status> {
        match self {
            Self::All => None,
            Self::New => Some(Status::New),
            Self::Changed => Some(Status::Changed),
            Self::Removed => Some(Status::Removed),
        }
    }

    /// The filter of `status` (`All` for unchanged).
    pub const fn of(status: Status) -> Self {
        match status {
            Status::New => Self::New,
            Status::Changed => Self::Changed,
            Status::Removed => Self::Removed,
            Status::Unchanged => Self::All,
        }
    }
}

// ------------------------------------------------------------------ what the core answers

/// The model of a commit (`architecture.discoverAt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchBaseline {
    /// The model, as discovered at that commit.
    pub model: Arc<ArchModel>,
    /// The commit.
    pub oid: String,
    /// The commit's date.
    pub time_ms: i64,
}

/// A commit a baseline can be.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchCommit {
    /// Its id.
    pub oid: String,
    /// Its date.
    pub time_ms: i64,
    /// Its subject line.
    pub summary: String,
}

/// A tag a baseline can be.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchTag {
    /// Its name ("v1.4.0").
    pub name: String,
    /// The commit it points at.
    pub commit: ArchCommit,
}

/// The commits the Since menu offers (`architecture.baselines`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ArchBaselines {
    /// HEAD; `None` in a repository without a commit.
    pub head: Option<ArchCommit>,
    /// The commit `n` commits before HEAD, for each `n` of [`SINCE_COMMITS`] the history is that
    /// deep for.
    pub commits_ago: BTreeMap<u32, ArchCommit>,
    /// The newest commit at least `n` days before HEAD's date, for each `n` of [`SINCE_DAYS`]
    /// the history is that old for.
    pub days_ago: BTreeMap<u32, ArchCommit>,
    /// The newest tags, newest first (at most [`SINCE_TAGS`]).
    pub tags: Vec<ArchTag>,
}

/// When a part first appears in HEAD's first-parent history (design.md section 8).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchFirstSeen {
    /// The first commit known to hold it.
    pub by_oid: String,
    /// That commit's date.
    pub by_ms: i64,
    /// The newest commit known to lack it; `None` when even the oldest commit read holds it.
    pub after_oid: Option<String>,
    /// That commit's date.
    pub after_ms: Option<i64>,
    /// `by` and `after` are next to each other: the part was added by `by`.
    pub exact: bool,
}

/// The ages of the young parts of HEAD's model (`architecture.ages`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchAges {
    /// The HEAD commit they were dated for.
    pub head: String,
    /// When each part that the oldest commit of the window lacks first appears.
    pub parts: BTreeMap<ElementId, ArchFirstSeen>,
    /// The window held more commits than are searched (512): older parts may be missing.
    pub cut: bool,
}

/// The commit that removed a part of a baseline (`architecture.removals`; the owner's decision
/// D8 of 2026-12-17).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchRemovedBy {
    /// The oldest commit known to lack it (the commit that removed it when `exact`).
    pub by_oid: String,
    /// That commit's first line, as written.
    pub by_summary: String,
    /// The newest commit known to hold it.
    pub last_oid: String,
    /// `last` is `by`'s first parent: `by` removed the part. Otherwise it went somewhere after
    /// `last`, up to `by`.
    pub exact: bool,
}

/// Where the removed parts of a comparison with a commit went (`architecture.removals`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ArchRemovals {
    /// The baseline's commit they were searched from.
    pub base: String,
    /// Each removed part found, with the commit that removed it.
    pub parts: BTreeMap<ElementId, ArchRemovedBy>,
}

/// Where a repository's summary of services comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArchSource {
    /// The saved model.
    Saved,
    /// A quick read of its manifests.
    Quick,
    /// Nothing was found.
    Nothing,
}

/// How a repository's manifests differ from its saved model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ArchDrift {
    /// Services or data stores the manifests declare and the saved model lacks.
    pub added: u32,
    /// Services or data stores of the saved model the manifests no longer declare.
    pub removed: u32,
}

/// The services of a repository for the folder home (`architecture.summaries`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ArchRootSummary {
    /// The repository's folder.
    pub root: String,
    /// Where it comes from.
    pub source: ArchSource,
    /// The names of its services (at most six, already the ones to show).
    pub services: Vec<String>,
    /// The names of its data stores (at most six; a store is named by the product it runs,
    /// "PostgreSQL", or by its own name).
    pub data_stores: Vec<String>,
    /// The names of its external systems (at most six).
    pub externals: Vec<String>,
    /// Every data store of the repository is a cache (judged by the core over all of them).
    pub caches_only: bool,
    /// The full counts.
    pub counts: ArchSummary,
    /// How the manifests differ from the saved model (`None` without a saved model).
    pub drift: Option<ArchDrift>,
}

// ------------------------------------------------------------------ the words

/// How the Since button names a choice: "30 days ago", "10 commits ago", "the saved model",
/// "the last commit", "v1.4.0", "nothing". A typed revision that is a whole commit id
/// ([`is_commit_id`](super::is_commit_id)) reads as its first seven characters ("a1b2c3d");
/// any other typed revision reads as typed. The revision read ([`rev_of`]) keeps the whole id.
pub fn since_text(since: &Since) -> String {
    match since {
        Since::Auto => String::new(),
        Since::Nothing => "nothing".to_owned(),
        Since::Saved => "the saved model".to_owned(),
        Since::LastCommit => "the last commit".to_owned(),
        Since::CommitsAgo(n) => format!("{n} {} ago", plural(u64::from(*n), "commit", "commits")),
        Since::DaysAgo(n) => format!("{n} {} ago", plural(u64::from(*n), "day", "days")),
        Since::Rev(r) if super::is_commit_id(r.trim()) => short_oid(r.trim()).to_owned(),
        Since::Tag(t) | Since::Rev(t) => t.clone(),
    }
}

/// The word of a status on its badge: "NEW", "CHANGED", "REMOVED" (empty for unchanged).
pub const fn status_word(status: Status) -> &'static str {
    match status {
        Status::New => "NEW",
        Status::Changed => "CHANGED",
        Status::Removed => "REMOVED",
        Status::Unchanged => "",
    }
}

/// The name of a status's icon: "add", "difference", "remove" (empty for unchanged).
pub const fn status_icon(status: Status) -> &'static str {
    match status {
        Status::New => "add",
        Status::Changed => "difference",
        Status::Removed => "remove",
        Status::Unchanged => "",
    }
}

/// What a link's label starts with: "+ ", "~ ", "− " (empty for unchanged).
pub const fn link_prefix(status: Status) -> &'static str {
    match status {
        Status::New => "+ ",
        Status::Changed => "~ ",
        Status::Removed => "− ",
        Status::Unchanged => "",
    }
}

/// The status in an accessible name: "new since 30 days ago" (empty for unchanged).
pub fn status_sentence(status: Status, label: &str) -> String {
    let word = match status {
        Status::New => "new",
        Status::Changed => "changed",
        Status::Removed => "removed",
        Status::Unchanged => return String::new(),
    };
    format!("{word} since {label}")
}

/// A status as a filter's and a chip's word: "New", "Changed", "Removed".
pub const fn status_title(status: Status) -> &'static str {
    match status {
        Status::New => "New",
        Status::Changed => "Changed",
        Status::Removed => "Removed",
        Status::Unchanged => "Unchanged",
    }
}

/// Whether an element of this kind is a part that the counts and lists of changes hold: every
/// element but a relation and the system.
pub(crate) fn is_part_kind(kind: ElementKind) -> bool {
    !matches!(kind, ElementKind::Relation | ElementKind::System)
}

/// The status of `id` to show: new, changed or removed; `None` without a comparison, for an
/// unchanged element and for the system.
pub(crate) fn shown_status(diff: Option<&ModelDiff>, id: &ElementId) -> Option<Status> {
    if id.kind() == ElementKind::System {
        return None;
    }
    diff.and_then(|d| d.status_of(id))
        .filter(|s| *s != Status::Unchanged)
}

/// How many parts (every element but relations and the system) have each status.
pub fn part_counts(diff: &ModelDiff) -> DiffCounts {
    let mut out = DiffCounts::default();
    for (id, c) in &diff.changes {
        if !is_part_kind(id.kind()) {
            continue;
        }
        let n = match c.status {
            Status::New => &mut out.new,
            Status::Changed => &mut out.changed,
            Status::Removed => &mut out.removed,
            Status::Unchanged => &mut out.unchanged,
        };
        *n = n.saturating_add(1);
    }
    out
}

/// "1 new · 1 changed · 1 removed".
pub fn counts_line(c: DiffCounts) -> String {
    format!(
        "{} new · {} changed · {} removed",
        c.new, c.changed, c.removed
    )
}

/// The label of the comparison `view` shows: the Since choice it was made for.
pub(crate) fn compared_label(view: &ArchView) -> Option<&str> {
    view.diff.as_ref()?;
    view.diff_label.as_deref()
}

/// The Since button: the choice and what it found ("Since: 30 days ago · 5 changes",
/// "Since: 30 days ago · no changes"), "Since: 30 days ago…" while the baseline is read,
/// "Since: 30 days ago (not available)" when it cannot be, "Since: nothing" with the changes
/// hidden, and "Since…" while the default is being decided. It is the two parts of
/// [`since_parts`] joined.
pub fn since_label(view: &ArchView) -> String {
    let (head, tail) = since_parts(view);
    head + &tail
}

/// The Since button's label in two parts: the head, which names the choice and may be cut with
/// an ellipsis when the button is narrow ("Since: 30 days ago", "Since: v1.4.0"), and the tail,
/// which is never cut (" · 4 changes", " · no changes", "…", " (not available)", or nothing).
/// Joined, they are [`since_label`].
pub fn since_parts(view: &ArchView) -> (String, String) {
    if view.since == Since::Auto {
        return (SINCE_HEADING.to_owned(), "…".to_owned());
    }
    let head = format!("{SINCE_HEADING}: {}", since_text(&view.since));
    let tail = match &view.baseline {
        BaselineState::Loading => "…".to_owned(),
        BaselineState::Unavailable(_) => " (not available)".to_owned(),
        BaselineState::Ready { .. } => {
            let n = view.diff.as_deref().map_or(0, |d| {
                let c = part_counts(d);
                u64::from(c.new) + u64::from(c.changed) + u64::from(c.removed)
            });
            let found = if n == 0 {
                "no changes".to_owned()
            } else {
                count(n, "change", "changes")
            };
            format!(" · {found}")
        }
        BaselineState::None => String::new(),
    };
    (head, tail)
}

/// The Since button's tooltip (the owner's decision D6 of 2026-12-17): the button counts every
/// part of the model, and says so beside what the open diagram shows. "30 changes in all
/// diagrams; this one shows 9", where 9 is the parts of the open diagram that wear a status badge
/// (the legend's count, [`status_counts`](super::legend::status_counts)); "…; this one shows none"
/// when it shows no change; on the Overview and Flows, which draw no diagram of parts, only "30
/// changes in all diagrams". `None` while the button shows no count: no baseline, while it is
/// read, when it cannot be, and when nothing changed.
pub fn since_tooltip(view: &ArchView) -> Option<String> {
    if view.since == Since::Auto || !matches!(view.baseline, BaselineState::Ready { .. }) {
        return None;
    }
    let c = part_counts(view.diff.as_deref()?);
    let n = u64::from(c.new) + u64::from(c.changed) + u64::from(c.removed);
    if n == 0 {
        return None;
    }
    let all = format!("{} in all diagrams", count(n, "change", "changes"));
    let layout = view
        .layout
        .as_deref()
        .filter(|l| super::is_canvas(view.diagram) && l.diagram == view.diagram);
    let Some(layout) = layout else {
        return Some(all);
    };
    let shown = super::legend::status_counts(layout).badged();
    let shown = if shown == 0 {
        "none".to_owned()
    } else {
        shown.to_string()
    };
    Some(format!("{all}; this one shows {shown}"))
}

/// The sentence the pane head's live region speaks after a change of Since: "Since 7 days ago:
/// 1 new, 1 changed, 1 removed.", "Nothing changed since 7 days ago.", "Changes hidden.", or the
/// reason a baseline cannot be read.
pub fn since_sentence(view: &ArchView) -> String {
    match (&view.since, &view.baseline) {
        (Since::Nothing, _) => CHANGES_HIDDEN.to_owned(),
        (_, BaselineState::Unavailable(why)) => why.clone(),
        (_, BaselineState::Ready { label, .. }) => {
            let c = view.diff.as_deref().map(part_counts).unwrap_or_default();
            if c.new == 0 && c.changed == 0 && c.removed == 0 {
                format!("Nothing changed since {label}.")
            } else {
                format!(
                    "Since {label}: {} new, {} changed, {} removed.",
                    c.new, c.changed, c.removed
                )
            }
        }
        (since, _) => format!("Since {}…", since_text(since)),
    }
}

/// The choice [`Since::Auto`] stands for: the saved model when one is saved, else
/// [`AUTO_DAYS`] days ago when the history is that old, else nothing.
pub fn resolve_auto(saved: bool, baselines: Option<&ArchBaselines>) -> Since {
    if saved {
        Since::Saved
    } else if baselines.is_some_and(|b| b.days_ago.contains_key(&AUTO_DAYS)) {
        Since::DaysAgo(AUTO_DAYS)
    } else {
        Since::Nothing
    }
}

/// The revision a choice reads, or why it cannot be read. `Ok(None)` for the choices that need
/// no revision (nothing, the saved model, and the default before it is decided).
///
/// # Errors
///
/// [`NO_COMMIT_THAT_OLD`] for a days-back choice the history is not that old for (or before
/// the menu's commits are known).
pub(crate) fn rev_of(
    since: &Since,
    baselines: Option<&ArchBaselines>,
) -> Result<Option<String>, &'static str> {
    Ok(Some(match since {
        Since::Auto | Since::Nothing | Since::Saved => return Ok(None),
        Since::LastCommit => "HEAD".to_owned(),
        Since::CommitsAgo(n) => format!("HEAD~{n}"),
        Since::DaysAgo(n) => baselines
            .and_then(|b| b.days_ago.get(n))
            .map(|c| c.oid.clone())
            .ok_or(NO_COMMIT_THAT_OLD)?,
        Since::Tag(t) => baselines
            .and_then(|b| b.tags.iter().find(|x| x.name == *t))
            .map_or_else(|| t.clone(), |x| x.commit.oid.clone()),
        Since::Rev(r) => r.trim().to_owned(),
    }))
}

// ------------------------------------------------------------------ the menu

/// A choice of the Since menu.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SinceChoice {
    /// What it chooses.
    pub since: Since,
    /// Its words ("Last saved model", "30 days ago", "v1.4.0").
    pub label: String,
    /// What follows them ("uncommitted changes only").
    pub detail: Option<&'static str>,
    /// It is the current choice.
    pub chosen: bool,
    /// It can be chosen: the history has that commit.
    pub available: bool,
}

/// An entry of the Since menu.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SinceMenuItem {
    /// A choice.
    Choice(SinceChoice),
    /// A rule between groups.
    Separator,
    /// The heading before the tags.
    Heading(&'static str),
    /// The field for a typed revision ([`REV_FIELD`]); `chosen` when the current choice is a
    /// typed revision, whose text is `text`.
    Field {
        /// Its placeholder.
        label: &'static str,
        /// The current choice is a typed revision.
        chosen: bool,
        /// The revision typed last.
        text: String,
    },
}

/// The Since menu of `view` (ui-spec.md section 8), in order: the saved model (only when one is
/// saved), the last commit, 10 and 50 commits ago, 7, 30 and 90 days ago, a rule, the tags under
/// their heading (when the repository has any), a rule, the field for a typed revision, and
/// nothing. A folder without a repository ([`ArchView::repository`](super::ArchView::repository)
/// false) offers the saved model and nothing only. A choice the history does not have is listed
/// as unavailable.
pub fn since_menu(view: &ArchView) -> Vec<SinceMenuItem> {
    let repository = view.repository;
    let b = view.baselines.as_deref();
    let choice = |since: Since, label: String, detail, available: bool| {
        SinceMenuItem::Choice(SinceChoice {
            chosen: view.since == since,
            since,
            label,
            detail,
            available,
        })
    };
    let mut out = Vec::new();
    if view.saved_document.is_some() {
        out.push(choice(
            Since::Saved,
            "Last saved model".to_owned(),
            None,
            true,
        ));
    }
    if repository {
        let head = b.is_none_or(|b| b.head.is_some());
        out.push(choice(
            Since::LastCommit,
            "Last commit".to_owned(),
            Some(LAST_COMMIT_DETAIL),
            head,
        ));
        for n in SINCE_COMMITS {
            let has = b.is_some_and(|b| b.commits_ago.contains_key(&n));
            out.push(choice(
                Since::CommitsAgo(n),
                since_text(&Since::CommitsAgo(n)),
                None,
                has,
            ));
        }
        for n in SINCE_DAYS {
            let has = b.is_some_and(|b| b.days_ago.contains_key(&n));
            out.push(choice(
                Since::DaysAgo(n),
                since_text(&Since::DaysAgo(n)),
                None,
                has,
            ));
        }
        out.push(SinceMenuItem::Separator);
        let tags = b.map(|b| b.tags.as_slice()).unwrap_or_default();
        if !tags.is_empty() {
            out.push(SinceMenuItem::Heading(TAGS_HEADING));
            for t in tags.iter().take(SINCE_TAGS) {
                out.push(choice(
                    Since::Tag(t.name.clone()),
                    t.name.clone(),
                    None,
                    true,
                ));
            }
            out.push(SinceMenuItem::Separator);
        }
        let (chosen, text) = match &view.since {
            Since::Rev(r) => (true, r.clone()),
            _ => (false, String::new()),
        };
        out.push(SinceMenuItem::Field {
            label: REV_FIELD,
            chosen,
            text,
        });
    }
    out.push(choice(
        Since::Nothing,
        "Nothing (hide changes)".to_owned(),
        None,
        true,
    ));
    out
}

// ------------------------------------------------------------------ the comparison

/// Compares the baseline `base` with the `shown` model: the view's `overrides` are applied to
/// the baseline too (so a part the user renamed is not "changed"), then the two are compared and
/// the removed elements are added to the shown model for drawing. Returns the comparison and the
/// model to draw. The flows found by Claude are never new, changed or removed
/// ([`gitaverse_arch_model::changes`]): the baseline is discovered without Claude.
pub fn compare(
    base: &ArchModel,
    overrides: &BTreeMap<ElementId, Override>,
    shown: &ArchModel,
) -> (ModelDiff, ArchModel) {
    let (base, _) = gitaverse_arch_model::apply_overrides(base, overrides);
    let d = gitaverse_arch_model::changes(&base, shown);
    let merged = gitaverse_arch_model::with_removed(&base, shown, &d);
    (d, merged)
}

/// `model` without the elements `diff` marks removed (the parts "Show removed" hides).
pub(crate) fn without_removed(model: &ArchModel, diff: &ModelDiff) -> ArchModel {
    let gone = |id: &ElementId| diff.status_of(id) == Some(Status::Removed);
    let mut out = model.clone();
    out.actors.retain(|x| !gone(&x.id));
    out.externals.retain(|x| !gone(&x.id));
    out.containers.retain(|x| !gone(&x.id));
    out.components.retain(|x| !gone(&x.id));
    out.entities.retain(|x| !gone(&x.id));
    out.relations
        .retain(|x| !gone(&x.id) && !gone(&x.from) && !gone(&x.to));
    out.environments.retain(|x| !gone(&x.id));
    out.pipelines.retain(|x| !gone(&x.id));
    for p in &mut out.pipelines {
        p.jobs.retain(|j| !gone(&j.id));
    }
    out.flows.retain(|x| !gone(&x.id));
    out.config.retain(|k| !gone(&k.id()));
    out
}

// ------------------------------------------------------------------ the outline's chips

/// A status chip of the outline: "All", "New 4", "Changed 2", "Removed 1".
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StatusChip {
    /// What pressing it shows.
    pub filter: StatusFilter,
    /// Its words, with the count ("New 4").
    pub label: String,
    /// Its icon (none for "All").
    pub icon: Option<&'static str>,
    /// How many parts have that status (none for "All").
    pub count: Option<u32>,
    /// It is the current filter.
    pub pressed: bool,
    /// Its accessible name ("New, 4 parts, show only these").
    pub name: String,
}

/// The outline's status chips of `view`; none without a comparison.
pub fn status_chips(view: &ArchView) -> Vec<StatusChip> {
    let Some(d) = view.diff.as_deref() else {
        return Vec::new();
    };
    let c = part_counts(d);
    let mut out = vec![StatusChip {
        filter: StatusFilter::All,
        label: "All".to_owned(),
        icon: None,
        count: None,
        pressed: view.status_filter == StatusFilter::All,
        name: "All, show every part".to_owned(),
    }];
    for (status, n) in [
        (Status::New, c.new),
        (Status::Changed, c.changed),
        (Status::Removed, c.removed),
    ] {
        let filter = StatusFilter::of(status);
        out.push(StatusChip {
            filter,
            label: format!("{} {n}", status_title(status)),
            icon: Some(status_icon(status)),
            count: Some(n),
            pressed: view.status_filter == filter,
            name: status_entry_name(status, n),
        });
    }
    out
}

/// The accessible name of a status chip or legend entry: "New, 1 part, show only these".
pub(crate) fn status_entry_name(status: Status, n: u32) -> String {
    format!(
        "{}, {}, show only these",
        status_title(status),
        count(u64::from(n), "part", "parts")
    )
}

// ------------------------------------------------------------------ dates and commits

/// The first seven characters of a commit id.
pub fn short_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// A date as Details writes it: "9 Nov 2026" (UTC).
pub fn day_text(time_ms: i64) -> String {
    let d = crate::demo::civil_utc(time_ms);
    let mut out = String::new();
    let _ = write!(
        out,
        "{} {} {}",
        d.day,
        crate::demo::month_name(d.month),
        d.year
    );
    out
}

/// How Details names the baseline: "a1b2c3d (9 Nov 2026)", or the label for the saved model.
pub(crate) fn baseline_place(view: &ArchView) -> Option<String> {
    match &view.baseline {
        BaselineState::Ready {
            oid: Some(oid),
            time_ms: Some(t),
            ..
        } => Some(format!("{} ({})", short_oid(oid), day_text(*t))),
        BaselineState::Ready {
            oid: Some(oid),
            time_ms: None,
            ..
        } => Some(short_oid(oid).to_owned()),
        BaselineState::Ready { label, .. } => Some(label.clone()),
        _ => view.diff_label.clone(),
    }
}

#[cfg(test)]
#[path = "since_tests.rs"]
mod tests;
