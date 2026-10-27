//! Records of the remote services: command kinds with their parameter and result types,
//! service requests and outcomes (port of `remote/types.ts`). Parameters and results are plain,
//! JSON-serialisable data with the TS field names (the journal stores them).

use gitaverse_domain::Oid;
use gitaverse_ports::{
    AutostashOutcome, FetchRemotes, LeaseExpect, PushRefUpdate, RefChange, Remote,
};
use serde::de::{self, Deserializer};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

/// The command kinds of this module (outside the pipeline's `COMMAND_KINDS`; they register
/// under their own names, TS deviation 2).
pub const REMOTE_COMMAND_KINDS: [&str; 9] = [
    "remote.add",
    "remote.remove",
    "remote.rename",
    "remote.setUrl",
    "fetch",
    "pull",
    "push",
    "push.tags",
    "push.delete",
];

// ---------------------------------------------------------------------------------------------
// serde helpers for the TS unions
// ---------------------------------------------------------------------------------------------

/// `readonly string[] | 'all'` as a [`FetchRemotes`] (`"all"` or an array of names).
pub(crate) mod remotes_serde {
    use super::{Deserialize, Deserializer, FetchRemotes, Serialize, Serializer, de};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Text(String),
        Names(Vec<String>),
    }

    pub(crate) fn serialize<S: Serializer>(v: &FetchRemotes, s: S) -> Result<S::Ok, S::Error> {
        match v {
            FetchRemotes::All => s.serialize_str("all"),
            FetchRemotes::Names(names) => names.serialize(s),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<FetchRemotes, D::Error> {
        match Raw::deserialize(d)? {
            Raw::Text(t) if t == "all" => Ok(FetchRemotes::All),
            Raw::Text(t) => Err(de::Error::custom(format!(
                "expected \"all\" or a list of remote names, got {t:?}"
            ))),
            Raw::Names(names) => Ok(FetchRemotes::Names(names)),
        }
    }
}

/// Which tags a `push.tags` pushes (TS `readonly string[] | 'all'`; JSON `"all"` or an array of
/// full tag refs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagSelection {
    /// Every tag (`--tags`).
    All,
    /// These full tag refs (`refs/tags/v1`).
    Refs(Vec<String>),
}

impl Serialize for TagSelection {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => s.serialize_str("all"),
            Self::Refs(refs) => refs.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for TagSelection {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match remotes_serde::deserialize(d)? {
            FetchRemotes::All => Ok(Self::All),
            FetchRemotes::Names(refs) => Ok(Self::Refs(refs)),
        }
    }
}

/// How a push forces (TS `'lease' | false`; JSON `"lease"` or `false`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PushForce {
    /// No forcing (TS `false`).
    #[default]
    No,
    /// `--force-with-lease` with an explicit expected value (TS `'lease'`).
    Lease,
}

impl Serialize for PushForce {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::No => s.serialize_bool(false),
            Self::Lease => s.serialize_str("lease"),
        }
    }
}

impl<'de> Deserialize<'de> for PushForce {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Bool(bool),
            Text(String),
        }
        match Raw::deserialize(d)? {
            Raw::Bool(false) => Ok(Self::No),
            Raw::Text(t) if t == "lease" => Ok(Self::Lease),
            _ => Err(de::Error::custom("expected \"lease\" or false")),
        }
    }
}

/// `expect?: string | null` of a push as a [`LeaseExpect`]: absent is `TrackingRef`, `null` is
/// `Absent`, a string is an object id (rust-coding-standards.md §13.5, `.optional().nullable()`).
pub(crate) mod lease_expect_serde {
    use gitaverse_domain::Oid;
    use gitaverse_ports::LeaseExpect;

    use super::{Deserialize, Deserializer, Serialize, Serializer};

