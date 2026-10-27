//! Parameter types of the remote group (the params half of `schemas.ts`): serde for the
//! structure (strict objects refuse unknown keys), [`Validate`] for the refinements, with the zod
//! messages and the TS `refine` texts (rust-coding-standards.md §14.4).
//!
//! As in TS, the schemas check shapes, limits and cheap syntax (control characters, a leading
//! `-` that a command line would take for an option, lengths); the services re-validate the
//! semantics (ref and remote names, URLs, depths) and answer `InvalidArgument` themselves.

use std::fmt;

use gitaverse_api::{IssueCode, Issues, Validate, check};
use gitaverse_application::{CredentialRemember, PullMode, PushForce};
use gitaverse_domain::RepoPath;
use serde::de::{self, Deserializer};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use crate::schemas::ProxySettingsDto;

/// True when `s` contains a control character (C0, DEL): never valid in names, URLs or paths
/// (TS `hasControl`).
pub fn has_control(s: &str) -> bool {
    s.chars().any(|c| c < '\u{20}' || c == '\u{7f}')
}

/// JavaScript `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

// --- primitives (TS `remoteName`, `refText`, `urlText`, `absPath`, ...) -------------------------

fn no_control(i: &mut Issues, s: &str, message: &str) {
    check::refine(i, !has_control(s), message);
}

/// `remoteName`: bounded, no control characters, never an option.
fn remote_name(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 255);
    no_control(i, s, "control character in name");
    check::refine(i, !s.starts_with('-'), "a name cannot start with a dash");
}

/// `refText`: a branch, tag or full ref name (the service validates it fully).
fn ref_text(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 1024);
    no_control(i, s, "control character in name");
    check::refine(i, !s.starts_with('-'), "a name cannot start with a dash");
}

/// `urlText`: a remote URL or local path, bounded, no control characters, never an option.
fn url_text(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 8192);
    no_control(i, s, "control character in URL");
    check::refine(i, !s.starts_with('-'), "a URL cannot start with a dash");
}

/// `absPath`: an absolute path on the host (POSIX or Windows style).
fn abs_path(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 4096);
    no_control(i, s, "control character in path");
    check::refine(
        i,
        RepoPath::parse(s).is_ok(),
        "an absolute path is required",
    );
}

fn no_nul(i: &mut Issues, s: &str, message: &str) {
    check::refine(i, !s.contains('\0'), message);
}

/// `depthParam`: a positive 31-bit integer (the integer part is serde's).
fn depth(i: &mut Issues, n: u32) {
    check::between(i, n, 1, 2_147_483_647);
}

/// A pattern or sparse path: 1 to 4096 characters without control characters.
fn plain_path(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 4096);
    no_control(i, s, "control character");
}

fn opt_field<T>(i: &mut Issues, name: &str, v: Option<&T>, f: impl FnOnce(&mut Issues, &T)) {
    check::optional(i, name, v, f);
}

fn items(i: &mut Issues, v: &[String], f: fn(&mut Issues, &str)) {
    check::each(i, v, |i, s| f(i, s));
}

fn repo(i: &mut Issues, repo_id: &str) {
    i.field("repoId", |i| check::repo_id(i, repo_id));
}

// --- unions ----------------------------------------------------------------------------------

/// `'all' | string[]` (TS `remotes` of `fetch.run`, `tags` of `push.tags`; also the `remotes` of
/// a fetch value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamesOrAll {
    /// Every remote or tag (`"all"`).
    All,
    /// These names.
    Names(Vec<String>),
}

impl Serialize for NamesOrAll {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => s.serialize_str("all"),
            Self::Names(names) => names.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for NamesOrAll {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Text(String),
            Names(Vec<String>),
        }
        match Raw::deserialize(d) {
            Ok(Raw::Text(t)) if t == "all" => Ok(Self::All),
            Ok(Raw::Names(names)) => Ok(Self::Names(names)),
            _ => Err(de::Error::custom("expected \"all\" or a list of names")),
        }
    }
}

