//! The names at the right end of a commit's text: the pill of the branch whose newest commit it
//! is, conflicts, the pull request, other branches, tags, merged work and `origin`.
//!
//! [`fit`] gives them the room there is. Long names are cut first, the folder of a name before
//! the name itself; then the least important names go, and a "+2" says how many. A conflict stays
//! as its icon alone, at last inside the pill of its branch, and a pull request as the dot of its
//! checks. Where even the "+2" has no room, the tooltip of the name that is left lists the others. The view draws what comes out at exactly
//! these widths, so nothing in a row can overlap.

use gitaverse_ui_model::Worktree;
use gitaverse_ui_model::graph::CHECKOUT_HINT;
use gpui::Pixels;

use crate::metrics::pill as pm;

/// The border of a pill.
const BORDER: f64 = 1.0;
/// A name is cut to no less than this before another one goes.
const LEAST_NAME: f64 = 72.0;
/// The same for the checked-out branch: its mark says which one it is, so its counts stay longer.
const LEAST_HEAD_NAME: f64 = 48.0;
/// What a folder that has no room says: its first letters alone would say nothing.
const CUT_FOLDER: &str = "…/";

/// Which font a text is measured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextRole {
    /// A summary.
    Summary,
    /// The title of the working changes.
    Title,
    /// The folder of a name (`feature/`).
    Folder,
    /// A branch's name.
    Name,
    /// Counts, tags and small words.
    Mono,
    /// The HEAD mark.
    Head,
}

/// Measures a text in pixels.
pub type Measure<'a> = &'a dyn Fn(TextRole, &str) -> f64;

/// What a name is, in the order of importance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameKind {
    /// The branch whose newest commit this is.
    Own {
        /// Its lane.
        lane: usize,
        /// HEAD is on it.
        head: bool,
    },
    /// The branch conflicts with its target.
    Conflict {
        /// The branch's lane.
        lane: usize,
    },
    /// The branch's pull request, inside its pill.
    PullRequest(u32),
    /// Ahead and behind, `local only` or a note, inside the pill.
    State,
    /// Another branch at the commit.
    Branch {
        /// The shared row it stands on, when it has no lane of its own.
        shared: Option<usize>,
    },
    /// A tag.
    Tag,
    /// Work folded into this merge commit.
    Fold,
    /// `origin` or `upstream`.
    Remote,
}

impl NameKind {
    /// Whether it stands inside the pill of the commit's own branch.
    fn in_pill(&self) -> bool {
        matches!(self, Self::PullRequest(_) | Self::State)
    }

    /// Whether the name can be cut.
    fn can_shrink(&self) -> bool {
        matches!(self, Self::Own { .. } | Self::Branch { .. } | Self::Tag)
    }

    fn role(&self) -> TextRole {
        match self {
            Self::Own { .. } | Self::Branch { .. } => TextRole::Name,
            _ => TextRole::Mono,
        }
    }
}

/// A name before it is given its room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    /// What it is.
    pub kind: NameKind,
    /// What it says.
    pub text: String,
    /// What its tooltip says, and its line in the tooltip of "+2".
    pub title: String,
    /// Its accessible name.
    pub label: String,
    /// Another worktree has the branch checked out: its pill carries the worktree icon.
    pub elsewhere: bool,
}

impl Name {
    /// A name that is read out as its tooltip says.
    pub fn new(kind: NameKind, text: impl Into<String>, title: impl Into<String>) -> Self {
        let title = title.into();
        Self {
            kind,
            text: text.into(),
            label: title.clone(),
            title,
            elsewhere: false,
        }
    }

    /// This name of a branch that `worktree` uses: the pill says so, and its words where, right
    /// under the name. A double-click can't check it out.
    #[must_use]
    pub fn used_in(mut self, worktree: &Worktree) -> Self {
        let (name, hint) = self.title.split_once('\n').unwrap_or((&self.title, ""));
        let hint = hint.strip_prefix(CHECKOUT_HINT).unwrap_or(hint);
        let place = worktree.used_here_line();
        self.title = if hint.is_empty() {
            format!("{name}\n{place}")
        } else {
            format!("{name}\n{place}\n{hint}")
        };
        self.label.push_str(", ");
        self.label.push_str(&worktree.used_here());
        self.elsewhere = true;
        self
    }

