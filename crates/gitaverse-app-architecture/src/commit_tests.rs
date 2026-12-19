//! The model at a commit over the in-memory read model: listed, read and cached; a cache hit
//! reads no blob; another detectors version is a miss; `.env` values never reach the model or
//! the cache; binary and truncated blobs are skipped; unknown revisions, closed repositories and
//! cancellation; the walk rules of the working folder; excerpts read from a commit; emptying the
//! cache.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_lite::future::yield_now;
use gitaverse_arch_detect::{DETECTORS_VERSION, ReadPlan};
use gitaverse_domain::{Blob, BlobInfo, Oid, RepoRelativePath, RepositoryInfo, Revspec, TreeEntry};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result,
};
use gitaverse_ports::{BlobPort, BlobReadOptions, DocumentStorePort, TreeListing};
use gitaverse_testing::read_model::{ReadModelMethod, ScenarioBuilder, ScenarioCommit};
use proptest::prelude::*;

use super::{BLOB_AHEAD, read};
use crate::cache::model_document;
use crate::git_tests::{compose, o, rig, rig_with};
use crate::model::{ArchModel, FileRole, Wanted};
use crate::walk::{Read, Tally};

/// The marker of an `.env` value: it must never reach a model or the cache.
const MARKER: &str = "placeholder-value-marker";

/// One commit: a compose file with an API and a database, a package manifest, an `.env` file
/// with values, and an `.env.example`.
fn shop() -> ScenarioBuilder {
    ScenarioBuilder::new().commit(
        "c1",
        ScenarioCommit::new()
            .file("docker-compose.yml", compose(&["db"]))
            .file(
                "package.json",
                "{\n  \"name\": \"shop\",\n  \"version\": \"1.0.0\",\n  \"dependencies\": { \"express\": \"4.18.0\" }\n}\n",
            )
            .file("src/server.js", "const express = require('express');\nconst app = express();\napp.listen(process.env.PORT);\n")
            .file(".env", format!("PORT={MARKER}\nSECRET_NAME={MARKER}\n"))
            .file(".env.example", "PORT=placeholder\n")
            .file("README.md", "# Shop\n"),
    )
}

fn names(model: &ArchModel) -> Vec<String> {
    model
        .containers
        .iter()
        .map(|c| c.name.to_string())
        .collect()
}

#[test]
fn a_commit_is_listed_read_discovered_and_cached() {
    let b = shop();
    let data = b.build();
    let r = rig(&data);
    let found = smol::block_on(r.service.discover_at(&r.id, "HEAD", &o())).unwrap();
    assert_eq!(found.oid, b.oid("c1").as_str());
    assert!(!found.cached);
    let commit = data.commits.iter().find(|c| c.oid == b.oid("c1")).unwrap();
    assert_eq!(found.time, commit.author.time);
    // The package and the compose service built from its folder are one container.
    assert_eq!(names(&found.model), ["shop", "db"]);
    assert_eq!(found.model.detectors, DETECTORS_VERSION);
    assert_eq!(found.model.coverage.files_listed, 6);
    assert!(found.model.coverage.files_read >= 4);
    assert!(r.count(ReadModelMethod::BlobRead) >= 4);
    assert_eq!(r.cached_commits(), [b.oid("c1").as_str().to_owned()]);
}

#[test]
fn a_second_call_is_a_cache_hit_that_reads_no_blob() {
    let b = shop();
    let r = rig(&b.build());
    let first = smol::block_on(r.service.discover_at(&r.id, b.oid("c1").as_str(), &o())).unwrap();
    let (reads, lists) = (
        r.count(ReadModelMethod::BlobRead),
        r.count(ReadModelMethod::BlobLsTree),
    );
    let second = smol::block_on(r.service.discover_at(&r.id, "HEAD", &o())).unwrap();
    assert!(second.cached);
    assert_eq!(second.model, first.model);
    assert_eq!(
        (second.oid.as_str(), second.time),
        (first.oid.as_str(), first.time)
    );
    assert_eq!(r.count(ReadModelMethod::BlobRead), reads);
    assert_eq!(r.count(ReadModelMethod::BlobLsTree), lists);
}

