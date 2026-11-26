//! "What's new in Gitaverse" (Rust addition, F-148): the release notes built into the binary,
//! written for people who use the app, read into updates and notes, and compared with what the
//! user last saw.
//!
//! The notes file (`crates/gitaverse-desktop/whats-new.md`) is Markdown: `## ` sections name an
//! update (newest first), `### New: Title`, `### Improved: Title` or `### Fixed: Title` start a
//! note, a one-line HTML comment after it holds its settings (`<!-- id: some-words; show:
//! shortcuts; icon: bolt; rev: 2; platform: macos -->`) and one or two plain sentences follow.
//! Each note is
//! matched by its explicit `id` ([`note_id`]), so rewording it does not show it again; raising
//! its `rev` changes its content hash ([`note_content`]) and shows it again, marked "Updated".
//!
//! [`parse_release_notes`] is lenient: it drops a note it cannot use and never fails.
//! [`lint_release_notes`] is strict: the desktop's tests fail on any problem it reports, so the
//! file that ships is always well formed and free of developer terms ([`DEVELOPER_WORDS`]).
//!
//! Pure: no I/O. The desktop embeds the notes and the commit at build time and hands them to
//! [`AppStore::set_release_notes`](crate::AppStore::set_release_notes); the bridge keeps the
//! record ([`SeenNotes`]) in the app state.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use crate::state::{AppState, TabKind};

/// How many notes of each kind the "latest" view lists.
pub const LATEST_PER_GROUP: usize = 5;
/// The most notes a record keeps (and lists as last shown).
pub const SEEN_MAX: usize = 5000;
/// The dialog's title.
pub const WHATS_NEW_TITLE: &str = "What's new in Gitaverse";
/// The longest title a note may have, in characters.
pub const NOTE_TITLE_MAX: usize = 60;
/// The longest text a note may have, in characters (without markup).
pub const NOTE_TEXT_MAX: usize = 300;
/// The most sentences a note's text may have.
pub const NOTE_SENTENCES_MAX: usize = 2;
/// The longest id a note may have, in characters.
pub const NOTE_ID_MAX: usize = 48;
/// The shortest id a note may have, in characters.
const NOTE_ID_MIN: usize = 3;
/// Words that belong to developers, not to the people who use the app: the lint rejects a note
/// that contains any of them (ignoring case).
pub const DEVELOPER_WORDS: [&str; 13] = [
    "`",
    "crate",
    "cargo",
    "xtask",
    "GitBridge",
    "gitaverse-",
    "gitaverse_",
    "::",
    ".rs",
    "ADR-",
    "appstate",
    "schema",
    "](",
];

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
    /// `<version>+<commit>`, or `<version>+rn<16 hex digits of the release notes' hash>`.
    pub id: String,
}

impl BuildInfo {
    /// The build of `version` from `commit` (empty or `None` when unknown) with the release
    /// notes `notes`.
    pub fn new(version: &str, commit: Option<&str>, notes: &str) -> Self {
        let commit = commit.map(str::trim).filter(|c| !c.is_empty());
        let id = match commit {
            Some(c) => format!("{version}+{c}"),
            None => format!("{version}+rn{:016x}", fnv1a64(notes.as_bytes())),
        };
        Self {
            version: version.to_owned(),
            commit: commit.map(str::to_owned),
            id,
        }
    }
}

/// The identity of a note: the hash of its explicit id ([`note_id`]).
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

/// The identity of the note whose `id` setting is `key`.
pub fn note_id(key: &str) -> EntryId {
    EntryId(fnv1a64(format!("note:{key}").as_bytes()))
}

/// The content hash of the note `key` at revision `rev`: rewording a note keeps it, raising
/// `rev` changes it.
pub fn note_content(key: &str, rev: u32) -> u64 {
    fnv1a64(format!("note:{key}#{rev}").as_bytes())
}

