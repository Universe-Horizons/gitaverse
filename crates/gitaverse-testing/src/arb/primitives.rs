//! Strategies for ids, ref names and generation vectors (port of `arb/primitives.ts`).

use gitaverse_domain::{Generations, ObjectFormat, Oid, RefName};
use proptest::prelude::*;

use crate::internal::bytes::to_hex;

/// The object format(s) of [`arb_oid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OidFormat {
    /// SHA-1 ids (40 hex digits).
    Sha1,
    /// SHA-256 ids (64 hex digits).
    Sha256,
    /// Either.
    Any,
}

impl From<ObjectFormat> for OidFormat {
    fn from(format: ObjectFormat) -> Self {
        match format {
            ObjectFormat::Sha1 => Self::Sha1,
            ObjectFormat::Sha256 => Self::Sha256,
        }
    }
}

fn oid_of_len(len: usize) -> BoxedStrategy<Oid> {
    prop::collection::vec(any::<u8>(), len)
        .prop_map(|bytes| Oid::parse(&to_hex(&bytes)).expect("lower-case hex of 20 or 32 bytes"))
        .boxed()
}

/// Object ids of `format`, lower-case hex.
pub fn arb_oid(format: impl Into<OidFormat>) -> BoxedStrategy<Oid> {
    match format.into() {
        OidFormat::Sha1 => oid_of_len(20),
        OidFormat::Sha256 => oid_of_len(32),
        OidFormat::Any => prop_oneof![oid_of_len(20), oid_of_len(32)].boxed(),
    }
}

/// Characters a ref component may contain, plus `.`, `@`, `{`, `}` whose placement rules the
/// repair step enforces (git-check-ref-format(1)).
const REF_CHARS: &[char] = &[
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L',
    'M', 'N', 'O', 'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', '0', '1', '2', '3', '4',
    '5', '6', '7', '8', '9', '-', '_', '+', '=', ',', '!', '#', '%', '&', '\'', '"', '$', ';', '<',
    '>', '|', '`', '.', '@', '{', '}', 'é', 'ü', 'ß', '日', '本', '😀',
];

/// Makes `c` a valid ref component that does not start with `-` (argv safety). TypeScript
/// filtered invalid components; repairing them keeps the strategy free of rejections at any
/// case count.
fn repair_component(c: String) -> String {
    let mut c = c;
    while c.contains("..") {
        c = c.replace("..", ".x");
    }
    while c.contains("@{") {
        c = c.replace("@{", "@x");
    }
    if c.starts_with('.') || c.starts_with('-') {
        c.insert(0, 'x');
    }
    if c.ends_with('.') || c.as_bytes().ends_with(b".lock") || c == "@" {
        c.push('x');
    }
    c
}

/// One valid ref path component (no `/`); never starts with `-`.
pub fn arb_ref_fragment() -> BoxedStrategy<String> {
    prop::collection::vec(prop::sample::select(REF_CHARS), 1..=12)
        .prop_map(|cs| repair_component(cs.into_iter().collect()))
        .boxed()
}

const NAMESPACES: &[&str] = &[
    "refs/heads",
    "refs/tags",
    "refs/remotes/origin",
    "refs/remotes/upstream",
    "refs/notes",
    "refs/custom",
];

/// Fully qualified, valid ref names (`refs/heads/...`, `refs/tags/...`, remotes, notes,
/// other).
pub fn arb_ref_name() -> BoxedStrategy<RefName> {
    (
        prop::sample::select(NAMESPACES),
        prop::collection::vec(arb_ref_fragment(), 1..=3),
    )
        .prop_map(|(ns, rest)| {
            let name = format!("{ns}/{}", rest.join("/"));
            RefName::parse(&name).expect("valid components under a namespace")
        })
        .boxed()
}

/// Branch names (`refs/heads/<x>`).
pub fn arb_branch_name() -> BoxedStrategy<RefName> {
    prop::collection::vec(arb_ref_fragment(), 1..=2)
        .prop_map(|rest| {
            RefName::parse(&format!("refs/heads/{}", rest.join("/")))
                .expect("valid components under refs/heads")
        })
        .boxed()
}

/// Generation vectors with counters up to `max` (TS default 1000).
pub fn arb_generations(max: u64) -> BoxedStrategy<Generations> {
    prop::collection::vec(0..=max, 8)
        .prop_map(|v| Generations {
            refs: v[0],
            head: v[1],
            index: v[2],
            worktree: v[3],
            stash: v[4],
            config: v[5],
            op_state: v[6],
            objects: v[7],
        })
        .boxed()
}
