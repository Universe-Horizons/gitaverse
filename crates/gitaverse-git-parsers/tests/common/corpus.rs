//! The golden corpus: every parser of the crate, fed with output recorded from real git on
//! fixture scenarios, using the exact commands (and `FormatSpec` formats) the engine runs. Port
//! of `src/__fixtures__/golden-corpus.ts` and `golden-io.ts`.
//!
//! `tests/golden.rs` verifies the recorded files (no git needed); `tests/golden_int.rs` re-runs
//! the commands with the git under test and compares with the folder of that git version.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use gitaverse_domain::ObjectFormat;
use gitaverse_git_parsers::{
    CatFileBatchParser, CatFileBatchParserOptions, CatFileRecord, CheckRefFormatParser,
    CommitRecordParser, CommitRecordParserOptions, ConfigListParser, DiffRawParser,
    FileHistoryParser, ForEachRefParser, FormatCapabilities, FormatSpec, GitVersion,
    GraphRecordParser, GraphRecordParserOptions, LsFilesParser, LsFilesParserOptions, LsTreeParser,
    RefEnrichName, RevParseParser, StashListParser, StatusV2Options, StatusV2Parser,
    StreamingParser, SubmoduleStatusParser, UnifiedDiffParser, WorktreeListParser,
    parse_git_version,
};
use gitaverse_graph::ColumnarBatch;
use gitaverse_kernel::Result;
use gitaverse_test_support::golden::golden_dir;
use serde::Serialize;
use serde_json::{Value, json};

use super::fixture::{Fixture, GitOpts, Repo, scenarios};

/// Global options the engine's command builder always passes.
const GLOBAL: [&str; 6] = [
    "-c",
    "core.quotepath=false",
    "-c",
    "color.ui=false",
    "-c",
    "diff.renames=true",
];

/// Placeholder for the temporary root directory of a fixture environment.
pub const FIXTURE_ROOT: &str = "/FIXTURE";

/// The recorded inputs of a case: `stdout` is the main input, other keys are extra inputs.
pub type Inputs = BTreeMap<String, Vec<u8>>;

type Recipe = for<'e> fn(Fixture<'e>) -> Fixture<'e>;
type RecordFn = Box<dyn Fn(&Repo<'_>, &FormatCapabilities, &Path) -> Inputs>;
type ParseFn = Box<dyn Fn(&Inputs, &FormatCapabilities, Option<&[&[u8]]>) -> Result<Value>>;

/// One golden case.
pub struct GoldenCase {
    /// Parser directory under `src` (`log`, `refs`, ...).
    pub dir: &'static str,
    /// File stem, unique within `dir`.
    pub name: String,
    pub recipe: Recipe,
    /// Runs git and returns the raw inputs.
    pub record: RecordFn,
    /// Parses the inputs; for streaming parsers `chunks` replaces the main input.
    pub parse: ParseFn,
    /// The parser is a streaming parser (chunk invariance applies).
    pub streaming: bool,
}

/// Capabilities of a git version, as the engine derives them.
pub fn caps_for(version: &GitVersion) -> FormatCapabilities {
    FormatCapabilities {
        version: version.clone(),
        ahead_behind_format: version.major > 2 || (version.major == 2 && version.minor >= 41),
    }
}

/// `git-2.43.0` -> `GitVersion`.
pub fn version_from_folder(folder: &str) -> Option<GitVersion> {
    let rest = folder.strip_prefix("git-")?;
    let mut parts = rest.split('.');
    let (major, minor, patch) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    Some(GitVersion {
        major: major.parse().ok()?,
        minor: minor.parse().ok()?,
        patch: patch.parse().ok()?,
        raw: rest.to_owned(),
    })
}

pub fn folder_for(version: &GitVersion) -> String {
    format!("git-{}.{}.{}", version.major, version.minor, version.patch)
}

/// `packages/git-cli-parsers/src/<dir>/__golden__`.
pub fn corpus_dir(dir: &str) -> PathBuf {
    golden_dir("git-cli-parsers", dir)
}

/// Version folders recorded for one parser directory.
pub fn golden_folders(dir: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(corpus_dir(dir)) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|f| version_from_folder(f).is_some())
        .collect();
    out.sort();
    out
}