impl NamesOrAll {
    fn validate_names(&self, i: &mut Issues, max: usize, f: fn(&mut Issues, &str)) {
        if let Self::Names(names) = self {
            check::min_items(i, names.len(), 1);
            check::max_items(i, names.len(), max);
            items(i, names, f);
        }
    }
}

/// `setUpstream`: `boolean | { remote, branch }` (strict).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SetUpstreamParam {
    /// `true`: the default remote and the same branch name; `false`: keep the upstream.
    Flag(bool),
    /// Push there and record it as upstream.
    To(UpstreamTarget),
}

/// The explicit target of [`SetUpstreamParam::To`]. Read from an object only (an untagged
/// variant is buffered, so the strict deserializer of the server cannot refuse an array here).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct UpstreamTarget {
    /// The remote.
    pub remote: String,
    /// The remote branch (short or full name).
    pub branch: String,
}

gitaverse_api::object_only!(UpstreamTarget);

impl Validate for SetUpstreamParam {
    fn validate(&self, i: &mut Issues) {
        if let Self::To(t) = self {
            i.field("remote", |i| remote_name(i, &t.remote));
            i.field("branch", |i| ref_text(i, &t.branch));
        }
    }
}

/// `cloneFilter`: `'blob:none' | 'tree:0' | { blobLimitBytes }` (strict).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneFilterParam {
    /// `blob:none`.
    BlobNone,
    /// `tree:0`.
    TreeZero,
    /// `blob:limit=<n>` (an integer from 0 to `Number.MAX_SAFE_INTEGER`).
    BlobLimit(u64),
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
struct BlobLimit {
    blob_limit_bytes: u64,
}

gitaverse_api::object_only!(BlobLimit);

impl Serialize for CloneFilterParam {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::BlobNone => s.serialize_str("blob:none"),
            Self::TreeZero => s.serialize_str("tree:0"),
            Self::BlobLimit(n) => BlobLimit {
                blob_limit_bytes: *n,
            }
            .serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for CloneFilterParam {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Text(String),
            Limit(BlobLimit),
        }
        match Raw::deserialize(d) {
            Ok(Raw::Text(t)) if t == "blob:none" => Ok(Self::BlobNone),
            Ok(Raw::Text(t)) if t == "tree:0" => Ok(Self::TreeZero),
            Ok(Raw::Limit(l)) => Ok(Self::BlobLimit(l.blob_limit_bytes)),
            _ => Err(de::Error::custom(
                "expected \"blob:none\", \"tree:0\" or { blobLimitBytes }",
            )),
        }
    }
}

impl Validate for CloneFilterParam {
    fn validate(&self, i: &mut Issues) {
        if let Self::BlobLimit(n) = self {
            i.field("blobLimitBytes", |i| {
                check::at_most(i, *n, MAX_SAFE_INTEGER);
            });
        }
    }
}

/// The answer of `credential.respond` (TS `answerParam`): credentials, a host-key decision, or
/// `null` (decline). The password is text on the wire; the handler makes it a `Secret`. `Debug`
/// never prints it.
#[derive(Clone, PartialEq, Eq)]
pub enum CredentialAnswerParam {
    /// `{ username?, password?, remember? }` (strict).
    Credentials {
        /// The user name (at most 1024 characters, no control characters).
        username: Option<String>,
        /// The password, token or passphrase (at most 8192 characters).
        password: Option<String>,
        /// Whether the answer serves later prompts.
        remember: Option<CredentialRemember>,
    },
    /// `{ accept }` (strict): host-key confirmation.
    HostKey {
        /// Whether the host key is accepted.
        accept: bool,
    },
    /// `null`: decline.
    Decline,
}

