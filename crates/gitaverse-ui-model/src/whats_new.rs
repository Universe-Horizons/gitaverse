//! "What's new in Gitaverse" (Rust addition, F-148): the changelog built into the binary, read
//! into releases, groups and entries, and compared with what the user last saw.
//!
//! Every change lands under `## [Unreleased]` and the version stays `0.0.0`, so neither tells
//! two builds apart. Entries are matched instead by a stable hash ([`fnv1a64`]) of the first
//! [`IDENTITY_CHARS`] characters of their text, without markup: the identity survives a new
//! sub-bullet and a release cut (`[Unreleased]` becoming `[0.1.0]`), and a second hash of the
//! whole entry tells an entry that grew ("Updated") from one that did not.
//!
//! Pure: no I/O. The desktop embeds the changelog and the commit at build time and hands them
//! to [`AppStore::set_release_notes`](crate::AppStore::set_release_notes); the bridge keeps the
//! record ([`SeenNotes`]) in the app state.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

/// How many entries of each group the "latest" view lists.
pub const LATEST_PER_GROUP: usize = 5;
/// The most entries a record keeps (and lists as last shown).
pub const SEEN_MAX: usize = 5000;
/// How many characters of an entry's plain text make its identity.
pub const IDENTITY_CHARS: usize = 80;
/// The dialog's title.
pub const WHATS_NEW_TITLE: &str = "What's new in Gitaverse";

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

/// FNV-1a, 64 bits. Stable across Rust versions and platforms (std's `DefaultHasher` is not),
/// so the record written by one build is understood by the next.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(FNV_PRIME)
    })
}

/// The build that runs: its version, its commit and an id that tells it from other builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    /// The package version (`0.0.0` today).
    pub version: String,
    /// The commit it was built from, when known.
    pub commit: Option<String>,
    /// `<version>+<commit>`, or `<version>+cl<16 hex digits of the changelog's hash>`.
    pub id: String,
}

impl BuildInfo {
    /// The build of `version` from `commit` (empty or `None` when unknown) with `changelog`.
    pub fn new(version: &str, commit: Option<&str>, changelog: &str) -> Self {
        let commit = commit.map(str::trim).filter(|c| !c.is_empty());
        let id = match commit {
            Some(c) => format!("{version}+{c}"),
            None => format!("{version}+cl{:016x}", fnv1a64(changelog.as_bytes())),
        };
        Self {
            version: version.to_owned(),
            commit: commit.map(str::to_owned),
            id,
        }
    }
}

/// The identity of a changelog entry: the hash of the start of its plain text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId(pub u64);

impl EntryId {
    /// 16 lowercase hex digits, as the record stores it.
    pub fn to_hex(self) -> String {
        format!("{:016x}", self.0)
    }

    /// Reads [`to_hex`](Self::to_hex)'s form; `None` for anything else.
    pub fn from_hex(s: &str) -> Option<Self> {
        parse_hash(s).map(Self)
    }
}

/// Reads 16 lowercase hex digits.
pub fn parse_hash(s: &str) -> Option<u64> {
    let hex = s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if hex {
        u64::from_str_radix(s, 16).ok()
    } else {
        None
    }
}

/// The changelog, read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReleaseNotes {
    /// In file order (newest first).
    pub releases: Vec<Release>,
}

/// One `## ` section of the changelog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// `Unreleased`, `0.1.0 - 2026-12-01` (brackets removed).
    pub title: String,
    /// Its `### ` groups in file order.
    pub groups: Vec<NotesGroup>,
}

/// One `### ` group of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesGroup {
    /// `Added`, `Changed`, `Fixed`; `Changes` for entries before any heading.
    pub heading: String,
    /// Its entries in file order (newest first).
    pub entries: Vec<NotesEntry>,
}