/// The inputs of a recorded case, or `None` when the folder has no `<name>.expected.json`.
pub fn read_inputs(dir: &str, folder: &str, name: &str) -> Option<Inputs> {
    let base = corpus_dir(dir).join(folder);
    if !base.join(format!("{name}.expected.json")).is_file() {
        return None;
    }
    let prefix = format!("{name}.");
    let mut out = Inputs::new();
    for entry in fs::read_dir(&base).ok()? {
        let file = entry.ok()?.file_name().into_string().ok()?;
        let Some(middle) = file
            .strip_prefix(&prefix)
            .and_then(|f| f.strip_suffix(".input"))
        else {
            continue;
        };
        if middle.contains('.') {
            continue;
        }
        out.insert(middle.to_owned(), fs::read(base.join(&file)).ok()?);
    }
    let main = base.join(format!("{name}.input"));
    if main.is_file() {
        out.insert("stdout".to_owned(), fs::read(main).ok()?);
    }
    Some(out)
}

pub fn read_expected(dir: &str, folder: &str, name: &str) -> Value {
    let path = corpus_dir(dir)
        .join(folder)
        .join(format!("{name}.expected.json"));
    gitaverse_test_support::golden::read_json(&path)
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// One row per commit of the batches (port of `batchRows`, the golden view of graph batches).
pub fn batch_rows(batches: &[ColumnarBatch]) -> Value {
    let mut rows = Vec::new();
    for b in batches {
        let len = b.oid_len();
        for i in 0..b.count {
            let from = b.parent_offsets[i] as usize;
            let to = b.parent_offsets[i + 1] as usize;
            let parents: Vec<String> = (from..to)
                .map(|p| hex(&b.parent_oids[p * len..(p + 1) * len]))
                .collect();
            rows.push(json!({
                "oid": hex(&b.oids[i * len..(i + 1) * len]),
                "parents": parents,
                "time": b.author_times[i],
                "name": b.author_names[i],
                "email": b.author_emails[i],
                "subject": b.subjects[i],
                "isMerge": b.is_merge[i],
            }));
        }
    }
    Value::Array(rows)
}

/// The golden view of cat-file records (`Uint8Array` content as `{ hex }`, as `toGoldenJson`).
pub fn cat_file_json(records: &[CatFileRecord]) -> Value {
    Value::Array(
        records
            .iter()
            .map(|r| match r {
                CatFileRecord::Found {
                    oid,
                    object_type,
                    size,
                    content,
                    truncated,
                } => {
                    let mut v = json!({
                        "kind": "found",
                        "oid": oid.as_str(),
                        "type": object_type.as_str(),
                        "size": size,
                    });
                    if let Some(c) = content {
                        v["content"] = json!({ "hex": hex(c) });
                    }
                    if *truncated {
                        v["truncated"] = json!(true);
                    }
                    v
                }
                CatFileRecord::Missing { name } => json!({ "kind": "missing", "name": name }),
                CatFileRecord::Ambiguous { name } => json!({ "kind": "ambiguous", "name": name }),
            })
            .collect(),
    )
}

fn to_json<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serialisable")
}

fn main_input(inputs: &Inputs) -> &[u8] {
    inputs
        .get("stdout")
        .expect("golden case without a main input")
}

fn run(repo: &Repo<'_>, args: &[&str]) -> Vec<u8> {
    run_with(repo, args, GitOpts::default())
}

fn run_with(repo: &Repo<'_>, args: &[&str], o: GitOpts<'_>) -> Vec<u8> {
    let mut all: Vec<&str> = GLOBAL.to_vec();
    all.extend_from_slice(args);
    repo.git(&all, o).stdout
}

fn stdout_only(bytes: Vec<u8>) -> Inputs {
    Inputs::from([("stdout".to_owned(), bytes)])
}