#[test]
fn a_model_cached_by_another_detectors_version_is_a_miss() {
    let b = shop();
    let r = rig(&b.build());
    let oid = b.oid("c1");
    let mut stale = ArchModel {
        detectors: DETECTORS_VERSION + 1,
        ..ArchModel::default()
    };
    stale.system.name = "stale".into();
    let doc = serde_json::json!({
        "detectors": DETECTORS_VERSION + 1,
        "oid": oid.as_str(),
        "time": 1,
        "model": stale,
    });
    let name = model_document(
        &gitaverse_app_analysis::repo_key(&b.build().repo),
        oid.as_str(),
        DETECTORS_VERSION,
    );
    smol::block_on(r.store.write(&name, &doc, None, &o())).unwrap();
    let found = smol::block_on(r.service.discover_at(&r.id, "HEAD", &o())).unwrap();
    assert!(!found.cached);
    assert_eq!(found.model.detectors, DETECTORS_VERSION);
    assert_ne!(&*found.model.system.name, "stale");
}

#[test]
fn the_values_of_an_env_blob_never_reach_the_model_or_the_cache() {
    let b = shop();
    let r = rig(&b.build());
    let found = smol::block_on(r.service.discover_at(&r.id, "HEAD", &o())).unwrap();
    let json = serde_json::to_string(&found.model).unwrap();
    assert!(!json.contains(MARKER), "an env value reached the model");
    assert!(json.contains("SECRET_NAME"), "the env names are read");
    for name in r.store.names() {
        let doc = smol::block_on(r.store.read(&name, &o())).unwrap().unwrap();
        assert!(
            !doc.doc.to_string().contains(MARKER),
            "{name} holds an env value"
        );
    }
}

/// A blob port that answers the in-memory one's blobs, but says `truncated` for one path and
/// binary for another.
struct Twist {
    inner: Arc<dyn BlobPort>,
    truncated: &'static str,
    binary: &'static str,
}

impl BlobPort for Twist {
    fn read<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        Box::pin(async move {
            let mut blob = self.inner.read(repo, rev, path, read, opts).await?;
            if path.as_str() == self.truncated {
                blob.truncated = true;
            }
            if path.as_str() == self.binary {
                blob.info.is_binary = true;
            }
            Ok(blob)
        })
    }

    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        self.inner.info(repo, rev, path, opts)
    }

    fn ls_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        self.inner.ls_tree(repo, rev, path, opts)
    }

    fn ls_tree_recursive<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        limit: Option<usize>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        self.inner.ls_tree_recursive(repo, rev, limit, opts)
    }
}

#[test]
fn binary_and_truncated_blobs_are_skipped_and_counted() {
    let b = ScenarioBuilder::new().commit(
        "c1",
        ScenarioCommit::new()
            .file("docker-compose.yml", compose(&["db"]))
            .file(
                "services/web/package.json",
                "{ \"name\": \"web\", \"version\": \"1.0.0\" }\n",
            )
            .file(
                "services/jobs/package.json",
                "{ \"name\": \"jobs\", \"version\": \"1.0.0\" }\n",
            )
            .file(
                "services/raw/package.json",
                b"{ \"name\": \"raw\",\0 }\n".as_slice(),
            ),
    );
    let r = rig_with(&b.build(), |engine| {
        engine.blob = Arc::new(Twist {
            inner: Arc::clone(&engine.blob),
            truncated: "services/web/package.json",
            binary: "services/jobs/package.json",
        });
    });
    let found = smol::block_on(r.service.discover_at(&r.id, "HEAD", &o())).unwrap();
    let cuts: Vec<(String, String)> = found
        .model
        .coverage
        .cuts
        .iter()
        .map(|c| (c.limit.to_string(), c.detail.to_string()))
        .collect();
    assert_eq!(
        cuts,
        [
            (
                "binary files".to_owned(),
                "2 files were binary and not read".to_owned()
            ),
            (
                "bytes per file".to_owned(),
                "1 file was over the size limit".to_owned()
            ),
        ]
    );
    let json = serde_json::to_string(&found.model).unwrap();
    for name in ["\"web\"", "\"jobs\"", "\"raw\""] {
        assert!(!json.contains(name), "{name} was read");
    }
}