/// One top-level bullet of the changelog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesEntry {
    /// Its identity: survives edits further down the entry and a release cut.
    pub id: EntryId,
    /// The hash of the whole entry, whitespace collapsed.
    pub content: u64,
    /// The first paragraph, raw inline markdown, its lines joined with spaces.
    pub text: String,
    /// Nested bullets and further paragraphs.
    pub details: Vec<NotesDetail>,
}

/// What follows an entry's first paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotesDetail {
    /// A nested bullet, `depth` 1 for `  - `, 2 for `    - `.
    Bullet {
        /// How deep it is nested (at least 1).
        depth: u8,
        /// Its text, raw inline markdown.
        text: String,
    },
    /// A paragraph (or a fenced code block, verbatim).
    Paragraph(String),
}

impl NotesDetail {
    /// Its text.
    pub fn text(&self) -> &str {
        match self {
            Self::Bullet { text, .. } | Self::Paragraph(text) => text,
        }
    }
}

/// What the user has seen: the bridge's record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SeenNotes {
    /// The build that recorded it ([`BuildInfo::id`]).
    pub build: String,
    /// When, in milliseconds since the Unix epoch.
    pub recorded_at_ms: i64,
    /// Every entry of that build: identity to content hash.
    pub entries: BTreeMap<EntryId, u64>,
    /// What the dialog listed at the last update (the palette reopens it).
    pub last_shown: Vec<EntryId>,
}

impl SeenNotes {
    /// Equal but for when it was recorded.
    pub fn same_as(&self, other: &Self) -> bool {
        self.build == other.build
            && self.entries == other.entries
            && self.last_shown == other.last_shown
    }
}

/// Which entries a [`WhatsNewView`] lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatsNewMode {
    /// The entries new or changed since the record.
    New,
    /// The first entries of the newest release.
    Latest,
    /// The entries shown at the last update.
    LastShown,
}

/// An entry the dialog lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownEntry {
    /// The entry.
    pub entry: NotesEntry,
    /// It was seen before with other text.
    pub updated: bool,
}

/// A group the dialog lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownGroup {
    /// `Added`, or `0.1.0 · Added` when entries of several releases show.
    pub heading: String,
    /// Its entries in file order.
    pub entries: Vec<ShownEntry>,
}

/// What the dialog shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsNewView {
    /// Which entries these are.
    pub mode: WhatsNewMode,
    /// The groups, in file order.
    pub groups: Vec<ShownGroup>,
}

impl WhatsNewView {
    /// Nothing to list.
    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(|g| g.entries.is_empty())
    }

    /// The ids listed, in order.
    pub fn ids(&self) -> Vec<EntryId> {
        self.groups
            .iter()
            .flat_map(|g| g.entries.iter().map(|e| e.entry.id))
            .collect()
    }

    /// How many entries it lists.
    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.entries.len()).sum()
    }
}

/// An inline style of an entry's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineStyle {
    /// `**bold**`.
    Strong,
    /// `` `code` ``.
    Code,
}

// ---------------------------------------------------------------------------------- parsing

/// The entry being read.
#[derive(Debug, Default)]
struct EntryDraft {
    first: Vec<String>,
    details: Vec<NotesDetail>,
    /// Lines continue the last detail (else the first paragraph).
    in_detail: bool,
    /// A blank line came after the last text.
    blank: bool,
}

impl EntryDraft {
    fn push_text(&mut self, line: &str) {
        let line = line.trim();
        if self.blank {
            self.details.push(NotesDetail::Paragraph(line.to_owned()));
            self.in_detail = true;
            self.blank = false;
            return;
        }
        if self.in_detail
            && let Some(NotesDetail::Bullet { text, .. } | NotesDetail::Paragraph(text)) =
                self.details.last_mut()
        {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(line);
            return;
        }
        self.first.push(line.to_owned());
    }
}

/// The parser's position.
#[derive(Debug, Default)]
struct Parser {
    releases: Vec<Release>,
    entry: Option<EntryDraft>,
}