/// Feeds `chunks` (or the main input) to a streaming parser.
fn feed<P: StreamingParser>(
    mut parser: P,
    inputs: &Inputs,
    chunks: Option<&[&[u8]]>,
) -> Result<Vec<P::Record>> {
    let mut out = Vec::new();
    match chunks {
        Some(chunks) => {
            for c in chunks {
                out.extend(parser.push(c));
            }
        }
        None => out.extend(parser.push(main_input(inputs))),
    }
    out.extend(parser.end()?);
    Ok(out)
}

fn graph_case(
    name: &str,
    recipe: Recipe,
    args: &'static [&'static str],
    format: ObjectFormat,
) -> GoldenCase {
    GoldenCase {
        dir: "log",
        name: name.to_owned(),
        recipe,
        record: Box::new(move |repo, caps, _| {
            let f = format!("--format={}", FormatSpec::graph(caps).format);
            let mut a = vec!["log", "-z", f.as_str()];
            a.extend_from_slice(args);
            stdout_only(run(repo, &a))
        }),
        // A small batch size makes every corpus file span several batches.
        parse: Box::new(move |inputs, _, chunks| {
            let parser = GraphRecordParser::new(GraphRecordParserOptions {
                batch_size: 2,
                ..GraphRecordParserOptions::new(format)
            })?;
            Ok(batch_rows(&feed(parser, inputs, chunks)?))
        }),
        streaming: true,
    }
}

fn commit_case(
    name: &str,
    recipe: Recipe,
    signatures: bool,
    args: &'static [&'static str],
) -> GoldenCase {
    GoldenCase {
        dir: "log",
        name: name.to_owned(),
        recipe,
        record: Box::new(move |repo, caps, _| {
            let f = format!(
                "--format={}",
                FormatSpec::commit_full(caps, signatures).format
            );
            let mut a = vec!["log", "-z", f.as_str()];
            a.extend_from_slice(args);
            stdout_only(run(repo, &a))
        }),
        parse: Box::new(move |inputs, _, chunks| {
            let parser = CommitRecordParser::new(CommitRecordParserOptions { signatures });
            Ok(to_json(&feed(parser, inputs, chunks)?))
        }),
        streaming: true,
    }
}

fn stash_case(name: &str, recipe: Recipe) -> GoldenCase {
    GoldenCase {
        dir: "log",
        name: name.to_owned(),
        recipe,
        record: Box::new(|repo, _, _| {
            let f = format!("--format={}", FormatSpec::stash_list().format);
            stdout_only(run(repo, &["stash", "list", "-z", &f]))
        }),
        parse: Box::new(|inputs, _, chunks| {
            Ok(to_json(&feed(StashListParser::new(), inputs, chunks)?))
        }),
        streaming: true,
    }
}

fn file_history_case(name: &str, recipe: Recipe, args: &'static [&'static str]) -> GoldenCase {
    GoldenCase {
        dir: "log",
        name: name.to_owned(),
        recipe,
        record: Box::new(move |repo, caps, _| {
            let f = format!("--format={}", FormatSpec::file_history(caps).format);
            let mut a = vec!["log", "-z", "--name-status", f.as_str()];
            a.extend_from_slice(args);
            stdout_only(run(repo, &a))
        }),
        parse: Box::new(|inputs, _, chunks| {
            Ok(to_json(&feed(FileHistoryParser::new(), inputs, chunks)?))
        }),
        streaming: true,
    }
}

fn refs_case(name: &str, recipe: Recipe, enrich: &'static [RefEnrichName]) -> GoldenCase {
    GoldenCase {
        dir: "refs",
        name: name.to_owned(),
        recipe,
        record: Box::new(move |repo, caps, _| {
            let f = format!("--format={}", FormatSpec::for_each_ref(caps, enrich).format);
            stdout_only(run(repo, &["for-each-ref", &f]))
        }),
        parse: Box::new(move |inputs, caps, chunks| {
            let parser = ForEachRefParser::new(&FormatSpec::for_each_ref(caps, enrich).atoms)?;
            Ok(to_json(&feed(parser, inputs, chunks)?))
        }),
        streaming: true,
    }
}