#[test]
fn a_commit_is_read_by_the_walk_rules_of_the_working_folder() {
    let manifest = |name: &str| format!("{{ \"name\": \"{name}\", \"version\": \"1.0.0\" }}\n");
    let b = ScenarioBuilder::new().commit(
        "c1",
        ScenarioCommit::new()
            .file("docker-compose.yml", compose(&["db"]))
            .file("services/web/package.json", manifest("web"))
            // Folders the working folder's walk never enters, committed all the same.
            .file("node_modules/left-pad/package.json", manifest("left-pad"))
            .file(".yarn/sdks/typescript/package.json", manifest("typescript"))
            .file("services/web/target/gen/package.json", manifest("generated"))
            .file("DerivedData-x/SourcePackages/package.json", manifest("derived"))
            // A folder below the root that holds a cache tag.
            .file("tools/cache/CACHEDIR.TAG", "Signature: placeholder-value\n")
            .file("tools/cache/pkg/package.json", manifest("cached"))
            // Hidden folders the walk does enter.
            .file(".github/workflows/ci.yml", "on: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo ok\n")
            // A cache tag at the root is not a reason to skip the repository.
            .file("CACHEDIR.TAG", "Signature: placeholder-value\n"),
    );
    let r = rig(&b.build());
    let found = smol::block_on(r.service.discover_at(&r.id, "HEAD", &o())).unwrap();
    // The compose file, web's manifest, the workflow and the root's tag.
    assert_eq!(found.model.coverage.files_listed, 4);
    let json = serde_json::to_string(&found.model).unwrap();
    for name in ["left-pad", "typescript", "generated", "cached", "derived"] {
        assert!(
            !json.contains(name),
            "{name} was read from a folder the walk skips"
        );
    }
    assert!(json.contains("services/web"), "web's manifest is read");
    assert!(
        !found.model.pipelines.is_empty(),
        "the workflow under .github is read"
    );
}

