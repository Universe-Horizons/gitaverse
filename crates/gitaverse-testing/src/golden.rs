//! Golden-file helpers (ADR-0003 layer G; port of `golden/`).
//!
//! A corpus root holds one folder per git version:
//!
//! ```text
//! <root>/git-<version>/<name>.input          raw bytes git wrote
//! <root>/git-<version>/<name>.expected.json  what the parser must produce
//! ```
//!
//! When recording, inputs are produced and expectations written; otherwise both are read and
//! compared. The version folder is `git_version`, else `GITAVERSE_GOLDEN_GIT_VERSION`, else
//! (recording) the version of the git under test (`GITAVERSE_TEST_GIT` or `git` on `PATH`) or
//! (verifying) the newest folder present.
//!
//! TypeScript reads the environment and the running test file's directory implicitly; Rust
//! tests share one process and cannot set environment variables, so every input is a field of
//! [`GoldenOptions`] ([`GoldenOptions::from_env`] reads the variables once). The corpus helpers
//! of `gitaverse-test-support` (`golden_dir`, which resolves `<crate>/tests/golden/<area>`,
//! `golden_cases`, the chunking helpers) are re-exported here.

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use serde_json::Value;

pub use gitaverse_test_support::chunks::{
    arb_cuts, byte_by_byte, split_at_cuts, standard_variants,
};
pub use gitaverse_test_support::golden::{
    DEFAULT_GIT_VERSION, GoldenCase, assert_json_matches, golden_cases, golden_dir, read_json,
};

/// Where golden files live and how they are resolved (TS `GoldenOptions` plus the environment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenOptions {
    /// Golden root directory (absolute).
    pub dir: PathBuf,
    /// Version folder suffix (`2.43.0` gives `git-2.43.0`).
    pub git_version: Option<String>,
    /// Record instead of verify (TS `GOLDEN_RECORD=1`).
    pub record: bool,
    /// The version from `GITAVERSE_GOLDEN_GIT_VERSION`, used when `git_version` is `None`.
    pub env_git_version: Option<String>,
    /// The git executable probed when recording without a version.
    pub git: OsString,
}

impl GoldenOptions {
    /// Options for `dir` that verify, with no version preference and `git` from `PATH`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            git_version: None,
            record: false,
            env_git_version: None,
            git: OsString::from("git"),
        }
    }

    /// Options for `dir` from the environment: `GOLDEN_RECORD=1`,
    /// `GITAVERSE_GOLDEN_GIT_VERSION` and `GITAVERSE_TEST_GIT`.
    pub fn from_env(dir: impl Into<PathBuf>) -> Self {
        Self {
            record: is_recording_golden(),
            env_git_version: std::env::var("GITAVERSE_GOLDEN_GIT_VERSION")
                .ok()
                .filter(|v| !v.is_empty()),
            git: std::env::var_os("GITAVERSE_TEST_GIT").unwrap_or_else(|| OsString::from("git")),
            ..Self::new(dir)
        }
    }

    /// These options with an explicit version folder.
    #[must_use]
    pub fn with_version(mut self, version: &str) -> Self {
        self.git_version = Some(version.to_owned());
        self
    }
}

/// True when golden files are being (re-)recorded (`GOLDEN_RECORD=1`).
pub fn is_recording_golden() -> bool {
    std::env::var("GOLDEN_RECORD").is_ok_and(|v| v == "1")
}

/// The two files of one golden case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoldenPaths {
    /// `<name>.input`.
    pub input: PathBuf,
    /// `<name>.expected.json`.
    pub expected: PathBuf,
}

fn version_parts(v: &str) -> Vec<u64> {
    v.split(['.', '-'])
        .map(|x| x.parse::<u64>().unwrap_or(0))
        .collect()
}

/// Numeric version order (`2.9.0 < 2.39.1 < 2.43.0`), then text order.
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let (pa, pb) = (version_parts(a), version_parts(b));
    for i in 0..pa.len().max(pb.len()) {
        let d = pa
            .get(i)
            .copied()
            .unwrap_or(0)
            .cmp(&pb.get(i).copied().unwrap_or(0));
        if d.is_ne() {
            return d;
        }
    }
    a.cmp(b)
}

/// Version of `git` (`git --version`), for recording.
fn probe_git_version(git: &OsString) -> String {
    let out = std::process::Command::new(git)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("cannot run {}: {e}", git.to_string_lossy()));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.split_whitespace()
        .find_map(|word| {
            let parts: Vec<&str> = word.split('.').take(3).collect();
            let numeric = parts.len() == 3 && parts.iter().all(|p| p.parse::<u64>().is_ok());
            numeric.then(|| parts.join("."))
        })
        .unwrap_or_else(|| panic!("cannot parse git version from {text:?}"))
}