impl Parser {
    fn finish_entry(&mut self) {
        let Some(draft) = self.entry.take() else {
            return;
        };
        let text = draft.first.join(" ");
        let entry = Self::entry_of(text, draft.details);
        let Some(release) = self.releases.last_mut() else {
            return;
        };
        if release.groups.is_empty() {
            release.groups.push(NotesGroup {
                heading: "Changes".to_owned(),
                entries: Vec::new(),
            });
        }
        if let Some(group) = release.groups.last_mut() {
            group.entries.push(entry);
        }
    }

    fn entry_of(text: String, details: Vec<NotesDetail>) -> NotesEntry {
        let mut whole = text.clone();
        for d in &details {
            whole.push('\n');
            whole.push_str(d.text());
        }
        NotesEntry {
            id: EntryId(fnv1a64(identity_prefix(&text).as_bytes())),
            content: fnv1a64(normalise(&whole).as_bytes()),
            text,
            details,
        }
    }
}

/// The start of an entry's plain text that makes its identity.
fn identity_prefix(text: &str) -> String {
    normalise(&inline_runs(text).0)
        .chars()
        .take(IDENTITY_CHARS)
        .collect()
}

/// Gives entries with the same start distinct ids: `#1`, `#2`, ... added to the start, counted
/// from the bottom of the file. New entries go on top, so an older entry keeps its id when a
/// newer one with the same start is added above it.
fn number_duplicates(releases: &mut [Release]) {
    let mut seen: HashMap<u64, u32> = HashMap::new();
    let entries = releases
        .iter_mut()
        .rev()
        .flat_map(|r| r.groups.iter_mut().rev())
        .flat_map(|g| g.entries.iter_mut().rev());
    for entry in entries {
        let count = seen.entry(entry.id.0).or_insert(0);
        if *count > 0 {
            let prefix = identity_prefix(&entry.text);
            entry.id = EntryId(fnv1a64(format!("{prefix}#{count}").as_bytes()));
        }
        *count += 1;
    }
}

/// Collapses runs of white space to one space and trims.
fn normalise(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The width of the leading white space (a tab counts 4).
fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// The rest of a bullet line (`- x` or `* x`), `None` when it is not one.
fn bullet_text(s: &str) -> Option<&str> {
    for marker in ["- ", "* "] {
        if let Some(rest) = s.strip_prefix(marker) {
            return Some(rest);
        }
    }
    (s == "-" || s == "*").then_some("")
}

/// `[x]: url` at column 0.
fn is_link_reference(line: &str) -> bool {
    line.strip_prefix('[')
        .and_then(|rest| rest.find("]:").map(|i| i > 0))
        .unwrap_or(false)
}

/// A release title without brackets: `[0.1.0] - 2026-01-01` -> `0.1.0 - 2026-01-01`.
fn release_title(raw: &str) -> String {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let name = rest.get(..end).unwrap_or_default();
        let mut after = rest.get(end + 1..).unwrap_or_default();
        if let Some(link) = after.strip_prefix('(') {
            after = link.find(')').and_then(|i| link.get(i + 1..)).unwrap_or("");
        }
        return format!("{name}{after}").trim().to_owned();
    }
    raw.to_owned()
}

/// A fence line (```` ``` ```` or `~~~`), its marker.
fn fence_of(line: &str) -> Option<&'static str> {
    let t = line.trim_start();
    if t.starts_with("```") {
        Some("```")
    } else if t.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}