#[test]
fn an_unknown_revision_a_closed_repository_and_a_cancelled_call_fail() {
    let b = shop();
    let r = rig(&b.build());
    let code = |e: AppError| e.code();
    assert_eq!(
        code(smol::block_on(r.service.discover_at(&r.id, "no-such-branch", &o())).unwrap_err()),
        ErrorCode::UnknownRevision
    );
    assert_eq!(
        code(smol::block_on(r.service.discover_at(&r.id, "-x", &o())).unwrap_err()),
        ErrorCode::InvalidArgument
    );
    let closed = gitaverse_domain::RepoId::parse("closed-repo").unwrap();
    let e = smol::block_on(r.service.discover_at(&closed, "HEAD", &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert_eq!(e.message().key, "architecture.repoNotOpen");
    let token = CancellationToken::new();
    token.cancel();
    let e = smol::block_on(
        r.service
            .discover_at(&r.id, "HEAD", &CallOptions::with_cancel(token)),
    )
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(r.cached_commits(), Vec::<String>::new());
}

#[test]
fn an_excerpt_is_read_from_a_commit_with_the_values_of_an_env_file_masked() {
    let b = shop().commit(
        "c2",
        ScenarioCommit::new()
            .delete("src/server.js")
            .file("README.md", "# Shop\n\nNow smaller.\n"),
    );
    let r = rig(&b.build());
    let x =
        |rev: &str, path: &str| smol::block_on(r.service.excerpt_at(&r.id, rev, path, 1, 1, &o()));
    // A file deleted since is read from the commit that has it.
    let old = x(b.oid("c1").as_str(), "src/server.js").unwrap();
    assert_eq!(old.path, "src/server.js");
    assert_eq!(old.cited_start, 1);
    assert!(old.lines[0].contains("express"));
    let e = x("HEAD", "src/server.js").unwrap_err();
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert_eq!(e.message().key, "architecture.excerpt.missing");
    let env = x("HEAD", ".env").unwrap();
    assert!(env.masked);
    assert!(!env.lines.concat().contains(MARKER));
    assert_eq!(
        x("HEAD", "../x").unwrap_err().code(),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        x("nope", "README.md").unwrap_err().code(),
        ErrorCode::UnknownRevision
    );
}

#[test]
fn clearing_the_cache_removes_every_model() {
    let b = shop();
    let r = rig(&b.build());
    smol::block_on(r.service.discover_at(&r.id, "HEAD", &o())).unwrap();
    assert_ne!(r.store.names(), Vec::<String>::new());
    smol::block_on(r.service.clear_cache(&o())).unwrap();
    assert_eq!(r.store.names(), Vec::<String>::new());
    assert!(
        !smol::block_on(r.service.discover_at(&r.id, "HEAD", &o()))
            .unwrap()
            .cached
    );
}

// ------------------------------------------------------------------ reading blobs ahead

/// What the blob port of the property below answers for one path.
#[derive(Debug, Clone)]
enum Answer {
    /// A text of this many bytes.
    Text(usize),
    /// Binary content of this many bytes.
    Binary(usize),
    /// Cut at its limit.
    Truncated,
    /// No such blob.
    Missing,
    /// It cannot be read.
    Fails,
}

/// A blob port that answers from a table after a pseudo-random number of yields (0 to 20, from
/// a seed), records every read as it is made and counts the reads in flight.
struct Shuffled {
    answers: HashMap<String, Answer>,
    seed: u64,
    made: Mutex<u64>,
    reads: Mutex<Vec<String>>,
    in_flight: Mutex<(usize, usize)>,
    cancel_on_read: Option<(usize, CancellationToken)>,
}

impl Shuffled {
    fn new(answers: HashMap<String, Answer>, seed: u64) -> Self {
        Self {
            answers,
            seed,
            made: Mutex::new(0),
            reads: Mutex::default(),
            in_flight: Mutex::new((0, 0)),
            cancel_on_read: None,
        }
    }

    fn reads(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }

    fn most_in_flight(&self) -> usize {
        self.in_flight.lock().unwrap().1
    }
}

/// One step of the `SplitMix64` generator.
fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn text_of(path: &str, n: usize) -> Vec<u8> {
    format!("NAME_{path}=v\n").bytes().cycle().take(n).collect()
}

fn error(code: ErrorCode) -> AppError {
    AppError::new(
        code,
        Message::new("testing.shuffled", "The blob cannot be read."),
    )
}

impl BlobPort for Shuffled {
    fn read<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        let made = {
            let mut made = self.made.lock().unwrap();
            *made += 1;
            *made
        };
        let yields = mix(self.seed ^ made) % 21;
        let count = {
            let mut reads = self.reads.lock().unwrap();
            reads.push(path.as_str().to_owned());
            reads.len()
        };
        if let Some((at, token)) = &self.cancel_on_read
            && *at == count
        {
            token.cancel();
        }
        {
            let mut flight = self.in_flight.lock().unwrap();
            flight.0 += 1;
            flight.1 = flight.1.max(flight.0);
        }
        let answer = self.answers.get(path.as_str()).cloned();
        let max = read.max_bytes.unwrap_or(u64::MAX);
        Box::pin(async move {
            for _ in 0..yields {
                yield_now().await;
            }
            self.in_flight.lock().unwrap().0 -= 1;
            opts.cancel.check()?;
            let (bytes, binary, truncated) = match answer {
                Some(Answer::Text(n)) => (text_of(path.as_str(), n), false, false),
                Some(Answer::Binary(n)) => (vec![0; n], true, false),
                Some(Answer::Truncated) => (text_of(path.as_str(), 4), false, true),
                Some(Answer::Fails) => return Err(error(ErrorCode::Io)),
                Some(Answer::Missing) | None => return Err(error(ErrorCode::NotFound)),
            };
            let size = u64::try_from(bytes.len()).unwrap();
            let cut = truncated || size > max;
            let bytes = if size > max {
                bytes[..usize::try_from(max).unwrap()].to_vec()
            } else {
                bytes
            };
            Ok(Blob {
                oid: Oid::parse(&"ab".repeat(20)).unwrap(),
                size,
                bytes,
                truncated: cut,
                info: BlobInfo {
                    is_binary: binary,
                    mime: None,
                    size,
                },
            })
        })
    }

    fn info<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _rev: &'a Revspec,
        _path: &'a RepoRelativePath,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        Box::pin(std::future::ready(Err(error(ErrorCode::NotFound))))
    }

    fn ls_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _rev: &'a Revspec,
        _path: Option<&'a RepoRelativePath>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn ls_tree_recursive<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _rev: &'a Revspec,
        _limit: Option<usize>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<TreeListing>> {
        Box::pin(std::future::ready(Ok(TreeListing::default())))
    }
}