/// What a note brings: the dialog's groups, always in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoteKind {
    /// Something the user could not do before.
    New,
    /// Something that works better.
    Improved,
    /// Something that was broken.
    Fixed,
}

impl NoteKind {
    /// Every kind, in the dialog's order.
    pub const ALL: [Self; 3] = [Self::New, Self::Improved, Self::Fixed];

    /// `New`, `Improved` or `Fixed`: the heading of its group and its word in the notes file.
    pub const fn label(self) -> &'static str {
        match self {
            Self::New => "New",
            Self::Improved => "Improved",
            Self::Fixed => "Fixed",
        }
    }

    /// Reads [`label`](Self::label)'s form exactly.
    pub fn from_label(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.label() == s)
    }

    /// The icon a note of this kind shows when it names none (a name of the theme's icon set).
    pub const fn default_icon(self) -> &'static str {
        match self {
            Self::New => "auto_awesome",
            Self::Improved => "bolt",
            Self::Fixed => "check_circle",
        }
    }

    /// Its place in [`ALL`](Self::ALL).
    const fn index(self) -> usize {
        match self {
            Self::New => 0,
            Self::Improved => 1,
            Self::Fixed => 2,
        }
    }
}

/// What a note's "Show me" button opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShowMe {
    /// The keyboard shortcut sheet.
    Shortcuts,
    /// "Profile and git identity".
    Profile,
    /// The active repository's or folder's Imagination tab.
    Imagination,
    /// "Initialize git repository" for the active folder.
    InitGit,
    /// "Claude analysis settings".
    AnalysisSettings,
}

impl ShowMe {
    /// Every action.
    pub const ALL: [Self; 5] = [
        Self::Shortcuts,
        Self::Profile,
        Self::Imagination,
        Self::InitGit,
        Self::AnalysisSettings,
    ];

    /// Its value of the `show` setting.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Shortcuts => "shortcuts",
            Self::Profile => "profile",
            Self::Imagination => "imagination",
            Self::InitGit => "init-git",
            Self::AnalysisSettings => "analysis-settings",
        }
    }

    /// Reads [`key`](Self::key)'s form exactly.
    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == s)
    }

    /// The label of its button, saying where it goes.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shortcuts => "See all shortcuts",
            Self::Profile => "Edit your profile",
            Self::Imagination => "Open Imagination",
            Self::InitGit => "Initialize git",
            Self::AnalysisSettings => "Open analysis settings",
        }
    }

    /// The action can do something right now. Imagination needs a repository, folder or
    /// Imagination tab (on an Imagination tab "Show me" only closes the dialog: the tab is
    /// already there); "Initialize git repository" needs a folder tab or an Imagination tab
    /// without git (the palette's test without the start screen, where it would ask for a
    /// folder first). The others always can.
    pub fn available(self, s: &AppState) -> bool {
        match self {
            Self::Shortcuts | Self::Profile | Self::AnalysisSettings => true,
            Self::Imagination => s.active_tab().is_some_and(|t| {
                matches!(
                    t.kind,
                    TabKind::Repo | TabKind::Folder | TabKind::Imagination
                )
            }),
            Self::InitGit => s.active_tab().is_some_and(|t| match t.kind {
                TabKind::Folder => true,
                TabKind::Imagination => !s.imagination_git(t).has_git(),
                TabKind::Repo | TabKind::Loading | TabKind::Start => false,
            }),
        }
    }
}

/// The only system a note is for (its `platform` setting); a note without one is for all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotePlatform {
    /// Linux.
    Linux,
    /// macOS.
    Macos,
    /// Windows.
    Windows,
}

impl NotePlatform {
    /// Every system.
    pub const ALL: [Self; 3] = [Self::Linux, Self::Macos, Self::Windows];

    /// Its value of the `platform` setting, as `std::env::consts::OS` names it.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
            Self::Windows => "windows",
        }
    }

    /// Reads [`key`](Self::key)'s form exactly.
    pub fn from_key(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == s)
    }
}