/// Reads a Keep a Changelog file: `## ` releases, `### ` groups, top-level `- ` entries with
/// their nested bullets and paragraphs. Lines before the first `## ` are ignored, as are link
/// reference definitions and HTML comments; CRLF is accepted. Every column-0 `- ` under a
/// release yields exactly one entry.
pub fn parse_changelog(text: &str) -> ReleaseNotes {
    let mut p = Parser::default();
    let mut lines = text.lines().map(|l| l.strip_suffix('\r').unwrap_or(l));
    while let Some(line) = lines.next() {
        if line.trim_start().starts_with("<!--") {
            let mut rest = line;
            while !rest.contains("-->") {
                match lines.next() {
                    Some(next) => rest = next,
                    None => break,
                }
            }
            continue;
        }
        if let Some(marker) = fence_of(line) {
            let mut block = Vec::new();
            for next in lines.by_ref() {
                let next = next.strip_suffix('\r').unwrap_or(next);
                if next.trim_start().starts_with(marker) {
                    break;
                }
                block.push(next.to_owned());
            }
            if let Some(entry) = p.entry.as_mut() {
                entry.details.push(NotesDetail::Paragraph(block.join("\n")));
                entry.in_detail = false;
                entry.blank = true;
            }
            continue;
        }
        if let Some(title) = line.strip_prefix("## ") {
            p.finish_entry();
            p.releases.push(Release {
                title: release_title(title),
                groups: Vec::new(),
            });
            continue;
        }
        if p.releases.is_empty() {
            continue;
        }
        if let Some(heading) = line.strip_prefix("### ") {
            p.finish_entry();
            if let Some(release) = p.releases.last_mut() {
                release.groups.push(NotesGroup {
                    heading: heading.trim().to_owned(),
                    entries: Vec::new(),
                });
            }
            continue;
        }
        if line.starts_with('#') {
            p.finish_entry();
            continue;
        }
        if line.trim().is_empty() {
            if let Some(entry) = p.entry.as_mut() {
                entry.blank = true;
            }
            continue;
        }
        let indent = indent_of(line);
        if indent == 0 {
            if let Some(rest) = bullet_text(line) {
                p.finish_entry();
                p.entry = Some(EntryDraft {
                    first: vec![rest.trim().to_owned()],
                    ..EntryDraft::default()
                });
                continue;
            }
            if is_link_reference(line) {
                p.finish_entry();
                continue;
            }
            match p.entry.as_mut() {
                // A lazy continuation line.
                Some(entry) if !entry.blank => entry.push_text(line),
                // A paragraph after the list ends the entry.
                Some(_) => p.finish_entry(),
                None => {}
            }
            continue;
        }
        let Some(entry) = p.entry.as_mut() else {
            continue;
        };
        if indent >= 2
            && let Some(rest) = bullet_text(line.trim_start())
        {
            let depth = u8::try_from((indent / 2).max(1)).unwrap_or(u8::MAX);
            entry.details.push(NotesDetail::Bullet {
                depth,
                text: rest.trim().to_owned(),
            });
            entry.in_detail = true;
            entry.blank = false;
            continue;
        }
        entry.push_text(line);
    }
    p.finish_entry();
    number_duplicates(&mut p.releases);
    ReleaseNotes {
        releases: p.releases,
    }
}

// ----------------------------------------------------------------------------------- views

/// Groups `picked` entries (in file order) by release and heading; headings name the release
/// when entries of several releases show.
fn grouped(
    mode: WhatsNewMode,
    notes: &ReleaseNotes,
    mut pick: impl FnMut(&NotesEntry) -> Option<bool>,
) -> WhatsNewView {
    let mut parts: Vec<(usize, ShownGroup)> = Vec::new();
    for (ri, release) in notes.releases.iter().enumerate() {
        for group in &release.groups {
            let entries: Vec<ShownEntry> = group
                .entries
                .iter()
                .filter_map(|e| {
                    pick(e).map(|updated| ShownEntry {
                        entry: e.clone(),
                        updated,
                    })
                })
                .collect();
            if entries.is_empty() {
                continue;
            }
            match parts
                .iter_mut()
                .find(|(r, g)| *r == ri && g.heading == group.heading)
            {
                Some((_, g)) => g.entries.extend(entries),
                None => parts.push((
                    ri,
                    ShownGroup {
                        heading: group.heading.clone(),
                        entries,
                    },
                )),
            }
        }
    }
    let several = parts.windows(2).any(|w| match w {
        [(a, _), (b, _)] => a != b,
        _ => false,
    });
    let groups = parts
        .into_iter()
        .map(|(ri, mut g)| {
            if several && let Some(release) = notes.releases.get(ri) {
                g.heading = format!("{} · {}", release.title, g.heading);
            }
            g
        })
        .collect();
    WhatsNewView { mode, groups }
}