    /// The folder part of a branch's name, with its slash, and the rest.
    pub fn parts(&self) -> (&str, &str) {
        if self.kind.role() == TextRole::Name {
            let split = self.text.rfind('/').map_or(0, |i| i + 1);
            self.text.split_at(split)
        } else {
            ("", &self.text)
        }
    }
}

/// A name with its room.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedName {
    /// The name.
    pub name: Name,
    /// The folder part as it is drawn: `feature/`, `…/` with less room, or nothing.
    pub folder_text: String,
    /// Its room.
    pub folder: f64,
    /// The room of the text after it.
    pub text: f64,
    /// Everything around the text: padding, icons, gaps, the HEAD mark.
    chrome: f64,
    /// The text has less room than it asks for.
    pub cut: bool,
    /// The conflict of the branch, when only its icon has room, inside the pill of the branch.
    pub conflict: Option<Name>,
    /// The pull request of the branch, when only the dot of its checks has room.
    pub checks: Option<Name>,
}

fn size(p: Pixels) -> f64 {
    f64::from(f32::from(p))
}

/// Between pills, and between the parts of one.
fn gap() -> f64 {
    size(pm::GAP)
}

/// A pill's padding and border, both sides together.
fn pill_chrome() -> f64 {
    2.0 * (size(pm::PADDING_X) + BORDER)
}

impl PlacedName {
    fn new(name: Name, measure: Measure<'_>) -> Self {
        let (folder, text) = name.parts();
        let role = name.kind.role();
        let folder_text = folder.to_owned();
        let folder = width_of_folder(folder, measure);
        let text = measure(role, text).ceil();
        let chrome = match &name.kind {
            NameKind::Own { head: true, .. } => {
                let mark = measure(TextRole::Head, HEAD).ceil() + 2.0 * size(pm::HEAD_PADDING_X);
                pill_chrome() + mark + gap()
            }
            NameKind::PullRequest(_) => 2.0 * gap() + size(pm::DOT),
            NameKind::State => gap(),
            _ => pill_chrome() + size(pm::ICON) + gap(),
        };
        let mark = if name.elsewhere {
            gap() + size(pm::ICON)
        } else {
            0.0
        };
        Self {
            name,
            folder_text,
            folder,
            text,
            chrome: chrome + mark,
            cut: false,
            conflict: None,
            checks: None,
        }
    }

    /// Its width.
    pub fn width(&self) -> f64 {
        self.chrome + self.words()
    }

    fn words(&self) -> f64 {
        self.folder + self.text
    }

    fn least_words(&self) -> f64 {
        let words = self.words();
        match self.name.kind {
            NameKind::Own { head: true, .. } => words.min(LEAST_HEAD_NAME),
            _ if self.name.kind.can_shrink() => words.min(LEAST_NAME),
            _ => words,
        }
    }

    /// Leaves the icon alone.
    fn drop_words(&mut self) {
        self.chrome -= gap();
        self.text = 0.0;
        self.cut = true;
    }

    /// Takes the icon of `conflict` into the pill, where it stands for the icon of the branch or
    /// beside the HEAD mark.
    fn take_in(&mut self, conflict: Name) {
        if matches!(self.name.kind, NameKind::Own { head: true, .. }) {
            self.chrome += size(pm::ICON) + gap();
        }
        self.conflict = Some(conflict);
    }

    /// Keeps the dot of `pull_request` without its number.
    fn keep_dot_of(&mut self, pull_request: Name) {
        self.chrome += gap() + size(pm::DOT);
        self.checks = Some(pull_request);
    }

    /// Gives the words `room`: the folder gives way first.
    fn shrink(&mut self, room: f64, measure: Measure<'_>) {
        if room >= self.words() {
            return;
        }
        self.cut = true;
        if self.folder > 0.0 {
            CUT_FOLDER.clone_into(&mut self.folder_text);
            self.folder = width_of_folder(CUT_FOLDER, measure);
            // A name that is cut itself needs all of the room.
            if self.folder + self.text > room {
                self.folder_text.clear();
                self.folder = 0.0;
            }
        }
        self.text = self.text.min(room - self.folder).max(0.0);
    }
}

fn width_of_folder(folder: &str, measure: Measure<'_>) -> f64 {
    if folder.is_empty() {
        0.0
    } else {
        measure(TextRole::Folder, folder).ceil()
    }
}

/// What HEAD's pill says before the name.
pub const HEAD: &str = "HEAD";

/// The names that had no room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoreNames {
    /// `+2`.
    pub text: String,
    /// One name per line.
    pub title: String,
}