const STATUS_ARGS: [&str; 7] = [
    "status",
    "--porcelain=v2",
    "-z",
    "--branch",
    "--show-stash",
    "--untracked-files=all",
    "--ignored",
];

fn status_case(name: &str, recipe: Recipe) -> GoldenCase {
    GoldenCase {
        dir: "status",
        name: name.to_owned(),
        recipe,
        record: Box::new(|repo, _, _| stdout_only(run(repo, &STATUS_ARGS))),
        parse: Box::new(|inputs, _, _| {
            let opts = StatusV2Options::new(gitaverse_domain::UntrackedMode::All);
            Ok(to_json(
                &StatusV2Parser::new().parse_all(main_input(inputs), &opts)?,
            ))
        }),
        streaming: false,
    }
}

type Range = fn(&Repo<'_>) -> Vec<String>;

fn diff_cases(name: &str, recipe: Recipe, range: Range) -> [GoldenCase; 2] {
    [
        GoldenCase {
            dir: "diff",
            name: format!("raw-{name}"),
            recipe,
            record: Box::new(move |repo, _, _| {
                let revs = range(repo);
                let mut a = vec!["diff", "--raw", "-z", "--numstat", "-M"];
                a.extend(revs.iter().map(String::as_str));
                stdout_only(run(repo, &a))
            }),
            parse: Box::new(|inputs, _, _| {
                Ok(to_json(
                    &DiffRawParser::new().parse_all(main_input(inputs))?,
                ))
            }),
            streaming: false,
        },
        GoldenCase {
            dir: "diff",
            name: format!("patch-{name}"),
            recipe,
            record: Box::new(move |repo, _, _| {
                let revs = range(repo);
                let mut a = vec![
                    "diff",
                    "-p",
                    "-M",
                    "--no-ext-diff",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                ];
                a.extend(revs.iter().map(String::as_str));
                stdout_only(run(repo, &a))
            }),
            parse: Box::new(|inputs, _, chunks| {
                Ok(to_json(&feed(
                    UnifiedDiffParser::default(),
                    inputs,
                    chunks,
                )?))
            }),
            streaming: true,
        },
    ]
}

type Where = fn(&Repo<'_>, &Path) -> String;

fn rev_parse_case(name: &str, recipe: Recipe, at: Where) -> GoldenCase {
    GoldenCase {
        dir: "repo",
        name: format!("rev-parse-{name}"),
        recipe,
        record: Box::new(move |repo, _, root| {
            let cwd = at(repo, root);
            let o = GitOpts {
                cwd: Some(Path::new(&cwd)),
                stdin: None,
                expect_fail: true,
            };
            Inputs::from([
                (
                    "stdout".to_owned(),
                    run_with(repo, &RevParseParser::ARGS, o),
                ),
                (
                    "symbolic".to_owned(),
                    run_with(repo, &RevParseParser::SYMBOLIC_REF_ARGS, o),
                ),
                ("path".to_owned(), cwd.into_bytes()),
            ])
        }),
        parse: Box::new(|inputs, _, _| {
            let path =
                String::from_utf8_lossy(inputs.get("path").expect("path input")).into_owned();
            let symbolic = inputs.get("symbolic").cloned().unwrap_or_default();
            Ok(to_json(&RevParseParser::new().parse_all(
                main_input(inputs),
                &path,
                &symbolic,
            )?))
        }),
        streaming: false,
    }
}

fn simple_case(
    dir: &'static str,
    name: &str,
    recipe: Recipe,
    args: &'static [&'static str],
    parse: ParseFn,
    streaming: bool,
) -> GoldenCase {
    GoldenCase {
        dir,
        name: name.to_owned(),
        recipe,
        record: Box::new(move |repo, _, _| stdout_only(run(repo, args))),
        parse,
        streaming,
    }
}

fn unicode_changes(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::unicode_paths(b)
        .text_files(&[
            ("with space/file name.txt", "spaces changed\n"),
            ("nouveau é.txt", "untracked\n"),
        ])
        .exec(&["mv", "--", "日本語/ファイル.md", "日本語/名前 変更.md"])
        .exec(&["add", "--", "nouveau é.txt"])
}

fn crlf_changes(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::crlf(b)
        .crlf("windows.txt", "one\ntwo changed\nthree\nfour\n")
        .text_files(&[("mixed.txt", "one\r\ntwo\nthree changed\r\n")])
        .exec(&["add", "--", "windows.txt", "mixed.txt"])
        .commit("b", super::fixture::CommitOpts::default())
}

fn no_newline(b: Fixture<'_>) -> Fixture<'_> {
    b.commit_files(
        "a",
        &[
            ("both.txt", "one\ntwo"),
            ("gain.txt", "one\ntwo"),
            ("lose.txt", "one\ntwo\n"),
        ],
    )
    .commit_files(
        "b",
        &[
            ("both.txt", "one\nthree"),
            ("gain.txt", "one\ntwo\n"),
            ("lose.txt", "one\ntwo"),
        ],
    )
}

fn modes(b: Fixture<'_>) -> Fixture<'_> {
    b.commit_files("a", &[("run.sh", "echo hi\n"), ("gone.txt", "bye\n")])
        .exec(&["update-index", "--chmod=+x", "--", "run.sh"])
        .commit(
            "b",
            super::fixture::CommitOpts {
                remove: vec!["gone.txt".into()],
                files: super::fixture::files(&[("added.txt", "new\n")]),
                ..Default::default()
            },
        )
}

fn messages(b: Fixture<'_>) -> Fixture<'_> {
    use super::fixture::{CommitOpts, files};
    b.commit(
        "a",
        CommitOpts {
            files: files(&[("a.txt", "a\n")]),
            message: Some(
                "Add the first file\n\nA body paragraph\nspanning two lines.\n\nSigned-off-by: Fixture User <fixture@example.com>\nCo-authored-by: Zoë Ünicode <zoe@example.com>\n".into(),
            ),
            ..CommitOpts::default()
        },
    )
    .commit(
        "b",
        CommitOpts {
            files: files(&[("b.txt", "b\n")]),
            message: Some("Subject on\ntwo lines\n\nBody with\ttab and \u{1f600} emoji".into()),
            author: Some(("Zoë Ünicode".into(), "zoe@example.com".into())),
            ..CommitOpts::default()
        },
    )
    .commit(
        "c",
        CommitOpts {
            files: files(&[("c.txt", "c\n")]),
            message: Some("Fix ✓ émoji 😀 in subject".into()),
            ..CommitOpts::default()
        },
    )
}

fn stashes(b: Fixture<'_>) -> Fixture<'_> {
    b.commit_files("a", &[("README.md", "hello\n")])
        .stash("first wip", &[("README.md", "dirty one\n")], false)
        .stash(
            "with untracked é",
            &[
                ("README.md", "dirty two\n"),
                ("new file.txt", "untracked\n"),
            ],
            true,
        )
}

fn tagged(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::basic(b)
        .tag(
            "v1.0.0",
            Some("b"),
            Some("Release 1.0.0\n\nRelease notes\nwith two lines."),
        )
        .tag("lightweight", Some("a"), None)
        .tag("v2-one-line", None, Some("One line message"))
}

fn staged_rename(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::renames(b)
        .stash("saved", &[("new-name.txt", "stashed change\n")], false)
        .exec(&["mv", "--", "new-name.txt", "moved name.txt"])
        .text_files(&[("renamed-dir/one.txt", "modified in worktree\n")])
}

fn submodule_changes(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::submodules(b).text_files(&[
        ("vendor/lib/lib.txt", "changed inside the submodule\n"),
        (
            "vendor/lib/untracked.txt",
            "untracked inside the submodule\n",
        ),
    ])
}

fn sha256_changes(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::sha256(b).text_files(&[("README.md", "changed\n"), ("new.txt", "new\n")])
}

fn cat_file_recipe(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::basic(b)
        .commit_files("d", &[("empty.txt", "")])
        .tag("v1.0.0", Some("b"), Some("release"))
}

fn config_recipe(b: Fixture<'_>) -> Fixture<'_> {
    scenarios::basic(b)
        .config("alias.multi", "line one\nline two")
        .config("core.bare", "false")
        .exec(&["config", "--local", "section.flag", "true"])
}

const CAT_FILE_STDIN: &str =
    "HEAD\nHEAD^{tree}\nHEAD:README.md\nv1.0.0\nno-such-object\nHEAD:empty.txt\n";

fn cat_file_case(name: &str, recipe: Recipe, check: bool, stdin: &'static str) -> GoldenCase {
    GoldenCase {
        dir: "objects",
        name: name.to_owned(),
        recipe,
        record: Box::new(move |repo, _, _| {
            let mode = if check { "--batch-check" } else { "--batch" };
            stdout_only(run_with(
                repo,
                &["cat-file", mode],
                GitOpts {
                    cwd: None,
                    stdin: Some(stdin.as_bytes()),
                    expect_fail: false,
                },
            ))
        }),
        parse: Box::new(move |inputs, _, chunks| {
            let parser = CatFileBatchParser::new(CatFileBatchParserOptions {
                contents: !check,
                max_content_bytes: None,
            });
            Ok(cat_file_json(&feed(parser, inputs, chunks)?))
        }),
        streaming: true,
    }
}

fn oids(repo: &Repo<'_>, a: &str, b: &str) -> Vec<String> {
    vec![repo.oid(a), repo.oid(b)]
}

fn repo_path(repo: &Repo<'_>, _root: &Path) -> String {
    repo.path_str()
}

/// Every golden case.
pub fn golden_cases() -> Vec<GoldenCase> {
    use RefEnrichName::{AheadBehindHead, Annotation};
    let mut cases = vec![
        // log: graph tier
        graph_case(
            "graph-basic",
            scenarios::basic,
            &["--all", "--topo-order"],
            ObjectFormat::Sha1,
        ),
        graph_case(
            "graph-octopus",
            scenarios::octopus,
            &["--all", "--topo-order"],
            ObjectFormat::Sha1,
        ),
        graph_case(
            "graph-orphan",
            scenarios::orphan,
            &["--all", "--date-order"],
            ObjectFormat::Sha1,
        ),
        graph_case("graph-messages", messages, &["HEAD"], ObjectFormat::Sha1),
        graph_case(
            "graph-sha256",
            scenarios::sha256,
            &["--all"],
            ObjectFormat::Sha256,
        ),
        graph_case(
            "graph-first-parent",
            scenarios::octopus,
            &["--first-parent", "HEAD"],
            ObjectFormat::Sha1,
        ),
        // log: full commits
        commit_case(
            "commit-basic",
            scenarios::basic,
            false,
            &["--all", "--topo-order"],
        ),
        commit_case(
            "commit-messages",
            messages,
            false,
            &["--all", "--topo-order"],
        ),
        commit_case(
            "commit-octopus-signatures",
            scenarios::octopus,
            true,
            &["--all", "--topo-order"],
        ),
        commit_case(
            "commit-orphan",
            scenarios::orphan,
            false,
            &["--all", "--topo-order"],
        ),
        commit_case(
            "commit-sha256",
            scenarios::sha256,
            false,
            &["--all", "--topo-order"],
        ),
        commit_case(
            "commit-show-one",
            scenarios::basic,
            true,
            &["--no-walk", "HEAD"],
        ),
        // log: stash list
        stash_case("stash-list", stashes),
        stash_case("stash-list-empty", scenarios::basic),
        // log: file history
        file_history_case(
            "history-follow-rename",
            scenarios::renames,
            &["--follow", "--", "new-name.txt"],
        ),
        file_history_case(
            "history-directory",
            scenarios::renames,
            &["--", "renamed-dir", "dir"],
        ),
        file_history_case(
            "history-unicode",
            scenarios::unicode_paths,
            &["--", "café.txt"],
        ),
        file_history_case(
            "history-merges",
            scenarios::octopus,
            &["--", "one.txt", "two.txt"],
        ),
        // refs
        refs_case("refs-tags-enriched", tagged, &[Annotation, AheadBehindHead]),
        refs_case("refs-tracked", scenarios::tracked_branch, &[]),
        refs_case("refs-worktrees", scenarios::worktrees, &[AheadBehindHead]),
        refs_case("refs-sha256", scenarios::sha256, &[Annotation]),
        refs_case("refs-empty", scenarios::empty, &[Annotation]),
        simple_case(
            "refs",
            "check-ref-format",
            scenarios::empty,
            &["check-ref-format", "--normalize", "refs/heads//feature/x"],
            Box::new(|inputs, _, _| {
                Ok(to_json(
                    &CheckRefFormatParser::new().parse_all(main_input(inputs))?,
                ))
            }),
            false,
        ),
        // status
        status_case("status-dirty-tree", scenarios::dirty_tree),
        status_case("status-conflict", scenarios::conflict),
        status_case("status-unicode", unicode_changes),
        status_case("status-tracked", scenarios::tracked_branch),
        status_case("status-detached", scenarios::detached),
        status_case("status-empty", scenarios::empty),
        status_case("status-submodules", submodule_changes),
        status_case("status-renames-stash", staged_rename),
        status_case("status-sha256", sha256_changes),
    ];
    // diff: raw + numstat and patches of the same changes
    cases.extend(diff_cases("renames", scenarios::renames, |r| {
        oids(r, "a", "c")
    }));
    cases.extend(diff_cases("binary", scenarios::binary, |r| {
        oids(r, "a", "b")
    }));
    cases.extend(diff_cases("dirty-cached", scenarios::dirty_tree, |_| {
        vec!["--cached".into()]
    }));
    cases.extend(diff_cases(
        "dirty-worktree",
        scenarios::dirty_tree,
        |_| vec![],
    ));
    cases.extend(diff_cases("unicode", unicode_changes, |_| {
        vec!["--cached".into()]
    }));
    cases.extend(diff_cases("crlf", crlf_changes, |r| oids(r, "a", "b")));
    cases.extend(diff_cases("no-newline", no_newline, |r| oids(r, "a", "b")));
    cases.extend(diff_cases("modes", modes, |r| oids(r, "a", "b")));
    cases.extend(diff_cases("submodule", scenarios::submodules, |r| {
        vec![r.oid("a"), "HEAD".into()]
    }));
    // Unmerged paths: `git diff` would print a combined (--cc) patch, so patches compare to HEAD.
    cases.extend(diff_cases("conflict-head", scenarios::conflict, |_| {
        vec!["HEAD".into()]
    }));
    cases.extend(
        diff_cases("conflict", scenarios::conflict, |_| vec![])
            .into_iter()
            .filter(|c| c.name.starts_with("raw-")),
    );
    // repo discovery
    cases.extend([
        rev_parse_case("basic", scenarios::basic, repo_path),
        rev_parse_case("subdir", scenarios::basic, |repo, _| {
            format!("{}/src", repo.path_str())
        }),
        rev_parse_case("bare", scenarios::bare, repo_path),
        rev_parse_case("detached", scenarios::detached, repo_path),
        rev_parse_case("unborn", scenarios::empty, repo_path),
        rev_parse_case("sha256", scenarios::sha256, repo_path),
        rev_parse_case("shallow", scenarios::shallow, repo_path),
        rev_parse_case("linked-worktree", scenarios::worktrees, |_, root| {
            format!(
                "{}/repos/rev-parse-linked-worktree-worktrees/wt-1",
                root.to_str().expect("UTF-8 root")
            )
        }),
        simple_case(
            "repo",
            "config-list",
            config_recipe,
            &["config", "--list", "-z", "--show-scope", "--show-origin"],
            Box::new(|inputs, _, _| {
                Ok(to_json(
                    &ConfigListParser::new().parse_all(main_input(inputs))?,
                ))
            }),
            false,
        ),
        simple_case(
            "repo",
            "worktree-list",
            scenarios::worktrees,
            &["worktree", "list", "--porcelain", "-z"],
            Box::new(|inputs, _, _| {
                Ok(to_json(
                    &WorktreeListParser::new().parse_all(main_input(inputs))?,
                ))
            }),
            false,
        ),
        simple_case(
            "repo",
            "worktree-list-bare",
            scenarios::bare,
            &["worktree", "list", "--porcelain", "-z"],
            Box::new(|inputs, _, _| {
                Ok(to_json(
                    &WorktreeListParser::new().parse_all(main_input(inputs))?,
                ))
            }),
            false,
        ),
        GoldenCase {
            dir: "repo",
            name: "submodule-status".into(),
            recipe: submodule_changes,
            record: Box::new(|repo, _, _| {
                Inputs::from([
                    ("stdout".to_owned(), run(repo, &["submodule", "status"])),
                    (
                        "gitmodules".to_owned(),
                        run(repo, &["config", "-z", "--file", ".gitmodules", "--list"]),
                    ),
                ])
            }),
            parse: Box::new(|inputs, _, _| {
                let gitmodules = inputs.get("gitmodules").cloned().unwrap_or_default();
                Ok(to_json(
                    &SubmoduleStatusParser::new().parse_all(main_input(inputs), &gitmodules)?,
                ))
            }),
            streaming: false,
        },
        // objects
        simple_case(
            "objects",
            "ls-tree-long",
            scenarios::unicode_paths,
            &["ls-tree", "-z", "-r", "-t", "--long", "HEAD"],
            Box::new(|inputs, _, chunks| Ok(to_json(&feed(LsTreeParser::new(), inputs, chunks)?))),
            true,
        ),
        simple_case(
            "objects",
            "ls-tree-submodule",
            scenarios::submodules,
            &["ls-tree", "-z", "HEAD"],
            Box::new(|inputs, _, chunks| Ok(to_json(&feed(LsTreeParser::new(), inputs, chunks)?))),
            true,
        ),
        simple_case(
            "objects",
            "ls-tree-sha256",
            scenarios::sha256,
            &["ls-tree", "-z", "-r", "HEAD"],
            Box::new(|inputs, _, chunks| Ok(to_json(&feed(LsTreeParser::new(), inputs, chunks)?))),
            true,
        ),
        simple_case(
            "objects",
            "ls-files-unicode",
            unicode_changes,
            &["ls-files", "-z"],
            Box::new(|inputs, _, chunks| {
                Ok(to_json(&feed(LsFilesParser::default(), inputs, chunks)?))
            }),
            true,
        ),
        simple_case(
            "objects",
            "ls-files-stage-conflict",
            scenarios::conflict,
            &["ls-files", "-z", "--stage"],
            Box::new(|inputs, _, chunks| {
                let parser = LsFilesParser::new(LsFilesParserOptions { stage: true });
                Ok(to_json(&feed(parser, inputs, chunks)?))
            }),
            true,
        ),
        cat_file_case("cat-file-batch", cat_file_recipe, false, CAT_FILE_STDIN),
        cat_file_case(
            "cat-file-batch-check",
            cat_file_recipe,
            true,
            CAT_FILE_STDIN,
        ),
        cat_file_case(
            "cat-file-binary",
            scenarios::binary,
            false,
            "HEAD:image.png\nHEAD~1:image.png\n",
        ),
        // format
        simple_case(
            "format",
            "git-version",
            scenarios::empty,
            &["--version"],
            Box::new(|inputs, _, _| {
                let text = String::from_utf8_lossy(main_input(inputs)).into_owned();
                Ok(to_json(&parse_git_version(&text)?))
            }),
            false,
        ),
    ]);
    cases
}

/// Replaces every occurrence of the fixture root (and its real path) with [`FIXTURE_ROOT`].
pub fn normalize_paths(bytes: &[u8], root: &Path) -> Vec<u8> {
    let mut roots = vec![root.to_string_lossy().into_owned()];
    if let Ok(real) = fs::canonicalize(root) {
        roots.push(real.to_string_lossy().into_owned());
    }
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    roots.dedup();
    let mut out = bytes.to_vec();
    for r in roots {
        out = replace_all(&out, r.as_bytes(), FIXTURE_ROOT.as_bytes());
    }
    out
}

fn replace_all(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}