/// The entries never seen (new) or seen with other text (updated), grouped in file order.
pub fn new_since(notes: &ReleaseNotes, seen: &SeenNotes) -> WhatsNewView {
    grouped(WhatsNewMode::New, notes, |e| {
        match seen.entries.get(&e.id) {
            None => Some(false),
            Some(content) if *content != e.content => Some(true),
            Some(_) => None,
        }
    })
}

/// The first `per_group` entries of each group of the newest release that has entries.
pub fn latest(notes: &ReleaseNotes, per_group: usize) -> WhatsNewView {
    let Some(release) = notes
        .releases
        .iter()
        .find(|r| r.groups.iter().any(|g| !g.entries.is_empty()))
    else {
        return WhatsNewView {
            mode: WhatsNewMode::Latest,
            groups: Vec::new(),
        };
    };
    let groups = release
        .groups
        .iter()
        .filter(|g| !g.entries.is_empty())
        .map(|g| ShownGroup {
            heading: g.heading.clone(),
            entries: g
                .entries
                .iter()
                .take(per_group)
                .map(|e| ShownEntry {
                    entry: e.clone(),
                    updated: false,
                })
                .collect(),
        })
        .collect();
    WhatsNewView {
        mode: WhatsNewMode::Latest,
        groups,
    }
}

/// The entries of `seen.last_shown` still in the changelog; `None` when none are.
pub fn last_shown(notes: &ReleaseNotes, seen: &SeenNotes) -> Option<WhatsNewView> {
    let view = grouped(WhatsNewMode::LastShown, notes, |e| {
        seen.last_shown.contains(&e.id).then_some(false)
    });
    (!view.is_empty()).then_some(view)
}

/// The record of having seen `notes` in `build`, `shown` being what the dialog listed: every
/// current entry (at most [`SEEN_MAX`], in file order).
pub fn record(
    notes: &ReleaseNotes,
    build: &BuildInfo,
    shown: &[EntryId],
    now_ms: i64,
) -> SeenNotes {
    let entries = notes
        .releases
        .iter()
        .flat_map(|r| r.groups.iter())
        .flat_map(|g| g.entries.iter())
        .take(SEEN_MAX)
        .map(|e| (e.id, e.content))
        .collect();
    SeenNotes {
        build: build.id.clone(),
        recorded_at_ms: now_ms,
        entries,
        last_shown: shown.iter().copied().take(SEEN_MAX).collect(),
    }
}

// ------------------------------------------------------------------------------ inline text

/// The run of `ch` starting at byte `at` of `s`, in bytes.
fn run_len(s: &str, at: usize, ch: u8) -> usize {
    s.as_bytes()
        .get(at..)
        .map_or(0, |b| b.iter().take_while(|c| **c == ch).count())
}

/// Where a run of exactly `n` backticks starts in `s` after byte `from`.
fn closing_ticks(s: &str, from: usize, n: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'`') {
            let len = run_len(s, i, b'`');
            if len == n {
                return Some(i);
            }
            i += len;
        } else {
            i += 1;
        }
    }
    None
}

/// Where `marker` closes after byte `from`, skipping code spans and escapes.
fn closing_marker(s: &str, from: usize, marker: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        match bytes.get(i) {
            Some(b'\\') => i += 2,
            Some(b'`') => {
                let n = run_len(s, i, b'`');
                i = closing_ticks(s, i + n, n).map_or(i + n, |end| end + n);
            }
            _ => {
                if s.get(i..).is_some_and(|rest| rest.starts_with(marker)) {
                    return Some(i);
                }
                i += 1;
            }
        }
    }
    None
}