impl fmt::Debug for CredentialAnswerParam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Credentials {
                username,
                password,
                remember,
            } => f
                .debug_struct("Credentials")
                .field("username", username)
                .field("password", &password.as_ref().map(|_| "***"))
                .field("remember", remember)
                .finish(),
            Self::HostKey { accept } => f.debug_struct("HostKey").field("accept", accept).finish(),
            Self::Decline => f.write_str("Decline"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct RawCredentials {
    #[serde(default, deserialize_with = "crate::serde_util::present")]
    username: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present")]
    password: Option<String>,
    #[serde(default, deserialize_with = "crate::serde_util::present")]
    remember: Option<CredentialRemember>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
struct RawHostKey {
    accept: bool,
}

// The untagged union below buffers its input, where serde would read these structs from an
// array of positional fields (`[]` as credentials without any member); zod refuses that.
gitaverse_api::object_only!(RawCredentials, RawHostKey);

/// `null` and nothing else: `()` would also read an empty array from buffered content.
struct NullOnly;

impl<'de> Deserialize<'de> for NullOnly {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct NullVisitor;
        impl de::Visitor<'_> for NullVisitor {
            type Value = NullOnly;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("null")
            }
            fn visit_none<E: de::Error>(self) -> Result<NullOnly, E> {
                Ok(NullOnly)
            }
            fn visit_unit<E: de::Error>(self) -> Result<NullOnly, E> {
                Ok(NullOnly)
            }
        }
        d.deserialize_option(NullVisitor)
    }
}

impl<'de> Deserialize<'de> for CredentialAnswerParam {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // The zod union in its order; the error never echoes the value (a password).
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Credentials(RawCredentials),
            HostKey(RawHostKey),
            Decline(NullOnly),
        }
        match Raw::deserialize(d) {
            Ok(Raw::Credentials(c)) => Ok(Self::Credentials {
                username: c.username,
                password: c.password,
                remember: c.remember,
            }),
            Ok(Raw::HostKey(h)) => Ok(Self::HostKey { accept: h.accept }),
            Ok(Raw::Decline(NullOnly)) => Ok(Self::Decline),
            Err(_) => Err(de::Error::custom(
                "expected credentials, { accept } or null",
            )),
        }
    }
}

impl Serialize for CredentialAnswerParam {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Credentials {
                username,
                password,
                remember,
            } => {
                let mut m = s.serialize_map(None)?;
                if let Some(u) = username {
                    m.serialize_entry("username", u)?;
                }
                if let Some(p) = password {
                    m.serialize_entry("password", p)?;
                }
                if let Some(r) = remember {
                    m.serialize_entry("remember", r)?;
                }
                m.end()
            }
            Self::HostKey { accept } => {
                let mut m = s.serialize_map(Some(1))?;
                m.serialize_entry("accept", accept)?;
                m.end()
            }
            Self::Decline => s.serialize_none(),
        }
    }
}

impl Validate for CredentialAnswerParam {
    fn validate(&self, i: &mut Issues) {
        if let Self::Credentials {
            username, password, ..
        } = self
        {
            opt_field(i, "username", username.as_ref(), |i, u| {
                check::max_len(i, u, 1024);
                no_control(i, u, "control character in user name");
            });
            // The message never echoes the password (zod's `too_big` does not either).
            opt_field(i, "password", password.as_ref(), |i, p| {
                check::max_len(i, p, 8192);
            });
        }
    }
}

// --- remotes ---------------------------------------------------------------------------------

/// `remote.add` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteAddParams {
    /// The repository.
    pub repo_id: String,
    /// The new remote's name.
    pub name: String,
    /// Its URL (no credentials).
    pub url: String,
    /// `--no-tags`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub no_tags: Option<bool>,
}

impl Validate for RemoteAddParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("name", |i| remote_name(i, &self.name));
        i.field("url", |i| url_text(i, &self.url));
    }
}

/// `remote.remove` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteRemoveParams {
    /// The repository.
    pub repo_id: String,
    /// The remote.
    pub name: String,
}

impl Validate for RemoteRemoveParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("name", |i| remote_name(i, &self.name));
    }
}

/// `remote.rename` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteRenameParams {
    /// The repository.
    pub repo_id: String,
    /// The current name.
    pub from: String,
    /// The new name.
    pub to: String,
}