fn version_dir(opts: &GoldenOptions) -> PathBuf {
    let explicit = opts
        .git_version
        .clone()
        .or_else(|| opts.env_git_version.clone())
        .filter(|v| !v.is_empty());
    if let Some(v) = explicit {
        return opts.dir.join(format!("git-{v}"));
    }
    if opts.record {
        return opts
            .dir
            .join(format!("git-{}", probe_git_version(&opts.git)));
    }
    let mut versions: Vec<String> = fs::read_dir(&opts.dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|e| e.file_name().to_str().map(str::to_owned))
                .filter_map(|n| n.strip_prefix("git-").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    versions.sort_by(|a, b| compare_versions(a, b));
    let newest = versions.last().unwrap_or_else(|| {
        panic!(
            "no golden corpus in {}; record one with `npm run golden:record`",
            opts.dir.display()
        )
    });
    opts.dir.join(format!("git-{newest}"))
}

fn check_name(name: &str) {
    let segment_ok = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    assert!(
        name.split('/').all(segment_ok),
        "invalid golden name {name:?}"
    );
}

/// Paths of the files of golden `name` under the resolved version folder. Panics for an
/// unsafe name or (when verifying without a version) a missing corpus.
pub fn golden_paths(name: &str, opts: &GoldenOptions) -> GoldenPaths {
    check_name(name);
    let dir = version_dir(opts);
    GoldenPaths {
        input: dir.join(format!("{name}.input")),
        expected: dir.join(format!("{name}.expected.json")),
    }
}

/// The raw input of golden `name`: produced by `produce` and written when recording, read from
/// the corpus otherwise (panics when it is missing).
pub fn record_golden(
    name: &str,
    produce: impl FnOnce() -> Vec<u8>,
    opts: &GoldenOptions,
) -> Vec<u8> {
    let GoldenPaths { input, .. } = golden_paths(name, opts);
    if opts.record {
        let bytes = produce();
        if let Some(parent) = input.parent() {
            fs::create_dir_all(parent).expect("create the golden folder");
        }
        fs::write(&input, &bytes).expect("write the golden input");
        return bytes;
    }
    assert!(
        input.is_file(),
        "golden input {} is missing; record it with `npm run golden:record`",
        input.display()
    );
    fs::read(&input).expect("read the golden input")
}

/// Compares `actual` (normalised with [`to_golden_json`]) with `<name>.expected.json`, writing
/// it when recording. A mismatch panics naming the golden.
pub fn verify_golden<T: Serialize + ?Sized>(name: &str, actual: &T, opts: &GoldenOptions) {
    let GoldenPaths { expected, .. } = golden_paths(name, opts);
    let value = to_golden_json(actual);
    if opts.record {
        if let Some(parent) = expected.parent() {
            fs::create_dir_all(parent).expect("create the golden folder");
        }
        let text = format!(
            "{}\n",
            serde_json::to_string_pretty(&value).expect("serialise the golden value")
        );
        fs::write(&expected, text).expect("write the golden expectation");
        return;
    }
    assert!(
        expected.is_file(),
        "golden expectation {} is missing; record it with `npm run golden:record`",
        expected.display()
    );
    let want = read_json(&expected);
    assert_eq!(value, want, "golden {name}");
}

/// The JSON form of `value` as goldens store it. Rust values serialise through serde; the
/// `Golden*` wrappers give the TypeScript `toGoldenJson` encodings to values JSON has no form
/// for (bytes, typed arrays, maps with non-string keys, sets, big integers, non-finite
/// numbers). `None` fields with `skip_serializing_if` are dropped and `None` items are `null`,
/// as JSON does with `undefined`.
pub fn to_golden_json<T: Serialize + ?Sized>(value: &T) -> Value {
    serde_json::to_value(value).expect("golden values serialise to JSON")
}

/// Bytes as `{ "$utf8": text }` (valid UTF-8) or `{ "$hex": hex }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoldenBytes<'a>(pub &'a [u8]);

impl Serialize for GoldenBytes<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        match std::str::from_utf8(self.0) {
            Ok(text) => map.serialize_entry("$utf8", text)?,
            Err(_) => map.serialize_entry("$hex", &crate::internal::bytes::to_hex(self.0))?,
        }
        map.end()
    }
}

/// A typed array as `{ "$typed": kind, "values": [...] }` (`kind` is the TypeScript class name,
/// e.g. `Uint32Array`).
#[derive(Debug, Clone, PartialEq)]
pub struct GoldenTyped<'a, T> {
    /// The TypeScript class name.
    pub kind: &'a str,
    /// The elements.
    pub values: &'a [T],
}

impl<T: Serialize> Serialize for GoldenTyped<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("$typed", self.kind)?;
        map.serialize_entry("values", self.values)?;
        map.end()
    }
}

/// A big integer as `{ "$bigint": decimal }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoldenBigInt(pub i128);

impl Serialize for GoldenBigInt {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("$bigint", &self.0.to_string())?;
        map.end()
    }
}

/// A number; non-finite values become `{ "$number": "NaN" | "Infinity" | "-Infinity" }`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GoldenNumber(pub f64);

