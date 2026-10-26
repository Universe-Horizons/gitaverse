//! Git object ids computed exactly as git computes them (blob, tree, commit and tag objects), so
//! data built by the fakes matches what real git reports for the same content (port of
//! `read-model/git-objects.ts`).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt::Write as _;

use gitaverse_domain::{ObjectFormat, Oid, Signature};

use crate::internal::bytes::{from_hex, to_hex};
use crate::internal::sha::{sha1, sha256};

fn oid_of_hex(hex: &str) -> Oid {
    Oid::parse(hex).unwrap_or_else(|e| panic!("a digest is a valid object id: {e}"))
}

/// Id of a git object of `kind` with `body`.
pub(crate) fn object_id(format: ObjectFormat, kind: &str, body: &[u8]) -> Oid {
    let mut data = format!("{kind} {}\0", body.len()).into_bytes();
    data.extend_from_slice(body);
    let hex = match format {
        ObjectFormat::Sha1 => to_hex(&sha1(&data)),
        ObjectFormat::Sha256 => to_hex(&sha256(&data)),
    };
    oid_of_hex(&hex)
}

/// Id of a blob with `content`.
pub(crate) fn blob_id(format: ObjectFormat, content: &[u8]) -> Oid {
    object_id(format, "blob", content)
}

/// A tree entry as git stores it. `mode` is `100644`, `100755`, `120000`, `160000` or `40000`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawTreeEntry {
    pub(crate) name: String,
    pub(crate) mode: String,
    pub(crate) oid: Oid,
}

/// Git's tree order: byte order of names, where a directory name compares as `name/`.
pub(crate) fn compare_tree_entries(a: &RawTreeEntry, b: &RawTreeEntry) -> Ordering {
    let key = |e: &RawTreeEntry| {
        let mut k = e.name.clone().into_bytes();
        if e.mode == "40000" {
            k.push(b'/');
        }
        k
    };
    key(a).cmp(&key(b))
}

/// Id of a tree with `entries` (sorted here).
pub(crate) fn tree_id(format: ObjectFormat, entries: &[RawTreeEntry]) -> Oid {
    let mut sorted = entries.to_vec();
    sorted.sort_by(compare_tree_entries);
    let mut body = Vec::new();
    for e in &sorted {
        body.extend_from_slice(format!("{} {}\0", e.mode, e.name).as_bytes());
        body.extend_from_slice(&from_hex(e.oid.as_str()));
    }
    object_id(format, "tree", &body)
}

/// A file of a flat tree description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TreeFile {
    pub(crate) content: Vec<u8>,
    /// `None`: `100644`.
    pub(crate) mode: Option<String>,
}

/// One built tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuiltTree {
    pub(crate) oid: Oid,
    pub(crate) entries: Vec<RawTreeEntry>,
}

fn depth(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.split('/').count()
    }
}

fn parent_dir(dir: &str) -> &str {
    dir.rfind('/').map_or("", |i| &dir[..i])
}