impl Validate for RemoteRenameParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("from", |i| remote_name(i, &self.from));
        i.field("to", |i| remote_name(i, &self.to));
    }
}

/// `remote.setUrl` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteSetUrlParams {
    /// The repository.
    pub repo_id: String,
    /// The remote.
    pub name: String,
    /// The new URL.
    pub url: String,
    /// Change the push URL instead of the fetch URL.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub push: Option<bool>,
}

impl Validate for RemoteSetUrlParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("name", |i| remote_name(i, &self.name));
        i.field("url", |i| url_text(i, &self.url));
    }
}

/// `remote.refs` parameters: a remote of an open repository by name, or (without `repoId`) a
/// URL or absolute path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteRefsParams {
    /// The repository (optional).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub repo_id: Option<String>,
    /// A remote name, URL or path.
    pub remote: String,
    /// `--heads`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub heads: Option<bool>,
    /// `--tags`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tags: Option<bool>,
    /// Ref patterns (at most 1000).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub patterns: Option<Vec<String>>,
}

impl Validate for RemoteRefsParams {
    fn validate(&self, i: &mut Issues) {
        opt_field(i, "repoId", self.repo_id.as_ref(), |i, r| {
            check::repo_id(i, r);
        });
        i.field("remote", |i| url_text(i, &self.remote));
        opt_field(i, "patterns", self.patterns.as_ref(), |i, p| {
            check::max_items(i, p.len(), 1000);
            items(i, p, ref_text);
        });
    }
}

// --- fetch and auto-fetch --------------------------------------------------------------------

/// `fetch.run` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchRunParams {
    /// The repository.
    pub repo_id: String,
    /// `"all"` (default) or 1 to 1000 remote names.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub remotes: Option<NamesOrAll>,
    /// `--prune`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub prune: Option<bool>,
    /// `--prune-tags`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub prune_tags: Option<bool>,
    /// `--tags` / `--no-tags`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tags: Option<bool>,
    /// `--depth` (1 to 2^31 - 1).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub depth: Option<u32>,
    /// `--unshallow`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub unshallow: Option<bool>,
    /// Journal the ref changes (default true).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub record: Option<bool>,
}

impl Validate for FetchRunParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        opt_field(i, "remotes", self.remotes.as_ref(), |i, r| {
            r.validate_names(i, 1000, remote_name);
        });
        opt_field(i, "depth", self.depth.as_ref(), |i, d| depth(i, *d));
    }
}

/// `autoFetch.configure` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutoFetchConfigureParams {
    /// The repository.
    pub repo_id: String,
    /// Minutes between fetches, 0 to 60 (fractions allowed); 0 stops auto-fetch.
    #[serde(with = "gitaverse_api::wire::num")]
    pub interval_min: f64,
    /// Fetch now.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub immediate: Option<bool>,
}

impl Validate for AutoFetchConfigureParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("intervalMin", |i| {
            check::between(i, self.interval_min, 0.0, 60.0);
        });
    }
}

/// `autoFetch.pause` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoFetchPauseParams {
    /// Why (`offline`, `user`, ...; 1 to 256 characters).
    pub reason: String,
}

impl Validate for AutoFetchPauseParams {
    fn validate(&self, i: &mut Issues) {
        i.field("reason", |i| check::len_between(i, &self.reason, 1, 256));
    }
}

/// `autoFetch.resume` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoFetchResumeParams {
    /// The pause to end; every pause when absent.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
}

impl Validate for AutoFetchResumeParams {
    fn validate(&self, i: &mut Issues) {
        opt_field(i, "reason", self.reason.as_ref(), |i, r| {
            check::len_between(i, r, 1, 256);
        });
    }
}

// --- pull and push ---------------------------------------------------------------------------

/// `pull.run` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRunParams {
    /// The repository.
    pub repo_id: String,
    /// `auto` (default), `ff-only`, `merge` or `rebase`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub mode: Option<PullMode>,
    /// Rebase with `--autostash` (default true).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub autostash: Option<bool>,
}