/// A link `[label](target)` starting at byte `at` (the `[`): the label's range and the byte
/// after the `)`.
fn link_at(s: &str, at: usize) -> Option<(Range<usize>, usize)> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = at;
    let close = loop {
        match bytes.get(i)? {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break i;
                }
            }
            _ => {}
        }
        i += 1;
    };
    if bytes.get(close + 1) != Some(&b'(') {
        return None;
    }
    let end = s.get(close + 2..)?.find(')')? + close + 2;
    Some((at + 1..close, end + 1))
}

/// Writes the plain text of `s` to `out` and its styled ranges (sorted, not overlapping) to
/// `runs`.
fn render(s: &str, out: &mut String, runs: &mut Vec<(Range<usize>, InlineStyle)>) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = s.get(i..).unwrap_or_default();
        match bytes.get(i) {
            Some(b'\\') => {
                let next = rest.chars().nth(1);
                match next {
                    Some(c) if c.is_ascii_punctuation() => {
                        out.push(c);
                        i += 2;
                    }
                    _ => {
                        out.push('\\');
                        i += 1;
                    }
                }
            }
            Some(b'`') => {
                let n = run_len(s, i, b'`');
                if let Some(end) = closing_ticks(s, i + n, n) {
                    let mut code = s.get(i + n..end).unwrap_or_default();
                    if code.len() >= 2 && code.starts_with(' ') && code.ends_with(' ') {
                        code = code.get(1..code.len() - 1).unwrap_or(code);
                    }
                    let start = out.len();
                    out.push_str(code);
                    if out.len() > start {
                        runs.push((start..out.len(), InlineStyle::Code));
                    }
                    i = end + n;
                } else {
                    out.push_str(s.get(i..i + n).unwrap_or_default());
                    i += n;
                }
            }
            Some(b'*' | b'_') if rest.starts_with("**") || rest.starts_with("__") => {
                let marker = rest.get(..2).unwrap_or("**");
                match closing_marker(s, i + 2, marker) {
                    Some(end) if end > i + 2 => {
                        let start = out.len();
                        let mut inner = Vec::new();
                        render(s.get(i + 2..end).unwrap_or_default(), out, &mut inner);
                        strong_around(start, out.len(), inner, runs);
                        i = end + 2;
                    }
                    _ => {
                        out.push_str(marker);
                        i += 2;
                    }
                }
            }
            Some(b'[') => {
                if let Some((label, after)) = link_at(s, i) {
                    render(s.get(label).unwrap_or_default(), out, runs);
                    i = after;
                } else {
                    out.push('[');
                    i += 1;
                }
            }
            _ => {
                let c = rest.chars().next().unwrap_or(' ');
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
}

/// Bold over `start..end` around the `inner` ranges (code inside bold stays code).
fn strong_around(
    start: usize,
    end: usize,
    inner: Vec<(Range<usize>, InlineStyle)>,
    runs: &mut Vec<(Range<usize>, InlineStyle)>,
) {
    let mut at = start;
    for (range, style) in inner {
        if style == InlineStyle::Strong {
            continue;
        }
        if range.start > at {
            runs.push((at..range.start, InlineStyle::Strong));
        }
        at = range.end;
        runs.push((range, style));
    }
    if end > at {
        runs.push((at..end, InlineStyle::Strong));
    }
}

/// The plain text of an entry's inline markdown and its styled byte ranges (sorted, not
/// overlapping, on UTF-8 boundaries): `**`/`__` pairs become [`InlineStyle::Strong`], backtick
/// spans [`InlineStyle::Code`] (their content verbatim), `[label](target)` its label (the
/// targets are repository paths, not links), `\`-escaped characters stay literal; an unpaired
/// marker stays text.
pub fn inline_runs(text: &str) -> (String, Vec<(Range<usize>, InlineStyle)>) {
    let mut out = String::with_capacity(text.len());
    let mut runs = Vec::new();
    render(text, &mut out, &mut runs);
    (out, runs)
}

#[cfg(test)]
mod tests;