/// One note of the release notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNote {
    /// Its identity ([`note_id`] of `key`).
    pub id: EntryId,
    /// Its `id` setting, as written.
    pub key: String,
    /// Its `rev` setting (1 when unset).
    pub rev: u32,
    /// Its content hash ([`note_content`] of `key` and `rev`).
    pub content: u64,
    /// Its group.
    pub kind: NoteKind,
    /// Its title, plain text.
    pub title: String,
    /// One or two sentences; `**bold**` is the only markup.
    pub text: String,
    /// What its "Show me" button opens, if it has one.
    pub show: Option<ShowMe>,
    /// The name of its icon in the theme's icon set, when it names one.
    pub icon: Option<String>,
    /// The only system it is for, when it names one.
    pub platform: Option<NotePlatform>,
}

/// One `## ` section of the release notes: an update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesUpdate {
    /// Its name (a month, for example `November 2026`).
    pub title: String,
    /// Its notes in file order.
    pub notes: Vec<ReleaseNote>,
}

/// The release notes, read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReleaseNotes {
    /// The updates in file order (newest first).
    pub updates: Vec<NotesUpdate>,
}

impl ReleaseNotes {
    /// Every note in file order.
    pub fn notes(&self) -> impl Iterator<Item = &ReleaseNote> {
        self.updates.iter().flat_map(|u| u.notes.iter())
    }

    /// No notes at all.
    pub fn is_empty(&self) -> bool {
        self.notes().next().is_none()
    }

    /// The notes for the system `os` (as `std::env::consts::OS` names it): those without a
    /// `platform` setting and those for `os`. The updates stay, even when one is left empty.
    #[must_use]
    pub fn for_os(&self, os: &str) -> Self {
        let updates = self
            .updates
            .iter()
            .map(|u| NotesUpdate {
                title: u.title.clone(),
                notes: u
                    .notes
                    .iter()
                    .filter(|n| n.platform.is_none_or(|p| p.key() == os))
                    .cloned()
                    .collect(),
            })
            .collect();
        Self { updates }
    }
}

/// What the user has seen: the bridge's record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SeenNotes {
    /// The build that recorded it ([`BuildInfo::id`]).
    pub build: String,
    /// When, in milliseconds since the Unix epoch.
    pub recorded_at_ms: i64,
    /// Every note of that build: identity to content hash.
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

/// Which notes a [`WhatsNewView`] lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatsNewMode {
    /// The notes new or changed since the record.
    New,
    /// The first notes of the newest update.
    Latest,
    /// The notes shown at the last update.
    LastShown,
}

/// A note the dialog lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownEntry {
    /// The note.
    pub note: ReleaseNote,
    /// It was seen before at another revision.
    pub updated: bool,
}

/// A group the dialog lists: the notes of one kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownGroup {
    /// Their kind.
    pub kind: NoteKind,
    /// The group's heading ([`NoteKind::label`]).
    pub heading: &'static str,
    /// Its notes in file order.
    pub entries: Vec<ShownEntry>,
}

/// What the dialog shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsNewView {
    /// Which notes these are.
    pub mode: WhatsNewMode,
    /// The groups, in [`NoteKind::ALL`] order, without empty ones.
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
            .flat_map(|g| g.entries.iter().map(|e| e.note.id))
            .collect()
    }

    /// How many notes it lists.
    pub fn len(&self) -> usize {
        self.groups.iter().map(|g| g.entries.len()).sum()
    }
}

/// An inline style of a note's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineStyle {
    /// `**bold**`.
    Strong,
    /// `` `code` `` (the lint keeps it out of the notes file).
    Code,
}

// ------------------------------------------------------------------------------------ scan