impl Validate for PullRunParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
    }
}

/// The push options (TS `pushShape`, strict): `push.run` and `push.preview` add `repoId`,
/// `push.commitAndPush` takes them as its `push` member.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushOptionsParam {
    /// Branch to push (default the checked-out branch).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch: Option<String>,
    /// `"lease"` or `false`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub force: Option<PushForce>,
    /// The remote value the lease expects: absent (the remote-tracking ref), `null` (must not
    /// exist) or an object id.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub expect: Option<Option<String>>,
    /// Upstream creation.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub set_upstream: Option<SetUpstreamParam>,
    /// `--follow-tags`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub follow_tags: Option<bool>,
    /// `--no-verify`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub no_verify: Option<bool>,
}

impl Validate for PushOptionsParam {
    fn validate(&self, i: &mut Issues) {
        opt_field(i, "branch", self.branch.as_ref(), |i, b| ref_text(i, b));
        if let Some(Some(expect)) = &self.expect {
            i.field("expect", |i| {
                check::max_len(i, expect, 1024);
                no_control(i, expect, "control character in value");
            });
        }
        opt_field(i, "setUpstream", self.set_upstream.as_ref(), |i, s| {
            s.validate(i);
        });
    }
}

/// `push.run` and `push.preview` parameters (TS `withRepo(pushShape)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushRunParams {
    /// The repository.
    pub repo_id: String,
    /// Branch to push (default the checked-out branch).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch: Option<String>,
    /// `"lease"` or `false`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub force: Option<PushForce>,
    /// See [`PushOptionsParam::expect`].
    #[serde(
        default,
        deserialize_with = "crate::serde_util::nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub expect: Option<Option<String>>,
    /// Upstream creation.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub set_upstream: Option<SetUpstreamParam>,
    /// `--follow-tags`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub follow_tags: Option<bool>,
    /// `--no-verify`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub no_verify: Option<bool>,
}

impl PushRunParams {
    /// The push options without the repository.
    pub fn options(&self) -> PushOptionsParam {
        PushOptionsParam {
            branch: self.branch.clone(),
            force: self.force,
            expect: self.expect.clone(),
            set_upstream: self.set_upstream.clone(),
            follow_tags: self.follow_tags,
            no_verify: self.no_verify,
        }
    }
}

impl Validate for PushRunParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        self.options().validate(i);
    }
}

/// `push.preview` parameters (the same as `push.run`).
pub type PushPreviewParams = PushRunParams;

/// `push.tags` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushTagsParams {
    /// The repository.
    pub repo_id: String,
    /// The remote (default: the default remote).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub remote: Option<String>,
    /// `"all"` or 1 to 100 000 tags.
    pub tags: NamesOrAll,
}

impl Validate for PushTagsParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        opt_field(i, "remote", self.remote.as_ref(), |i, r| remote_name(i, r));
        i.field("tags", |i| self.tags.validate_names(i, 100_000, ref_text));
    }
}

/// `push.deleteRefs` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushDeleteRefsParams {
    /// The repository.
    pub repo_id: String,
    /// The remote.
    pub remote: String,
    /// Branches to delete (at most 10 000).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub branches: Option<Vec<String>>,
    /// Tags to delete (at most 10 000).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tags: Option<Vec<String>>,
}

impl Validate for PushDeleteRefsParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("remote", |i| remote_name(i, &self.remote));
        for (name, list) in [("branches", &self.branches), ("tags", &self.tags)] {
            opt_field(i, name, list.as_ref(), |i, l| {
                check::max_items(i, l.len(), 10_000);
                items(i, l, ref_text);
            });
        }
    }
}

/// A co-author of `push.commitAndPush` (TS `identityParam`, strict).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoAuthorParam {
    /// Name (at most 1024 characters).
    pub name: String,
    /// E-mail (1 to 1024 characters).
    pub email: String,
}

