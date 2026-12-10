//! Stable element ids: `<prefix>:<key>`, built only from an element's natural key.
//!
//! A key is made of parts joined with `#`. Each part keeps the characters `[A-Za-z0-9._/@+-]`
//! and has every other byte percent-encoded (`%XX`, upper-case hex), so a part never holds `#`,
//! `:`, `>`, `%` (except as the escape) or `~`. A relation's key is the exception by
//! construction: it is two whole ids joined by `->`, so it also holds `:` and `>`. A key longer
//! than [`MAX_KEY_LEN`] characters is cut at [`CUT_KEY_LEN`] and gets `~` plus the 8 hex digits
//! of the FNV-1a hash of the whole key. Ids never come from a counter or from detection order, so
//! the same repository always gives the same ids.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};

use crate::model::RelationKind;

/// The longest key that is kept whole.
pub const MAX_KEY_LEN: usize = 160;

/// Where a longer key is cut, before `~` and its hash.
pub const CUT_KEY_LEN: usize = 120;

/// What an [`ElementId`] names, read from its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ElementKind {
    /// The repository as one box (`sys:`).
    System,
    /// Who starts things (`act:`).
    Actor,
    /// A system the repository talks to and does not deploy (`ext:`).
    External,
    /// A deployable unit or a declared data store (`ctr:`).
    Container,
    /// A package or module of a container (`cmp:`).
    Component,
    /// A table or model of the data model (`ent:`).
    Entity,
    /// A typed arrow between two elements (`rel:`).
    Relation,
    /// A place where things run (`env:`).
    Environment,
    /// A CI/CD workflow (`pipe:`).
    Pipeline,
    /// A job of a pipeline (`job:`).
    Job,
    /// A runtime or deploy flow (`flow:`).
    Flow,
    /// The name of a configuration variable (`cfg:`).
    ConfigKey,
}

impl ElementKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 12] = [
        Self::System,
        Self::Actor,
        Self::External,
        Self::Container,
        Self::Component,
        Self::Entity,
        Self::Relation,
        Self::Environment,
        Self::Pipeline,
        Self::Job,
        Self::Flow,
        Self::ConfigKey,
    ];

    /// The id prefix, without its colon.
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::System => "sys",
            Self::Actor => "act",
            Self::External => "ext",
            Self::Container => "ctr",
            Self::Component => "cmp",
            Self::Entity => "ent",
            Self::Relation => "rel",
            Self::Environment => "env",
            Self::Pipeline => "pipe",
            Self::Job => "job",
            Self::Flow => "flow",
            Self::ConfigKey => "cfg",
        }
    }

    /// The kind of a prefix (without its colon).
    pub fn from_prefix(prefix: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.prefix() == prefix)
    }
}

/// The id of an element of the model: a known prefix, a colon and a non-empty key.
///
/// Built by the constructors below (one per element kind) or by [`ElementId::parse`]; ordered
/// and compared as its text. Serialised as a plain string; deserialising checks it with
/// [`ElementId::parse`].
#[derive(Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct ElementId(Arc<str>);

impl ElementId {
    /// Checks `text` against the id rules: a known prefix, `:` and a non-empty key whose
    /// characters are those of a part plus `#` (between parts), `%XX` escapes and an optional
    /// `~` with 8 hex digits at the end of a cut key; a relation's key is `<id>-><id>#<kind>…`
    /// (two whole ids), unless it was cut.
    pub fn parse(text: &str) -> Option<Self> {
        let (prefix, key) = text.split_once(':')?;
        let kind = ElementKind::from_prefix(prefix)?;
        valid_key(kind, key).then(|| Self(Arc::from(text)))
    }

    /// `sys:system`, the one system of a model.
    pub fn system() -> Self {
        Self::build(ElementKind::System, &["system"])
    }

    /// `act:<role>`: `user`, `developer`, `operator`, `scheduler`.
    pub fn actor(role: &str) -> Self {
        Self::build(ElementKind::Actor, &[role])
    }

    /// `ext:<catalogue id>`, an external system the catalogue knows (`ext:stripe`).
    pub fn external_product(catalogue_id: &str) -> Self {
        Self::build(ElementKind::External, &[catalogue_id])
    }

    /// `ext:host/<hostname>`, an external system known only by its host name.
    pub fn external_host(hostname: &str) -> Self {
        Self::build(ElementKind::External, &[&format!("host/{hostname}")])
    }