/// Ids of every tree of a flat path → file map: `""` is the root, `a/b` a subtree.
pub(crate) fn build_trees(
    format: ObjectFormat,
    files: &BTreeMap<String, TreeFile>,
) -> BTreeMap<String, BuiltTree> {
    let mut dirs: BTreeMap<String, BTreeMap<String, RawTreeEntry>> = BTreeMap::new();
    dirs.entry(String::new()).or_default();
    for (path, file) in files {
        let segs: Vec<&str> = path.split('/').collect();
        for i in 1..segs.len() {
            dirs.entry(segs[..i].join("/")).or_default();
        }
        let name = segs.last().copied().unwrap_or(path.as_str()).to_owned();
        let dir = segs[..segs.len().saturating_sub(1)].join("/");
        dirs.entry(dir).or_default().insert(
            name.clone(),
            RawTreeEntry {
                name,
                mode: file.mode.clone().unwrap_or_else(|| "100644".to_owned()),
                oid: blob_id(format, &file.content),
            },
        );
    }
    let mut result: BTreeMap<String, BuiltTree> = BTreeMap::new();
    // Deepest directories first, so every subtree id exists before its parent is hashed.
    let mut order: Vec<String> = dirs.keys().cloned().collect();
    order.sort_by_key(|d| std::cmp::Reverse(depth(d)));
    for dir in order {
        let mut entries = dirs.remove(&dir).unwrap_or_default();
        for (sub, built) in &result {
            if !sub.is_empty() && parent_dir(sub) == dir {
                let name = sub.rsplit('/').next().unwrap_or(sub).to_owned();
                entries.insert(
                    name.clone(),
                    RawTreeEntry {
                        name,
                        mode: "40000".to_owned(),
                        oid: built.oid.clone(),
                    },
                );
            }
        }
        let mut list: Vec<RawTreeEntry> = entries.into_values().collect();
        list.sort_by(compare_tree_entries);
        let oid = tree_id(format, &list);
        result.insert(dir, BuiltTree { oid, entries: list });
    }
    result
}

/// `+HHMM` / `-HHMM` of an offset in minutes.
pub(crate) fn format_offset(offset_minutes: i32) -> String {
    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let abs = offset_minutes.unsigned_abs();
    format!("{sign}{:02}{:02}", abs / 60, abs % 60)
}

/// The raw message git stores for `subject` and `body` (`subject\n` or
/// `subject\n\nbody\n`).
pub(crate) fn commit_message(subject: &str, body: &str) -> String {
    if body.is_empty() {
        format!("{subject}\n")
    } else {
        format!("{subject}\n\n{body}\n")
    }
}

/// A message split into git's `%s` (first paragraph, unfolded) and `%b`, both without trailing
/// newlines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SplitMessage {
    pub(crate) subject: String,
    pub(crate) body: String,
}

/// Index of the first blank line separator (`\n` followed by optional spaces/tabs and `\n`).
fn find_blank(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'\n' {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Splits a raw commit message like git's `%s`/`%b`.
pub(crate) fn split_message(message: &str) -> SplitMessage {
    let text = message.replace("\r\n", "\n");
    let text = text.trim_start_matches('\n');
    let (first, rest) = match find_blank(text) {
        None => (text, ""),
        Some(blank) => (&text[..blank], &text[blank..]),
    };
    // Drop the leading separator lines (`(\n[ \t]*)+\n`).
    let mut rest = rest;
    while let Some(after_nl) = rest.strip_prefix('\n') {
        let trimmed = after_nl.trim_start_matches([' ', '\t']);
        if trimmed.starts_with('\n') {
            rest = trimmed;
        } else {
            rest = after_nl;
            break;
        }
    }
    let subject = first
        .trim_end_matches('\n')
        .split('\n')
        .collect::<Vec<_>>()
        .join(" ");
    SplitMessage {
        subject,
        body: rest.trim_end_matches('\n').to_owned(),
    }
}

fn signature_line(kind: &str, s: &Signature) -> String {
    format!(
        "{kind} {} <{}> {} {}\n",
        s.name,
        s.email,
        s.time,
        format_offset(s.offset_minutes)
    )
}

/// The fields of a commit object.
pub(crate) struct CommitObject<'a> {
    pub(crate) tree: &'a Oid,
    pub(crate) parents: &'a [Oid],
    pub(crate) author: &'a Signature,
    pub(crate) committer: &'a Signature,
    pub(crate) message: &'a str,
}

/// Id of a commit object.
pub(crate) fn commit_id(format: ObjectFormat, c: &CommitObject<'_>) -> Oid {
    let mut text = format!("tree {}\n", c.tree);
    for p in c.parents {
        let _ = writeln!(text, "parent {p}");
    }
    text.push_str(&signature_line("author", c.author));
    text.push_str(&signature_line("committer", c.committer));
    text.push('\n');
    text.push_str(c.message);
    object_id(format, "commit", text.as_bytes())
}