/// Where a note's settings comment is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SettingsLine {
    /// The line after the heading is not a comment.
    Missing,
    /// A comment that spans several lines, starting at this line.
    MultiLine(usize),
    /// A one-line comment: its line and what is between `<!--` and `-->`.
    Line(usize, String),
}

/// A note as written, before it is checked.
#[derive(Debug, Clone)]
struct Draft {
    /// The heading's line (1-based).
    line: usize,
    /// What follows `### `.
    heading: String,
    /// The `## ` section it is in.
    update: Option<usize>,
    settings: SettingsLine,
    /// The text's lines, trimmed, and the line of the first.
    body: Vec<String>,
    body_line: usize,
}

/// A `## ` section as written.
#[derive(Debug, Clone)]
struct Section {
    line: usize,
    title: String,
    notes: usize,
}

/// The notes file split into sections and drafts.
#[derive(Debug, Default)]
struct Scan {
    sections: Vec<Section>,
    drafts: Vec<Draft>,
}

/// Splits the file: `# ` lines and comments (but a note's settings line) are skipped; CRLF is
/// accepted.
fn scan(text: &str) -> Scan {
    let mut out = Scan::default();
    let mut draft: Option<Draft> = None;
    // The draft still waits for its settings line (the next non-blank line).
    let mut awaiting = false;
    let mut in_comment = false;
    for (i, raw) in text.lines().enumerate() {
        let line_no = i + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let trimmed = line.trim();
        if in_comment {
            if trimmed.contains("-->") {
                in_comment = false;
            }
            continue;
        }
        if let Some(heading) = line.strip_prefix("### ") {
            out.drafts.extend(draft.take());
            if let Some(s) = out.sections.last_mut() {
                s.notes += 1;
            }
            draft = Some(Draft {
                line: line_no,
                heading: heading.trim().to_owned(),
                update: out.sections.len().checked_sub(1),
                settings: SettingsLine::Missing,
                body: Vec::new(),
                body_line: line_no,
            });
            awaiting = true;
            continue;
        }
        if let Some(title) = line.strip_prefix("## ") {
            out.drafts.extend(draft.take());
            out.sections.push(Section {
                line: line_no,
                title: title.trim().to_owned(),
                notes: 0,
            });
            awaiting = false;
            continue;
        }
        if line.starts_with('#') {
            // The file's title (and any other heading) is not part of a note.
            out.drafts.extend(draft.take());
            awaiting = false;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("<!--") {
            let one_line = rest.strip_suffix("-->");
            if awaiting && let Some(d) = draft.as_mut() {
                d.settings = match one_line {
                    Some(inner) => SettingsLine::Line(line_no, inner.trim().to_owned()),
                    None => SettingsLine::MultiLine(line_no),
                };
            }
            awaiting = false;
            if !rest.contains("-->") {
                in_comment = true;
            }
            continue;
        }
        awaiting = false;
        if let Some(d) = draft.as_mut() {
            if d.body.is_empty() {
                d.body_line = line_no;
            }
            d.body.push(trimmed.to_owned());
        }
    }
    out.drafts.extend(draft);
    out
}

/// One `key: value` of a settings line, or the part without `: `.
fn settings_parts(inner: &str) -> impl Iterator<Item = Result<(&str, &str), &str>> {
    inner
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once(": ") {
            Some((k, v)) => Ok((k.trim(), v.trim())),
            None => Err(p),
        })
}

/// The settings a note knows.
const SETTING_KEYS: [&str; 5] = ["id", "show", "icon", "rev", "platform"];

/// `[a-z0-9-]`, 3 to [`NOTE_ID_MAX`] characters.
fn valid_id(id: &str) -> bool {
    (NOTE_ID_MIN..=NOTE_ID_MAX).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A positive integer.
fn parse_rev(s: &str) -> Option<u32> {
    s.parse::<u32>().ok().filter(|r| *r > 0)
}

/// `Kind: Title` split; `None` without a `:`.
fn kind_and_title(heading: &str) -> Option<(&str, &str)> {
    heading.split_once(':').map(|(k, t)| (k.trim(), t.trim()))
}

/// How many sentences `text` has: a `.`, `!` or `?` followed by white space or the end.
fn sentences(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    chars
        .iter()
        .enumerate()
        .filter(|(i, c)| {
            matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|next| next.is_whitespace())
        })
        .count()
}