    pub(crate) fn serialize<S: Serializer>(v: &LeaseExpect, s: S) -> Result<S::Ok, S::Error> {
        match v {
            LeaseExpect::TrackingRef | LeaseExpect::Absent => s.serialize_none(),
            LeaseExpect::Oid(o) => o.serialize(s),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<LeaseExpect, D::Error> {
        Ok(match Option::<Oid>::deserialize(d)? {
            None => LeaseExpect::Absent,
            Some(o) => LeaseExpect::Oid(o),
        })
    }

    pub(crate) fn is_tracking(v: &LeaseExpect) -> bool {
        *v == LeaseExpect::TrackingRef
    }
}

/// The URL a `remote.setUrl` replaced (TS `previous?: string | null`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PreviousUrl {
    /// It embedded credentials, which are never journaled; undo refuses (TS absent).
    #[default]
    Unrecorded,
    /// None was set; undo unsets the key (TS `null`).
    Unset,
    /// This URL.
    Url(String),
}

impl PreviousUrl {
    /// The URL (`None` when none was set or it was not recorded).
    pub fn url(&self) -> Option<&str> {
        match self {
            Self::Url(u) => Some(u),
            Self::Unrecorded | Self::Unset => None,
        }
    }

    fn is_unrecorded(&self) -> bool {
        *self == Self::Unrecorded
    }
}

impl Serialize for PreviousUrl {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unrecorded | Self::Unset => s.serialize_none(),
            Self::Url(u) => s.serialize_str(u),
        }
    }
}

impl<'de> Deserialize<'de> for PreviousUrl {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Option::<String>::deserialize(d)?.map_or(Self::Unset, Self::Url))
    }
}

fn yes() -> bool {
    true
}

// ---------------------------------------------------------------------------------------------
// Remote management
// ---------------------------------------------------------------------------------------------

/// `remote.add`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAddParams {
    /// The remote's name.
    pub name: String,
    /// Its URL (no credentials).
    pub url: String,
    /// `--no-tags` (default false).
    #[serde(default)]
    pub no_tags: bool,
}

/// `remote.remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRemoveParams {
    /// The remote's name.
    pub name: String,
}

/// A remote-tracking ref removed with its remote (restored by undo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedRef {
    /// Full ref name.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// Its value.
    pub oid: String,
}

/// A branch whose upstream pointed at the removed remote (restored by undo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedUpstream {
    /// The branch (`refs/heads/...`).
    pub branch: String,
    /// Its upstream (`refs/remotes/...`).
    pub upstream: String,
}

/// Result of `remote.remove`: what undo needs to put the remote back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRemoveResult {
    /// The removed remote (URLs redacted).
    pub remote: Remote,
    /// The fetch URL as configured, `None` (JSON `null`) when it embedded credentials (then
    /// undo refuses).
    pub url: Option<String>,
    /// The first push URL as configured (`remote.push_urls` is redacted for display and must
    /// not be written back); absent when there is none in the repository's configuration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_url: Option<String>,
    /// `remote.<name>.tagopt` was `--no-tags`.
    pub no_tags: bool,
    /// The remote-tracking refs it had.
    pub refs: Vec<RemovedRef>,
    /// The branches that tracked it.
    pub upstreams: Vec<RemovedUpstream>,
}

/// `remote.rename`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRenameParams {
    /// The current name.
    pub from: String,
    /// The new name.
    pub to: String,
}

/// `remote.setUrl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSetUrlParams {
    /// The remote's name.
    pub name: String,
    /// The new URL.
    pub url: String,
    /// Change the push URL instead of the fetch URL (default false).
    #[serde(default)]
    pub push: bool,
}

/// Result of `remote.setUrl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSetUrlResult {
    /// The remote afterwards (URLs redacted).
    pub remote: Remote,
    /// The replaced URL.
    #[serde(default, skip_serializing_if = "PreviousUrl::is_unrecorded")]
    pub previous: PreviousUrl,
}

// ---------------------------------------------------------------------------------------------
// Fetch
// ---------------------------------------------------------------------------------------------

/// `fetch`: records the ref changes of a fetch that already ran (see `FetchService`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchRecordParams {
    /// The remotes fetched (`"all"` or names).
    #[serde(with = "remotes_serde")]
    pub remotes: FetchRemotes,
    /// The local ref changes (1..=100 000).
    pub updates: Vec<RefChange>,
}

/// Result of `fetch`: the changes that still held when they were recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchRecordResult {
    /// The recorded changes.
    pub updates: Vec<RefChange>,
}

// ---------------------------------------------------------------------------------------------
// Pull
// ---------------------------------------------------------------------------------------------

/// Pull modes (F-075); `Auto` follows `branch.<name>.rebase`, `pull.rebase` and `pull.ff`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PullMode {
    /// `auto`.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// `ff-only`.
    #[serde(rename = "ff-only")]
    FfOnly,
    /// `merge`.
    #[serde(rename = "merge")]
    Merge,
    /// `rebase`.
    #[serde(rename = "rebase")]
    Rebase,
}