/// The reading of a commit's blobs one at a time, as it was before they were read ahead, kept
/// verbatim as the reference of the property below.
async fn one_blob_at_a_time(
    blob: &dyn BlobPort,
    info: &RepositoryInfo,
    rev: &Revspec,
    listed: &[crate::model::TreeEntry],
    plan: &ReadPlan,
    max_total_bytes: u64,
    opts: &CallOptions,
) -> Result<Read> {
    let sizes: std::collections::BTreeMap<&str, u64> = listed
        .iter()
        .filter_map(|t| t.size.map(|s| (&*t.path, s)))
        .collect();
    let mut out = Read::default();
    let mut tally = Tally::default();
    for w in &plan.wanted {
        opts.cancel.check()?;
        let size = sizes.get(&*w.path).copied().unwrap_or(0);
        if size > w.max_bytes {
            tally.too_long += 1;
            continue;
        }
        if tally.over(size, max_total_bytes) {
            continue;
        }
        let Ok(path) = RepoRelativePath::parse(&w.path) else {
            tally.unreadable += 1;
            continue;
        };
        let options = BlobReadOptions {
            max_bytes: Some(w.max_bytes),
        };
        let found = match blob.read(info, rev, &path, &options, opts).await {
            Ok(found) => found,
            Err(e) if e.code() == ErrorCode::Cancelled => return Err(e),
            Err(e) if e.code() == ErrorCode::NotFound => continue,
            Err(e) => {
                tracing::debug!(path = %w.path, code = %e.code(), "architecture: a blob cannot be read");
                tally.unreadable += 1;
                continue;
            }
        };
        if found.truncated {
            tally.too_long += 1;
            continue;
        }
        if found.info.is_binary {
            tally.binary += 1;
            continue;
        }
        tally.keep(w, &found.bytes, &mut out.files);
    }
    out.cuts = tally.cuts(max_total_bytes);
    Ok(out)
}

fn answer() -> impl Strategy<Value = Answer> {
    prop_oneof![
        6 => (0_usize..60).prop_map(Answer::Text),
        1 => (1_usize..30).prop_map(Answer::Binary),
        1 => Just(Answer::Truncated),
        1 => Just(Answer::Missing),
        1 => Just(Answer::Fails),
    ]
}