/// The first developer word in `text`, ignoring case.
fn developer_word(text: &str) -> Option<&'static str> {
    let lower = text.to_lowercase();
    DEVELOPER_WORDS
        .into_iter()
        .find(|w| lower.contains(&w.to_lowercase()))
}

// ----------------------------------------------------------------------------------- parse

/// The note a draft makes, when it is usable.
fn note_of(d: &Draft) -> Option<ReleaseNote> {
    let (kind, title) = kind_and_title(&d.heading)?;
    let kind = NoteKind::from_label(kind)?;
    if title.is_empty() {
        return None;
    }
    let SettingsLine::Line(_, inner) = &d.settings else {
        return None;
    };
    let (mut key, mut show, mut icon, mut rev, mut platform) = (None, None, None, 1, Ok(None));
    for (k, v) in settings_parts(inner).flatten() {
        match k {
            "id" => key = Some(v),
            "show" => show = ShowMe::from_key(v),
            "icon" => icon = (!v.is_empty()).then(|| v.to_owned()),
            "rev" => rev = parse_rev(v).unwrap_or(1),
            "platform" => platform = NotePlatform::from_key(v).map(Some).ok_or(()),
            _ => {}
        }
    }
    // A note for a system this build does not know is for none.
    let platform = platform.ok()?;
    let key = key.filter(|k| valid_id(k))?;
    Some(ReleaseNote {
        id: note_id(key),
        key: key.to_owned(),
        rev,
        content: note_content(key, rev),
        kind,
        title: title.to_owned(),
        text: d.body.join(" "),
        show,
        icon,
        platform,
    })
}

/// Reads the release notes: `## ` updates and their `### Kind: Title` notes with their settings
/// and text. Lenient: a note without a usable id, with an unknown kind, platform or an empty
/// title, before any `## `, or with an id already used above (the newer one wins) is left out;
/// nothing fails. [`ReleaseNotes::for_os`] then keeps the notes for one system.
pub fn parse_release_notes(text: &str) -> ReleaseNotes {
    let scanned = scan(text);
    let mut updates: Vec<NotesUpdate> = scanned
        .sections
        .iter()
        .map(|s| NotesUpdate {
            title: s.title.clone(),
            notes: Vec::new(),
        })
        .collect();
    let mut seen = HashSet::new();
    for d in &scanned.drafts {
        let Some(update) = d.update.and_then(|u| updates.get_mut(u)) else {
            continue;
        };
        let Some(note) = note_of(d) else { continue };
        if seen.insert(note.id) {
            update.notes.push(note);
        }
    }
    ReleaseNotes { updates }
}

// ------------------------------------------------------------------------------------ lint

/// A problem the lint found in the notes file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesProblem {
    /// Its line (1-based).
    pub line: usize,
    /// What is wrong, in a sentence.
    pub message: String,
}

impl std::fmt::Display for NotesProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