impl Validate for CoAuthorParam {
    fn validate(&self, i: &mut Issues) {
        i.field("name", |i| check::max_len(i, &self.name, 1024));
        i.field("email", |i| check::len_between(i, &self.email, 1, 1024));
    }
}

/// The commit of `push.commitAndPush` (TS `commitParam`, strict).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitParam {
    /// The message (1 to 1 000 000 characters, no NUL).
    pub message: String,
    /// Amend HEAD.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub amend: Option<bool>,
    /// Skip the hooks.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub no_verify: Option<bool>,
    /// `true` signs, `false` never signs.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sign: Option<bool>,
    /// `Co-authored-by:` trailers (at most 100).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub co_authors: Option<Vec<CoAuthorParam>>,
    /// Allow a commit without changes.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub allow_empty: Option<bool>,
}

impl Validate for CommitParam {
    fn validate(&self, i: &mut Issues) {
        i.field("message", |i| {
            check::len_between(i, &self.message, 1, 1_000_000);
            no_nul(i, &self.message, "NUL in message");
        });
        opt_field(i, "coAuthors", self.co_authors.as_ref(), |i, c| {
            check::max_items(i, c.len(), 100);
            c.validate(i);
        });
    }
}

/// `push.commitAndPush` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PushCommitAndPushParams {
    /// The repository.
    pub repo_id: String,
    /// The commit.
    pub commit: CommitParam,
    /// The push options.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub push: Option<PushOptionsParam>,
}

impl Validate for PushCommitAndPushParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.nested("commit", &self.commit);
        opt_field(i, "push", self.push.as_ref(), |i, p| p.validate(i));
    }
}

// --- clone -----------------------------------------------------------------------------------

/// `clone.run` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloneRunParams {
    /// The URL or local path to clone.
    pub url: String,
    /// The absolute destination (missing or an empty directory).
    pub dest: String,
    /// `--depth` (1 to 2^31 - 1).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub depth: Option<u32>,
    /// `--shallow-since`, Unix seconds (0 to 2^53 - 1).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub since: Option<i64>,
    /// `--single-branch`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub single_branch: Option<bool>,
    /// `--branch`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub branch: Option<String>,
    /// Partial clone filter.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub filter: Option<CloneFilterParam>,
    /// Sparse checkout directories (at most 10 000).
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sparse_paths: Option<Vec<String>>,
    /// `--recurse-submodules`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub recurse_submodules: Option<bool>,
    /// `--bare`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub bare: Option<bool>,
    /// `--no-checkout`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub no_checkout: Option<bool>,
    /// `--origin`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub origin: Option<String>,
    /// `--no-tags`.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub no_tags: Option<bool>,
    /// Leave LFS pointer files.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub lfs_skip_smudge: Option<bool>,
}

impl Validate for CloneRunParams {
    fn validate(&self, i: &mut Issues) {
        i.field("url", |i| url_text(i, &self.url));
        i.field("dest", |i| abs_path(i, &self.dest));
        opt_field(i, "depth", self.depth.as_ref(), |i, d| depth(i, *d));
        opt_field(i, "since", self.since.as_ref(), |i, s| {
            #[expect(
                clippy::cast_possible_wrap,
                reason = "MAX_SAFE_INTEGER fits an i64 exactly"
            )]
            check::between(i, *s, 0, MAX_SAFE_INTEGER as i64);
        });
        opt_field(i, "branch", self.branch.as_ref(), |i, b| ref_text(i, b));
        opt_field(i, "filter", self.filter.as_ref(), |i, f| f.validate(i));
        opt_field(i, "sparsePaths", self.sparse_paths.as_ref(), |i, p| {
            check::max_items(i, p.len(), 10_000);
            items(i, p, plain_path);
        });
        opt_field(i, "origin", self.origin.as_ref(), |i, o| remote_name(i, o));
    }
}

// --- credentials -----------------------------------------------------------------------------