/// One planned file of the property below: its answer, the size its listing gives (none, its
/// real size or another), whether its path is valid, and its limit.
fn planned_blob() -> impl Strategy<Value = (Answer, Option<u64>, bool, u64)> {
    (
        answer(),
        proptest::option::of(0_u64..80),
        prop_oneof![9 => Just(true), 1 => Just(false)],
        4_u64..64,
    )
}

/// The repository of the property below (the blob port does not look at it).
fn repository() -> RepositoryInfo {
    shop().build().repo
}

/// The table, the listing and the plan of `spec`: `f000.txt`, ... (or `../f000.txt`, an invalid
/// path).
fn blobs_of(
    spec: &[(Answer, Option<u64>, bool, u64)],
) -> (
    HashMap<String, Answer>,
    Vec<crate::model::TreeEntry>,
    ReadPlan,
) {
    let mut answers = HashMap::new();
    let mut listed = Vec::new();
    let mut wanted = Vec::new();
    for (i, (a, size, valid, max_bytes)) in spec.iter().enumerate() {
        let path = if *valid {
            format!("f{i:03}.txt")
        } else {
            format!("../f{i:03}.txt")
        };
        answers.insert(path.clone(), a.clone());
        listed.push(crate::model::TreeEntry {
            path: Arc::from(path.as_str()),
            size: *size,
        });
        wanted.push(Wanted {
            path: Arc::from(path.as_str()),
            role: FileRole::Manifest,
            max_bytes: *max_bytes,
        });
    }
    let plan = ReadPlan {
        wanted,
        ..ReadPlan::default()
    };
    (answers, listed, plan)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    /// Reading blobs ahead, with any completion order, keeps the files and the cuts of reading
    /// one blob at a time.
    #[test]
    fn reading_blobs_ahead_decides_as_reading_one_at_a_time(
        spec in proptest::collection::vec(planned_blob(), 0..40),
        max_total in 0_u64..1_500,
        seed in any::<u64>(),
    ) {
        let info = repository();
        let rev = Revspec::parse("HEAD").unwrap();
        let (answers, listed, plan) = blobs_of(&spec);
        let reference = Shuffled::new(answers.clone(), seed);
        let expected = smol::block_on(one_blob_at_a_time(
            &reference, &info, &rev, &listed, &plan, max_total, &o(),
        ))
        .unwrap();
        let ahead = Shuffled::new(answers, seed);
        let got = smol::block_on(read(&ahead, &info, &rev, &listed, &plan, max_total, &o()))
            .unwrap();
        prop_assert_eq!(got, expected);
        prop_assert!(ahead.most_in_flight() <= BLOB_AHEAD);
    }
}

#[test]
fn no_blob_is_read_for_a_file_the_bytes_in_all_leave_out_and_a_stop_starts_no_more() {
    let spec: Vec<(Answer, Option<u64>, bool, u64)> = (0..30)
        .map(|_| (Answer::Text(10), Some(10), true, 64))
        .collect();
    let (answers, listed, plan) = blobs_of(&spec);
    let info = repository();
    let rev = Revspec::parse("HEAD").unwrap();
    let port = Shuffled::new(answers.clone(), 61);
    let r = smol::block_on(read(&port, &info, &rev, &listed, &plan, 205, &o())).unwrap();
    assert_eq!(r.files.len(), 20);
    let kept: Vec<String> = r.files.iter().map(|f| f.path.to_string()).collect();
    assert_eq!(port.reads(), kept, "exactly the blobs kept were read");

    let token = CancellationToken::new();
    let mut port = Shuffled::new(answers, 67);
    port.cancel_on_read = Some((3, token.clone()));
    let e = smol::block_on(read(
        &port,
        &info,
        &rev,
        &listed,
        &plan,
        u64::MAX,
        &CallOptions::with_cancel(token),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(port.reads().len(), 3, "no blob was read after the stop");
}