/// Checks the notes file against its rules (see the comment at its top): every note sits under
/// a `## ` section, has a known kind, a title of at most [`NOTE_TITLE_MAX`] characters, a
/// one-line settings comment with known keys, a unique well-formed `id`, a known `show` and
/// `platform`, a positive `rev`, and one or two sentences of at most [`NOTE_TEXT_MAX`] characters without
/// developer terms; no `## ` section is empty. One problem per violation, in file order.
pub fn lint_release_notes(text: &str) -> Vec<NotesProblem> {
    let scanned = scan(text);
    let mut problems = Vec::new();
    let mut report = |line: usize, message: String| problems.push(NotesProblem { line, message });
    for s in &scanned.sections {
        if s.title.is_empty() {
            report(s.line, "the section has no name".to_owned());
        }
        if s.notes == 0 {
            report(s.line, format!("the section \"{}\" has no notes", s.title));
        }
    }
    let mut ids: HashSet<String> = HashSet::new();
    for d in &scanned.drafts {
        if d.update.is_none() {
            report(
                d.line,
                "the note comes before any \"## \" section".to_owned(),
            );
        }
        let title = if let Some((kind, title)) = kind_and_title(&d.heading) {
            if NoteKind::from_label(kind).is_none() {
                report(
                    d.line,
                    format!("unknown kind \"{kind}\" (use New, Improved or Fixed)"),
                );
            }
            title
        } else {
            report(
                d.line,
                "the heading has no kind (write \"### New: Title\")".to_owned(),
            );
            d.heading.as_str()
        };
        let title_chars = title.chars().count();
        if title.is_empty() {
            report(d.line, "the note has no title".to_owned());
        } else if title_chars > NOTE_TITLE_MAX {
            report(
                d.line,
                format!("the title has {title_chars} characters (at most {NOTE_TITLE_MAX})"),
            );
        }
        if let Some(word) = developer_word(title) {
            report(
                d.line,
                format!("the title uses the developer term \"{word}\""),
            );
        }
        let mut has_id = false;
        match &d.settings {
            SettingsLine::Missing => report(
                d.line,
                "the settings comment (<!-- id: ... -->) must follow the heading".to_owned(),
            ),
            SettingsLine::MultiLine(line) => report(
                *line,
                "the settings comment must fit on one line".to_owned(),
            ),
            SettingsLine::Line(line, inner) => {
                for part in settings_parts(inner) {
                    match part {
                        Err(p) => report(
                            *line,
                            format!("the setting \"{p}\" has no \": \" (write \"key: value\")"),
                        ),
                        Ok((k, v)) => match k {
                            "id" => {
                                has_id = true;
                                if !valid_id(v) {
                                    report(
                                        *line,
                                        format!(
                                            "the id \"{v}\" must be {NOTE_ID_MIN} to \
                                             {NOTE_ID_MAX} lowercase letters, digits or hyphens"
                                        ),
                                    );
                                } else if !ids.insert(v.to_owned()) {
                                    report(*line, format!("the id \"{v}\" is used twice"));
                                }
                            }
                            "show" if ShowMe::from_key(v).is_none() => {
                                let known: Vec<&str> =
                                    ShowMe::ALL.iter().map(|a| a.key()).collect();
                                report(
                                    *line,
                                    format!("unknown show \"{v}\" (use {})", known.join(", ")),
                                );
                            }
                            "platform" if NotePlatform::from_key(v).is_none() => {
                                let known: Vec<&str> =
                                    NotePlatform::ALL.iter().map(|p| p.key()).collect();
                                report(
                                    *line,
                                    format!("unknown platform \"{v}\" (use {})", known.join(", ")),
                                );
                            }
                            "rev" if parse_rev(v).is_none() => report(
                                *line,
                                format!("the rev \"{v}\" must be a positive whole number"),
                            ),
                            k if !SETTING_KEYS.contains(&k) => {
                                report(*line, format!("unknown setting \"{k}\""));
                            }
                            _ => {}
                        },
                    }
                }
                if !has_id {
                    report(*line, "the note has no id".to_owned());
                }
            }
        }
        let body = d.body.join(" ");
        let plain = inline_runs(&body).0;
        let chars = plain.chars().count();
        let count = sentences(&plain);
        if plain.is_empty() {
            report(d.line, "the note has no text".to_owned());
        } else {
            if chars > NOTE_TEXT_MAX {
                report(
                    d.body_line,
                    format!("the text has {chars} characters (at most {NOTE_TEXT_MAX})"),
                );
            }
            if count > NOTE_SENTENCES_MAX {
                report(
                    d.body_line,
                    format!("the text has {count} sentences (at most {NOTE_SENTENCES_MAX})"),
                );
            }
        }
        if let Some(word) = developer_word(&body) {
            report(
                d.body_line,
                format!("the text uses the developer term \"{word}\""),
            );
        }
    }
    problems
}