    /// `ctr:<root dir>#<name>` for a container with source (`ctr:services/api#api`), or
    /// `ctr:<definition>#<name>` for one without (`ctr:compose#db`). The repository's root
    /// directory is written `.` (an empty `place` becomes `.`).
    pub fn container(place: &str, name: &str) -> Self {
        Self::build(ElementKind::Container, &[dir_part(place), name])
    }

    /// `cmp:<package dir>`, a package (`cmp:crates/gitaverse-kernel`); `.` for the root.
    pub fn component_package(package_dir: &str) -> Self {
        Self::build(ElementKind::Component, &[dir_part(package_dir)])
    }

    /// `cmp:<package dir>//<module path>`, a module of a package (`cmp:services/api//src/routes`).
    pub fn component_module(package_dir: &str, module_path: &str) -> Self {
        let key = format!(
            "{}//{}",
            encode_part(dir_part(package_dir)),
            encode_part(module_path)
        );
        Self::from_key(ElementKind::Component, key)
    }

    /// `ent:<schema dir>#<name, lower case>` (`ent:services/api/prisma#order`).
    pub fn entity(schema_dir: &str, name: &str) -> Self {
        Self::build(
            ElementKind::Entity,
            &[dir_part(schema_dir), &name.to_lowercase()],
        )
    }

    /// `rel:<from>-><to>#<kind>[#<discriminator>]`
    /// (`rel:ctr:services/api#api->ext:stripe#calls`).
    pub fn relation(
        from: &Self,
        to: &Self,
        kind: RelationKind,
        discriminator: Option<&str>,
    ) -> Self {
        let mut key = format!("{from}->{to}#{}", kind.name());
        if let Some(d) = discriminator {
            key.push('#');
            key.push_str(&encode_part(d));
        }
        Self::from_key(ElementKind::Relation, key)
    }

    /// `env:<name>` (`env:local`, `env:production`).
    pub fn environment(name: &str) -> Self {
        Self::build(ElementKind::Environment, &[name])
    }

    /// `pipe:<path>` (`pipe:.github/workflows/deploy.yml`).
    pub fn pipeline(path: &str) -> Self {
        Self::build(ElementKind::Pipeline, &[path])
    }

    /// `job:<path>#<job>` (`job:.github/workflows/deploy.yml#build`).
    pub fn job(path: &str, job: &str) -> Self {
        Self::build(ElementKind::Job, &[path, job])
    }

    /// `flow:<slug>` (`flow:deploy/.github/workflows/deploy.yml`, `flow:checkout`).
    pub fn flow(slug: &str) -> Self {
        Self::build(ElementKind::Flow, &[slug])
    }

    /// `cfg:<NAME>` (`cfg:DATABASE_URL`).
    pub fn config_key(name: &str) -> Self {
        Self::build(ElementKind::ConfigKey, &[name])
    }

    /// The id text.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// What the id names.
    pub fn kind(&self) -> ElementKind {
        self.0
            .split_once(':')
            .and_then(|(p, _)| ElementKind::from_prefix(p))
            .unwrap_or(ElementKind::System)
    }

    /// The key: everything after the prefix's colon.
    pub fn key(&self) -> &str {
        self.0.split_once(':').map_or("", |(_, k)| k)
    }

    fn build(kind: ElementKind, parts: &[&str]) -> Self {
        let key = parts
            .iter()
            .map(|p| encode_part(p))
            .collect::<Vec<_>>()
            .join("#");
        Self::from_key(kind, key)
    }

    fn from_key(kind: ElementKind, key: String) -> Self {
        let key = cut_key(key);
        Self(Arc::from(format!("{}:{key}", kind.prefix())))
    }
}

impl Ord for ElementId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for ElementId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for ElementId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Display for ElementId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ElementId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ElementId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid element id `{text}`")))
    }
}

/// The node id of an element in a Mermaid diagram: the id with every character that is not an
/// ASCII letter or digit replaced by `_` (`ctr:services/api#api` is `ctr_services_api_api`).
/// Two ids may give the same node id; the export resolves such collisions.
pub fn mermaid_id(id: &ElementId) -> String {
    id.as_str()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// The FNV-1a hash (32 bits) of `text`.
pub(crate) fn fnv1a(text: &str) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for b in text.bytes() {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

fn dir_part(dir: &str) -> &str {
    if dir.is_empty() { "." } else { dir }
}

fn is_part_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '@' | '+' | '-')
}