impl PullMode {
    /// Every mode, in the TS `pullModes` order.
    pub const ALL: [Self; 4] = [Self::Auto, Self::FfOnly, Self::Merge, Self::Rebase];
}

/// `pull`. Resolved by `PullService` (journaled as such).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullParams {
    /// The mode (default `auto`).
    #[serde(default)]
    pub mode: PullMode,
    /// Rebase with `--autostash` (default true).
    #[serde(default = "yes")]
    pub autostash: bool,
    /// The checked-out branch (`refs/heads/...`).
    pub branch: String,
    /// Its upstream remote (`.` for a local upstream: nothing is fetched).
    pub remote: String,
    /// The upstream as a local ref (`refs/remotes/<remote>/<b>`, or `refs/heads/<b>` for `.`).
    pub upstream: String,
}

/// How a pull integrated the upstream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullStatus {
    /// Nothing to integrate.
    UpToDate,
    /// The branch moved to the upstream.
    FastForward,
    /// A merge.
    Merged,
    /// A rebase.
    Rebased,
    /// Stopped on conflicts (the merge or rebase is in progress).
    Conflicts,
}

/// The resolved pull strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullStrategyKind {
    /// Fast-forward only.
    FfOnly,
    /// Merge.
    Merge,
    /// Rebase.
    Rebase,
}

/// Result of `pull`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullResult {
    /// The branch.
    pub branch: String,
    /// The upstream.
    pub upstream: String,
    /// The strategy chosen (after `auto` resolution).
    pub strategy: PullStrategyKind,
    /// What happened.
    pub status: PullStatus,
    /// HEAD before.
    pub before: Oid,
    /// HEAD afterwards (`before` for `upToDate` and stopped merges).
    pub after: Oid,
    /// Remote-tracking refs the pull's fetch changed.
    pub fetched: Vec<RefChange>,
    /// Number of conflicted paths when `status` is `conflicts`.
    pub conflicts: u64,
    /// With autostash: whether the stashed changes came back cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autostash: Option<AutostashOutcome>,
}

// ---------------------------------------------------------------------------------------------
// Push
// ---------------------------------------------------------------------------------------------

/// `push` of one branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushParams {
    /// The remote.
    pub remote: String,
    /// Local branch (`refs/heads/...`).
    pub branch: String,
    /// Remote branch (`refs/heads/...` on the remote).
    pub remote_branch: String,
    /// `Lease`: `--force-with-lease` expecting `expect` (default no forcing).
    #[serde(default)]
    pub force: PushForce,
    /// Expected remote value for the lease (JSON: absent for the remote-tracking ref's value,
    /// `null` for "must not exist", or an object id).
    #[serde(
        default,
        with = "lease_expect_serde",
        skip_serializing_if = "lease_expect_serde::is_tracking"
    )]
    pub expect: LeaseExpect,
    /// `-u` (default false).
    #[serde(default)]
    pub set_upstream: bool,
    /// `--follow-tags` (default false).
    #[serde(default)]
    pub follow_tags: bool,
    /// `--no-verify` (default false).
    #[serde(default)]
    pub no_verify: bool,
}

/// Result of `push`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushOutcome {
    /// The remote.
    pub remote: String,
    /// The local branch.
    pub branch: String,
    /// The remote branch.
    pub remote_branch: String,
    /// One entry per ref.
    pub updates: Vec<PushRefUpdate>,
    /// Some ref was force-updated.
    pub forced: bool,
    /// The upstream was recorded.
    pub upstream_set: bool,
}

/// `push.tags`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushTagsParams {
    /// The remote.
    pub remote: String,
    /// Full tag refs, or every tag.
    pub tags: TagSelection,
}

/// `push.delete`: deletes refs on the remote (F-078).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushDeleteParams {
    /// The remote.
    pub remote: String,
    /// Full remote ref names (`refs/heads/x`, `refs/tags/v1`).
    pub refs: Vec<String>,
}

/// Result of `push.tags` and `push.delete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushRefsOutcome {
    /// The remote.
    pub remote: String,
    /// One entry per ref.
    pub updates: Vec<PushRefUpdate>,
}