// ----------------------------------------------------------------------------------- views

/// Groups the `picked` notes (`Some(updated)`) by kind, in [`NoteKind::ALL`] order and file
/// order inside each kind; empty groups are left out.
fn grouped(
    mode: WhatsNewMode,
    notes: &ReleaseNotes,
    mut pick: impl FnMut(&ReleaseNote) -> Option<bool>,
) -> WhatsNewView {
    let mut groups = NoteKind::ALL.map(|kind| ShownGroup {
        kind,
        heading: kind.label(),
        entries: Vec::new(),
    });
    for note in notes.notes() {
        if let Some(updated) = pick(note)
            && let Some(g) = groups.get_mut(note.kind.index())
        {
            g.entries.push(ShownEntry {
                note: note.clone(),
                updated,
            });
        }
    }
    WhatsNewView {
        mode,
        groups: groups
            .into_iter()
            .filter(|g| !g.entries.is_empty())
            .collect(),
    }
}

/// The notes never seen (new) or seen at another revision (updated), grouped by kind.
pub fn new_since(notes: &ReleaseNotes, seen: &SeenNotes) -> WhatsNewView {
    grouped(WhatsNewMode::New, notes, |n| {
        match seen.entries.get(&n.id) {
            None => Some(false),
            Some(content) if *content != n.content => Some(true),
            Some(_) => None,
        }
    })
}

/// The first `per_kind` notes of each kind of the newest update that has notes.
pub fn latest(notes: &ReleaseNotes, per_kind: usize) -> WhatsNewView {
    let newest = notes.updates.iter().find(|u| !u.notes.is_empty());
    let mut taken = [0usize; 3];
    let only = ReleaseNotes {
        updates: newest.cloned().into_iter().collect(),
    };
    grouped(WhatsNewMode::Latest, &only, |n| {
        let count = taken.get_mut(n.kind.index())?;
        (*count < per_kind).then(|| {
            *count += 1;
            false
        })
    })
}

/// The notes of `seen.last_shown` still in the release notes; `None` when none are.
pub fn last_shown(notes: &ReleaseNotes, seen: &SeenNotes) -> Option<WhatsNewView> {
    let view = grouped(WhatsNewMode::LastShown, notes, |n| {
        seen.last_shown.contains(&n.id).then_some(false)
    });
    (!view.is_empty()).then_some(view)
}

/// The record of having seen `notes` in `build`, `shown` being what the dialog listed: every
/// current note (at most [`SEEN_MAX`], in file order).
pub fn record(
    notes: &ReleaseNotes,
    build: &BuildInfo,
    shown: &[EntryId],
    now_ms: i64,
) -> SeenNotes {
    let entries = notes
        .notes()
        .take(SEEN_MAX)
        .map(|n| (n.id, n.content))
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

/// The plain text of a note's inline markdown and its styled byte ranges (sorted, not
/// overlapping, on UTF-8 boundaries): `**`/`__` pairs become [`InlineStyle::Strong`], backtick
/// spans [`InlineStyle::Code`] (their content verbatim), `[label](target)` its label,
/// `\`-escaped characters stay literal; an unpaired marker stays text. The notes file uses only
/// bold; the rest keeps a stray mark readable.
pub fn inline_runs(text: &str) -> (String, Vec<(Range<usize>, InlineStyle)>) {
    let mut out = String::with_capacity(text.len());
    let mut runs = Vec::new();
    render(text, &mut out, &mut runs);
    (out, runs)
}

#[cfg(test)]
mod tests;