/// One part of a key: allowed characters kept, every other byte as `%XX`.
pub(crate) fn encode_part(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    for c in part.chars() {
        if is_part_char(c) {
            out.push(c);
        } else {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push('%');
                out.push(hex_digit(b >> 4));
                out.push(hex_digit(b & 0x0f));
            }
        }
    }
    out
}

fn hex_digit(nibble: u8) -> char {
    char::from(
        b"0123456789ABCDEF"
            .get(usize::from(nibble))
            .copied()
            .unwrap_or(b'0'),
    )
}

/// Cuts a key longer than [`MAX_KEY_LEN`] at [`CUT_KEY_LEN`] (never inside a `%XX` escape) and
/// appends `~` and the hash of the whole key.
fn cut_key(key: String) -> String {
    // Every character of an encoded key is ASCII, so lengths are characters.
    if key.len() <= MAX_KEY_LEN {
        return key;
    }
    let mut end = CUT_KEY_LEN;
    let bytes = key.as_bytes();
    for back in 1..=2 {
        if end >= back && bytes.get(end - back) == Some(&b'%') {
            end -= back;
            break;
        }
    }
    let head = key.get(..end).unwrap_or("");
    format!("{head}~{:08x}", fnv1a(&key))
}

/// The key without its cut suffix (`~` and 8 lower-case hex digits at the end), and whether
/// it had one.
fn split_cut(key: &str) -> (&str, bool) {
    let Some(tilde) = key.len().checked_sub(9) else {
        return (key, false);
    };
    match (key.get(..tilde), key.get(tilde..)) {
        (Some(head), Some(tail))
            if tail.starts_with('~')
                && tail
                    .bytes()
                    .skip(1)
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
        {
            (head, true)
        }
        _ => (key, false),
    }
}

/// The characters of `key` are part characters, `#`, `%XX` escapes and (for a relation, whose
/// key holds two whole ids) `:`, `>` and `~`.
fn valid_chars(key: &str, relation: bool) -> bool {
    let bytes = key.as_bytes();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hex = |j: usize| {
                bytes
                    .get(j)
                    .is_some_and(|h| h.is_ascii_digit() || (b'A'..=b'F').contains(h))
            };
            if !(hex(i + 1) && hex(i + 2)) {
                return false;
            }
            i += 3;
            continue;
        }
        let c = char::from(b);
        let extra = relation && matches!(c, ':' | '>' | '~');
        if !(b.is_ascii() && (is_part_char(c) || c == '#' || extra)) {
            return false;
        }
        i += 1;
    }
    true
}

fn valid_key(kind: ElementKind, key: &str) -> bool {
    if key.is_empty() || key.len() > MAX_KEY_LEN {
        return false;
    }
    let (body, cut) = split_cut(key);
    if body.is_empty() || (cut && body.len() > CUT_KEY_LEN) {
        return false;
    }
    let relation = kind == ElementKind::Relation;
    if !valid_chars(body, relation) {
        return false;
    }
    if !relation || cut {
        return true;
    }
    // A whole relation key: `<id>-><id>#<kind>[#<discriminator>]`. Parts never hold `>`, so
    // the first `->` is the separator; the target id may hold `#` itself, so every `#` of the
    // right side is tried as the start of the kind.
    let Some((from, right)) = body.split_once("->") else {
        return false;
    };
    whole_id(from)
        && right.match_indices('#').any(|(i, _)| {
            let (to, rest) = right.split_at(i);
            let rest = rest.get(1..).unwrap_or("");
            let (kind_name, discriminator) = match rest.split_once('#') {
                Some((k, d)) => (k, Some(d)),
                None => (rest, None),
            };
            RelationKind::from_name(kind_name).is_some()
                && discriminator.is_none_or(|d| !d.is_empty() && !d.contains('#'))
                && whole_id(to)
        })
}

/// `text` is a whole id of an element other than a relation.
fn whole_id(text: &str) -> bool {
    text.split_once(':').is_some_and(|(p, k)| {
        ElementKind::from_prefix(p)
            .is_some_and(|kind| kind != ElementKind::Relation && valid_key(kind, k))
    })
}