/// The names of a row with their room.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Names {
    /// The most important first. The view puts that one next to the lanes and the others to its
    /// left.
    pub shown: Vec<PlacedName>,
    /// The rest.
    pub more: Option<MoreNames>,
    /// The width of all of them.
    pub width: f64,
}

impl Names {
    /// Whether a line leads from them to the star: a chip of merged work alone has none.
    pub fn have_leader(&self) -> bool {
        self.shown.iter().any(|n| n.name.kind != NameKind::Fold)
    }
}

/// The room of a "+2" and the gap after it.
pub(crate) fn more_width(text: &str, measure: Measure<'_>) -> f64 {
    gap() + pill_chrome() + measure(TextRole::Mono, text).ceil()
}

/// Gives `names` (the most important first) at most `max` pixels.
pub fn fit(names: Vec<Name>, max: f64, measure: Measure<'_>) -> Names {
    let mut all: Vec<PlacedName> = names
        .into_iter()
        .map(|n| PlacedName::new(n, measure))
        .collect();
    for keep in (1..=all.len()).rev() {
        if keep == 1
            && all
                .get(1)
                .is_some_and(|n| matches!(n.name.kind, NameKind::Conflict { .. }))
        {
            let conflict = all.remove(1).name;
            all[0].take_in(conflict);
        }
        // Both stand in the pill of the branch, which is always kept.
        if all
            .get(keep)
            .is_some_and(|n| matches!(n.name.kind, NameKind::PullRequest(_)))
        {
            let pull_request = all.remove(keep).name;
            all[0].keep_dot_of(pull_request);
        }
        let (kept, rest) = all.split_at_mut(keep);
        // The tooltip of the branch says how it stands, so that alone is no name to count.
        let hidden: Vec<&str> = rest
            .iter()
            .filter(|n| n.name.kind != NameKind::State)
            .map(|n| n.name.label.as_str())
            .collect();
        let mut more = (!hidden.is_empty()).then(|| MoreNames {
            text: format!("+{}", hidden.len()),
            title: hidden.join("\n"),
        });
        let pills = as_f64(kept.iter().filter(|n| !n.name.kind.in_pill()).count());
        let fixed = |kept: &[PlacedName]| {
            gap() * (pills - 1.0) + kept.iter().map(|n| n.chrome).sum::<f64>()
        };
        let least = |kept: &[PlacedName]| kept.iter().map(PlacedName::least_words).sum::<f64>();
        let beside = more
            .as_ref()
            .map_or(0.0, |more| more_width(&more.text, measure));
        let mut fits = beside + fixed(kept) + least(kept) <= max;
        if !fits
            && let Some(last) = kept.last_mut()
            && matches!(last.name.kind, NameKind::Conflict { .. })
        {
            last.drop_words();
            fits = beside + fixed(kept) + least(kept) <= max;
        }
        // The most important name stays, however little room there is.
        if !fits && keep > 1 {
            continue;
        }
        all.truncate(keep);
        if !fits && let Some(more) = more.take() {
            let title = &mut all[0].name.title;
            title.push('\n');
            title.push_str(&more.title);
        }
        let fixed = fixed(&all) + if more.is_some() { beside } else { 0.0 };
        share(&mut all, (max - fixed).max(0.0), measure);
        return Names {
            width: fixed + all.iter().map(PlacedName::words).sum::<f64>(),
            shown: all,
            more,
        };
    }
    Names::default()
}

/// Shares `room` between the words of `names`: the longest are cut, to one common length.
fn share(names: &mut [PlacedName], room: f64, measure: Measure<'_>) {
    let fixed: f64 = names
        .iter()
        .filter(|n| !n.name.kind.can_shrink())
        .map(PlacedName::words)
        .sum();
    let mut room = (room - fixed).max(0.0);
    let mut order: Vec<usize> = (0..names.len())
        .filter(|&i| names[i].name.kind.can_shrink())
        .collect();
    order.sort_by(|&a, &b| names[a].words().total_cmp(&names[b].words()));
    let mut left = order.len();
    for i in order {
        let each = (room / as_f64(left)).floor();
        names[i].shrink(each, measure);
        room -= names[i].words();
        left -= 1;
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a commit has far fewer than 2^52 names"
)]
fn as_f64(n: usize) -> f64 {
    n as f64
}

#[cfg(test)]
mod tests;