impl Serialize for GoldenNumber {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.is_finite() {
            return serializer.serialize_f64(self.0);
        }
        let text = if self.0.is_nan() {
            "NaN"
        } else if self.0 > 0.0 {
            "Infinity"
        } else {
            "-Infinity"
        };
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("$number", text)?;
        map.end()
    }
}

/// Map entries as `{ "$map": [[key, value], ...] }` in the given order.
#[derive(Debug, Clone, PartialEq)]
pub struct GoldenMap<'a, K, V>(pub &'a [(K, V)]);

impl<K: Serialize, V: Serialize> Serialize for GoldenMap<'_, K, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Entries<'b, K, V>(&'b [(K, V)]);
        impl<K: Serialize, V: Serialize> Serialize for Entries<'_, K, V> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
                for (k, v) in self.0 {
                    seq.serialize_element(&(k, v))?;
                }
                seq.end()
            }
        }
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("$map", &Entries(self.0))?;
        map.end()
    }
}

/// Set members as `{ "$set": [...] }` in the given order.
#[derive(Debug, Clone, PartialEq)]
pub struct GoldenSet<'a, T>(pub &'a [T]);

impl<T: Serialize> Serialize for GoldenSet<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry("$set", self.0)?;
        map.end()
    }
}

// --- chunked variants -------------------------------------------------------------------------

/// Seed of [`chunked_variants`] when none is given.
pub const DEFAULT_CHUNK_SEED: u32 = 0x5eed;

const EXHAUSTIVE_SPLIT_LIMIT: usize = 512;
const SAMPLED_SPLITS: usize = 64;
const RANDOM_VARIANTS: usize = 24;
const FIXED_SIZES: [usize; 5] = [2, 3, 7, 64, 4096];

/// Deterministic 32-bit PRNG (mulberry32), bit-identical to the TypeScript one. Each call
/// yields a value in `[0, 1)`.
#[derive(Debug, Clone)]
pub struct Mulberry32(u32);

impl Mulberry32 {
    /// A generator seeded with `seed`.
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    /// The next value in `[0, 1)`.
    pub fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 0x3d));
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }

    /// `floor(next_f64() * bound)`, the TypeScript `Math.floor(rand() * bound)`.
    fn below(&mut self, bound: usize) -> usize {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "bound is a small slice length and the product is in [0, bound)"
        )]
        let value = (self.next_f64() * bound as f64).floor() as usize;
        value
    }
}

fn cut(bytes: &[u8], points: &[usize]) -> Vec<Vec<u8>> {
    let mut out = Vec::with_capacity(points.len() + 1);
    let mut prev = 0;
    for &p in points {
        out.push(bytes[prev..p].to_vec());
        prev = p;
    }
    out.push(bytes[prev..].to_vec());
    out
}

/// Chunkings of `bytes`, each concatenating back to `bytes` (chunks are copies):
///
/// 1. the whole input as one chunk;
/// 2. one byte per chunk;
/// 3. every split into two chunks (inputs up to 512 bytes; 64 seeded split points beyond);
/// 4. empty chunks around and inside the input;
/// 5. fixed chunk sizes 2, 3, 7, 64 and 4096;
/// 6. 24 seeded random chunkings (sizes from 0 to a third of the input).
///
/// An empty input also yields "no chunks at all".
pub fn chunked_variants(bytes: &[u8], seed: u32) -> Vec<Vec<Vec<u8>>> {
    let n = bytes.len();
    let mut out = vec![vec![bytes.to_vec()]];
    if n == 0 {
        out.push(Vec::new());
        out.push(vec![Vec::new(), Vec::new()]);
        return out;
    }
    out.push(cut(bytes, &(1..n).collect::<Vec<_>>()));
    let mut rand = Mulberry32::new(seed);
    if n <= EXHAUSTIVE_SPLIT_LIMIT {
        for p in 1..n {
            out.push(cut(bytes, &[p]));
        }
    } else {
        for _ in 0..SAMPLED_SPLITS {
            let p = 1 + rand.below(n - 1);
            out.push(cut(bytes, &[p]));
        }
    }
    out.push(vec![Vec::new(), bytes.to_vec(), Vec::new()]);
    if n > 1 {
        let mid = n / 2;
        out.push(vec![
            bytes[..mid].to_vec(),
            Vec::new(),
            bytes[mid..].to_vec(),
        ]);
    }
    for size in FIXED_SIZES {
        if size >= n {
            continue;
        }
        let points: Vec<usize> = (size..n).step_by(size).collect();
        out.push(cut(bytes, &points));
    }
    let max_chunk = (n / 3).max(1);
    for _ in 0..RANDOM_VARIANTS {
        let mut points = Vec::new();
        let mut p = 0;
        loop {
            // Size 0 is allowed: consumers must tolerate empty chunks.
            p += rand.below(max_chunk + 1);
            if p >= n {
                break;
            }
            points.push(p);
        }
        out.push(cut(bytes, &points));
    }
    out
}

#[cfg(test)]
mod tests;