/// `credential.respond` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CredentialRespondParams {
    /// The request (1 to 128 characters of `[A-Za-z0-9_-]`).
    pub request_id: String,
    /// The answer.
    pub answer: CredentialAnswerParam,
}

impl Validate for CredentialRespondParams {
    fn validate(&self, i: &mut Issues) {
        i.field("requestId", |i| {
            check::len_between(i, &self.request_id, 1, 128);
            i.check(
                !self.request_id.is_empty()
                    && self
                        .request_id
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                IssueCode::InvalidString,
                "Invalid",
            );
        });
        i.nested("answer", &self.answer);
    }
}

/// `credential.forgetSession` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialForgetSessionParams {
    /// The host to forget; every host and key when absent.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub host: Option<String>,
}

impl Validate for CredentialForgetSessionParams {
    fn validate(&self, i: &mut Issues) {
        opt_field(i, "host", self.host.as_ref(), |i, h| {
            check::len_between(i, h, 1, 1024);
        });
    }
}

// --- proxy -----------------------------------------------------------------------------------

/// `proxy.set` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxySetParams {
    /// The settings; `null` clears them.
    #[serde(deserialize_with = "crate::serde_util::required")]
    pub settings: Option<ProxySettingsDto>,
}

impl Validate for ProxySetParams {
    fn validate(&self, i: &mut Issues) {
        opt_field(i, "settings", self.settings.as_ref(), |i, s| s.validate(i));
    }
}

impl Validate for ProxySettingsDto {
    fn validate(&self, i: &mut Issues) {
        opt_field(i, "url", self.url.as_ref(), |i, u| {
            check::len_between(i, u, 1, 2048);
            no_nul(i, u, "NUL in URL");
        });
        opt_field(i, "noProxy", self.no_proxy.as_ref(), |i, n| {
            check::max_len(i, n, 4096);
            no_nul(i, n, "NUL in list");
        });
        opt_field(i, "caInfo", self.ca_info.as_ref(), |i, c| {
            check::len_between(i, c, 1, 4096);
            no_nul(i, c, "NUL in path");
        });
    }
}

/// Where `proxy.writeConfig` writes (TS `'global' | 'local'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProxyConfigScope {
    /// The user's configuration.
    Global,
    /// The repository's configuration.
    Local,
}

/// `proxy.writeConfig` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProxyWriteConfigParams {
    /// The repository.
    pub repo_id: String,
    /// `http.proxy`: absent keeps it, `null` unsets it.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub proxy: Option<Option<String>>,
    /// `http.sslCAInfo`: absent keeps it, `null` unsets it.
    #[serde(
        default,
        deserialize_with = "crate::serde_util::nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub ca_info: Option<Option<String>>,
    /// Where to write.
    pub scope: ProxyConfigScope,
}

impl Validate for ProxyWriteConfigParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        if let Some(Some(p)) = &self.proxy {
            i.field("proxy", |i| {
                check::len_between(i, p, 1, 2048);
                no_nul(i, p, "NUL in URL");
            });
        }
        if let Some(Some(c)) = &self.ca_info {
            i.field("caInfo", |i| {
                check::len_between(i, c, 1, 4096);
                no_nul(i, c, "NUL in path");
            });
        }
    }
}

// --- LFS -------------------------------------------------------------------------------------

/// `lfs.track` and `lfs.untrack` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LfsPatternsParams {
    /// The repository.
    pub repo_id: String,
    /// 1 to 1000 patterns.
    pub patterns: Vec<String>,
}

impl Validate for LfsPatternsParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("patterns", |i| {
            check::min_items(i, self.patterns.len(), 1);
            check::max_items(i, self.patterns.len(), 1000);
            items(i, &self.patterns, plain_path);
        });
    }
}

/// `lfs.track` parameters.
pub type LfsTrackParams = LfsPatternsParams;
/// `lfs.untrack` parameters.
pub type LfsUntrackParams = LfsPatternsParams;
