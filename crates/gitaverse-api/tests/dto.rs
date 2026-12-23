//! Port of `packages/api/src/dto.test.ts` and `dto.prop.test.ts` (the `toJsonSafe` cases are
//! unit tests of `json_safe`). Every DTO family is also checked to survive a JSON round trip
//! unchanged (rust-coding-standards.md §14.3).

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::expect_used,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "test code"
)]

use std::collections::BTreeMap;

use gitaverse_api::{
    BlobDto, CommitDetailsDto, CommitDto, DiffDto, ErrorDto, FileDiffDto, GraphRowsDto, RefDto,
    RefsViewDto, StatusDto, dto,
};
use gitaverse_application::{
    AvatarRef, BlobText, BlobView, CommitDetailsView, CommitGraphPresence, FileDiffView,
    GraphHandle, GraphRow, GraphRowsView, RefsCounts, RefsGenerations, RefsView, RemoteRefGroup,
};
use gitaverse_domain::{
    Blob, BlobInfo, Commit, CommitSummary, ConfigEntry, ConfigScope, ConflictKind, Diff, DiffLine,
    DiffLineKind, DiffStatus, EolStyle, FileDiff, FileDiffSummary, FileEol, FileHistoryEntry,
    FileHistoryStatus, HeadKind, HeadState, Hunk, HunkHeader, Identity, IntralinePair,
    NoNewlineAtEof, ObjectFormat, Oid, Ref, RefName, RefObjectType, RefTrack, RepoId, RepoPath,
    RepoRelativePath, RepositoryInfo, RepositoryOperationState, Signature, SignatureState,
    SignatureStatus, StashRef, StatusCode, StatusEntry, StatusModes, SubmoduleStatus,
    TagAnnotation, TextEncodingName, Trailer, UntrackedMode, UpstreamStatus, WordDiffSegment,
    WordDiffSegmentKind, WorkingTreeStatus,
};
use gitaverse_graph::{
    Decoration, DecorationValue, Edge, EdgeKind, GraphOrder, OperationKind, RowLabel, RowLabelKind,
    StashRow, SyntheticRow, UNLOADED_ROW, WipCounts, WipRow,
};
use gitaverse_kernel::{
    AppError, DetailValue, ErrorCode, LogLevel, LogRecord, Message, STDERR_TAIL_MAX, Secret,
};
use proptest::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

fn oid(c: char) -> Oid {
    Oid::parse(&c.to_string().repeat(40)).unwrap()
}

fn ref_name(s: &str) -> RefName {
    RefName::parse(s).unwrap()
}

fn path(s: &str) -> RepoRelativePath {
    RepoRelativePath::parse(s).unwrap()
}

fn who() -> Signature {
    Signature {
        name: "Zoë Ünïcode".into(),
        email: "zoe@example.com".into(),
        time: 1_700_000_000,
        offset_minutes: -330,
    }
}

/// The value survives a JSON round trip unchanged (TS `schema.parse(d)` equals `d`).
fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let text = serde_json::to_string(value).unwrap();
    let back: T = serde_json::from_str(&text).unwrap();
    assert_eq!(&back, value, "{text}");
}

fn commit() -> Commit {
    Commit {
        oid: oid('a'),
        tree: oid('b'),
        parents: vec![oid('b'), oid('c')],
        author: who(),
        committer: Signature {
            name: "Committer".into(),
            ..who()
        },
        subject: "Merge branch “feature”".into(),
        body: "line 1\r\nline 2\n\nCo-authored-by: X <x@example.com>".into(),
        signature: Some(SignatureStatus {
            state: SignatureState::Good,
            signer: Some("Zoë".into()),
            key: Some("ABC".into()),
        }),
        trailers: Some(vec![Trailer::new("Co-authored-by", "X <x@example.com>")]),
    }
}

#[test]
fn commit_keeps_every_wire_field_and_drops_unknown_ones() {
    let d: CommitDto = dto::commit(&commit());
    round_trip(&d);
    assert_eq!(d.parents, ["b".repeat(40), "c".repeat(40)]);
    assert!(d.body.contains("\r\n"));
    let mut keys: Vec<String> = serde_json::to_value(&d)
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    // The set of wire fields (serde_json keeps declaration order since `preserve_order`).
    keys.sort();
    assert_eq!(
        keys,
        [
            "author",
            "body",
            "committer",
            "oid",
            "parents",
            "signature",
            "subject",
            "trailers",
            "tree"
        ]
    );
}

#[test]
fn commit_without_optional_fields() {
    let plain = Commit {
        signature: None,
        trailers: None,
        ..commit()
    };
    let d = dto::commit(&plain);
    assert!(d.signature.is_none());
    assert!(d.trailers.is_none());
    let text = serde_json::to_string(&d).unwrap();
    assert!(!text.contains("signature") && !text.contains("trailers"));
}

#[test]
fn ref_with_tracking_annotation_and_ahead_behind() {
    let r = Ref {
        name: ref_name("refs/tags/v1.0"),
        oid: oid('a'),
        object_type: RefObjectType::Tag,
        peeled: Some(oid('b')),
        is_head: false,
        upstream: Some(ref_name("refs/remotes/origin/main")),
        upstream_remote: Some("origin".into()),
        track: Some(RefTrack {
            ahead: 1,
            behind: 2,
            gone: Some(false),
        }),
        worktree_path: Some("/work tree/with spaces".into()),
        annotation: Some(TagAnnotation {
            tagger: Some(who()),
            subject: "release".into(),
            body: String::new(),
            signature: Some(SignatureStatus {
                state: SignatureState::None,
                signer: None,
                key: None,
            }),
        }),
        ahead_behind_head: Some(gitaverse_domain::AheadBehind {
            ahead: 0,
            behind: 3,
        }),
    };
    let d: RefDto = dto::reference(&r);
    round_trip(&d);
    assert_eq!(
        d.annotation.as_ref().unwrap().tagger.as_ref().unwrap().name,
        "Zoë Ünïcode"
    );
    let bare = dto::reference(&Ref {
        name: r.name.clone(),
        oid: oid('a'),
        object_type: RefObjectType::Commit,
        peeled: None,
        is_head: true,
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    });
    round_trip(&bare);
    assert_eq!(
        serde_json::to_value(&bare).unwrap(),
        json!({ "name": "refs/tags/v1.0", "oid": "a".repeat(40), "objectType": "commit", "isHead": true })
    );
}

fn local_ref() -> Ref {
    Ref {
        name: ref_name("refs/heads/main"),
        oid: oid('a'),
        object_type: RefObjectType::Commit,
        peeled: None,
        is_head: true,
        upstream: None,
        upstream_remote: None,
        track: None,
        worktree_path: None,
        annotation: None,
        ahead_behind_head: None,
    }
}

#[test]
fn refs_view_groups_remotes_and_keeps_counts_and_generations() {
    let local = local_ref();
    let d: RefsViewDto = dto::refs_view(&RefsView {
        head: HeadState {
            kind: HeadKind::Branch,
            ref_name: Some(local.name.clone()),
            oid: Some(oid('a')),
        },
        local: vec![local.clone()],
        remotes: vec![RemoteRefGroup {
            remote: "origin".into(),
            refs: vec![Ref {
                name: ref_name("refs/remotes/origin/main"),
                is_head: false,
                ..local
            }],
        }],
        tags: vec![],
        stashes: vec![StashRef {
            index: 0,
            oid: oid('b'),
            base_oid: oid('a'),
            index_oid: oid('c'),
            untracked_oid: None,
            message: "WIP on main".into(),
            time: 5,
        }],
        counts: RefsCounts {
            local: 1,
            remote: 1,
            tags: 0,
            stashes: 1,
        },
        generations: RefsGenerations {
            refs: 3,
            head: 2,
            stash: 1,
        },
    });
    round_trip(&d);
    assert_eq!(d.remotes[0].refs[0].name, "refs/remotes/origin/main");
    assert_eq!(d.counts.stashes, 1);
    assert_eq!(d.generations.refs, 3);
}

fn modes(head: &str, index: &str, worktree: &str) -> StatusModes {
    StatusModes {
        head: head.into(),
        index: index.into(),
        worktree: worktree.into(),
    }
}

#[test]
fn status_with_every_operation_kind() {
    let base = WorkingTreeStatus {
        head: HeadState {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(oid('a')),
        },
        upstream: Some(UpstreamStatus {
            ref_name: ref_name("refs/remotes/origin/main"),
            ahead: 1,
            behind: 0,
        }),
        entries: vec![
            StatusEntry {
                path: path("dir with space/ñ.txt"),
                orig_path: Some(path("old.txt")),
                index: StatusCode::Renamed,
                worktree: StatusCode::Modified,
                submodule: None,
                modes: modes("100644", "100644", "100755"),
                conflict: None,
                path_lossy: false,
            },
            StatusEntry {
                path: path("sub"),
                orig_path: None,
                index: StatusCode::Unmerged,
                worktree: StatusCode::Unmerged,
                submodule: Some(SubmoduleStatus {
                    commit_changed: true,
                    tracked_changes: false,
                    untracked_changes: true,
                }),
                modes: modes("160000", "160000", "160000"),
                conflict: Some(ConflictKind::BothModified),
                path_lossy: true,
            },
        ],
        stash_count: Some(2),
        operation: RepositoryOperationState::None,
        untracked_mode: UntrackedMode::All,
        truncated: false,
    };
    let ops = [
        RepositoryOperationState::None,
        RepositoryOperationState::Bisect,
        RepositoryOperationState::Merge {
            heads: vec![oid('a'), oid('b')],
        },
        RepositoryOperationState::Rebase {
            interactive: true,
            onto: Some(oid('a')),
            head_name: Some(ref_name("refs/heads/x")),
            current: Some(1),
            total: Some(3),
        },
        RepositoryOperationState::CherryPick { head: oid('c') },
        RepositoryOperationState::Revert { head: oid('c') },
    ];
    for operation in ops {
        let d: StatusDto = dto::status(&WorkingTreeStatus {
            operation: operation.clone(),
            ..base.clone()
        });
        round_trip(&d);
        // The DTO has the domain's JSON shape exactly.
        assert_eq!(
            serde_json::to_value(&d.operation).unwrap(),
            serde_json::to_value(&operation).unwrap()
        );
    }
    let minimal = dto::status(&WorkingTreeStatus {
        upstream: None,
        entries: vec![],
        ..base
    });
    round_trip(&minimal);
}

fn summary() -> FileDiffSummary {
    FileDiffSummary {
        path: path("a.txt"),
        orig_path: None,
        status: DiffStatus::Modified,
        similarity: None,
        additions: Some(1),
        deletions: Some(1),
        binary: false,
        mode_old: None,
        mode_new: None,
        submodule: None,
    }
}

#[test]
fn diff_file_diff_with_words_blob_and_blob_info() {
    let d: DiffDto = dto::diff(&Diff {
        files: vec![summary()],
        truncated: true,
    });
    round_trip(&d);
    let mut add = DiffLine::new(DiffLineKind::Add, "new\r");
    add.new_no = Some(1);
    add.no_newline = Some(true);
    let mut del = DiffLine::new(DiffLineKind::Del, "old\r");
    del.old_no = Some(1);
    let file = FileDiff {
        summary: summary(),
        hunks: vec![Hunk {
            header: HunkHeader {
                old_start: 1,
                old_lines: 1,
                new_start: 1,
                new_lines: 1,
                section: Some("fn()".into()),
            },
            lines: vec![del, add],
        }],
        eol: FileEol::Crlf,
        truncated: false,
        no_newline_at_eof: NoNewlineAtEof {
            old: false,
            new: true,
        },
    };
    let with_words: FileDiffDto = dto::file_diff_view(&FileDiffView {
        diff: file.clone(),
        words: Some(vec![IntralinePair {
            del_index: 0,
            add_index: 1,
            segments: vec![
                WordDiffSegment::new(WordDiffSegmentKind::Del, "old"),
                WordDiffSegment::new(WordDiffSegmentKind::Add, "new"),
            ],
            similarity: 0.2,
        }]),
    });
    round_trip(&with_words);
    assert_eq!(with_words.words.as_ref().unwrap().len(), 1);
    let text = serde_json::to_value(&with_words).unwrap();
    assert_eq!(text["path"], json!("a.txt"));
    assert_eq!(text["noNewlineAtEof"], json!({ "old": false, "new": true }));
    let no_words = dto::file_diff(&FileDiff {
        hunks: vec![],
        eol: FileEol::Lf,
        no_newline_at_eof: NoNewlineAtEof::default(),
        ..file
    });
    assert!(no_words.words.is_none());

    let blob: BlobDto = dto::blob_view(&BlobView {
        blob: Blob {
            oid: oid('a'),
            size: 2,
            bytes: vec![104, 105],
            truncated: false,
            info: BlobInfo {
                is_binary: false,
                mime: Some("text/plain".into()),
                size: 2,
            },
        },
        text: Some(BlobText {
            encoding: TextEncodingName::Utf8,
            eol: EolStyle::None,
            content: "hi".into(),
            lossy: false,
            bom: false,
        }),
    });
    round_trip(&blob);
    assert_eq!(blob.bytes, [104, 105]);
    assert_eq!(
        serde_json::to_value(&blob).unwrap()["bytes"],
        json!({ "$bin": "Uint8Array", "b64": "aGk=" })
    );
    let binary = dto::blob(&Blob {
        oid: oid('a'),
        size: 1,
        bytes: vec![0],
        truncated: true,
        info: BlobInfo {
            is_binary: true,
            mime: None,
            size: 1,
        },
    });
    assert!(binary.text.is_none());
    round_trip(&dto::blob_info(&binary.info));
}

#[test]
fn commit_details_history_entries_config_repository_and_summaries() {
    let details: CommitDetailsDto = dto::commit_details(&CommitDetailsView {
        commit: commit(),
        parents: vec![CommitSummary {
            oid: oid('b'),
            parents: vec![],
            author: who(),
            committed: Some(1_700_000_500),
            subject: "p".into(),
        }],
        refs: vec![],
        signature: Some(SignatureStatus {
            state: SignatureState::Bad,
            signer: None,
            key: None,
        }),
        files: Diff {
            files: vec![],
            truncated: false,
        },
        trailers: vec![Trailer::new("Signed-off-by", "Zoë <z@example.com>")],
        co_authors: vec![Identity::new("X", "x@example.com")],
    });
    round_trip(&details);
    let parent = serde_json::to_value(&details.parents[0]).unwrap();
    assert_eq!(parent["committed"], json!(1_700_000_500));
    assert_eq!(parent["author"]["time"], json!(1_700_000_000));
    // A core that does not send the committer's time is still understood.
    let mut older = parent;
    older.as_object_mut().unwrap().remove("committed");
    let read: gitaverse_api::CommitSummaryDto = serde_json::from_value(older).unwrap();
    assert_eq!(read.committed, None);
    let entry = dto::file_history_entry(&FileHistoryEntry {
        commit: CommitSummary {
            oid: oid('a'),
            parents: vec![],
            author: who(),
            committed: None,
            subject: "s".into(),
        },
        path: path("new.txt"),
        previous_path: Some(path("old.txt")),
        status: FileHistoryStatus::Renamed,
    });
    round_trip(&entry);
    assert_eq!(
        (entry.path.as_str(), entry.previous_path.as_deref()),
        ("new.txt", Some("old.txt"))
    );
    let config = dto::config_entry(&ConfigEntry {
        key: "user.name".into(),
        value: "Zoë".into(),
        scope: ConfigScope::Global,
        origin: "file:/h/.gitconfig".into(),
    });
    assert_eq!(
        serde_json::to_value(&config).unwrap(),
        json!({ "key": "user.name", "value": "Zoë", "scope": "global", "origin": "file:/h/.gitconfig" })
    );
    let info = RepositoryInfo {
        id: RepoId::parse("repo-1").unwrap(),
        worktree: Some(RepoPath::parse("C:\\Users\\Zoë\\my repo").unwrap()),
        git_dir: RepoPath::parse("C:\\Users\\Zoë\\my repo\\.git").unwrap(),
        common_dir: RepoPath::parse("C:\\Users\\Zoë\\my repo\\.git").unwrap(),
        is_bare: false,
        is_shallow: true,
        object_format: ObjectFormat::Sha256,
    };
    let repo = dto::repository(&info, None);
    round_trip(&repo);
    assert_eq!(repo.id, "repo-1");
    assert_eq!(repo.worktree.as_deref(), Some("C:\\Users\\Zoë\\my repo"));
    assert_eq!(dto::repository(&info, Some("repo-1~wt")).id, "repo-1~wt");
    assert_eq!(
        serde_json::to_value(dto::avatar(&AvatarRef::Initials {
            initials: "Z".into(),
            color: 3
        }))
        .unwrap(),
        json!({ "kind": "initials", "initials": "Z", "color": 3 })
    );
    let image = dto::avatar(&AvatarRef::Image {
        url: "https://x/y".into(),
        provider: "gravatar".into(),
        initials: "Z".into(),
        color: 1,
    });
    round_trip(&image);
    assert_eq!(
        serde_json::to_value(&image).unwrap()["provider"],
        json!("gravatar")
    );
}

#[test]
fn log_records_become_json_safe_and_redacted() {
    let token = Secret::new("log-token-xyz");
    let fields: BTreeMap<String, DetailValue> = [
        ("token".to_owned(), DetailValue::from(token.expose())),
        ("url".to_owned(), DetailValue::from("https://u:pw@host/x")),
        ("big".to_owned(), DetailValue::from("10")),
    ]
    .into_iter()
    .collect();
    let d = dto::log_record(&LogRecord {
        level: LogLevel::Warn,
        msg: "auth".into(),
        time: Some(std::time::Duration::from_millis(1)),
        fields,
    });
    round_trip(&d);
    let text = serde_json::to_string(&d).unwrap();
    assert!(!text.contains("log-token-xyz"));
    assert!(!text.contains("pw@"));
    assert_eq!(d.fields["big"], json!("10"));
    assert_eq!(d.time, Some(1));
}

// --- dto.error --------------------------------------------------------------------------------

#[test]
fn never_contains_a_secret_a_url_credential_or_the_cause() {
    let s = Secret::new("ghp_supersecrettoken");
    let e = AppError::new(
        ErrorCode::AuthFailed,
        Message::new("auth", "denied for {url}")
            .with_param("url", "https://me:pw@github.com/x")
            .with_param("n", 1_i64),
    )
    .with_command([
        "git".to_owned(),
        "push".to_owned(),
        format!("https://x-access-token:{}@github.com/o/r", s.expose()),
    ])
    .with_detail("password", "pw")
    .with_cause_message(s.expose());
    let d = dto::error(&e);
    round_trip(&d);
    let text = serde_json::to_string(&d).unwrap();
    assert!(!text.contains("ghp_supersecrettoken"));
    assert!(!text.contains("me:pw"));
    assert!(!text.contains("\"pw\""));
    assert!(serde_json::to_value(&d).unwrap().get("cause").is_none());
    assert_eq!(d.param("n"), Some(&json!(1)));
}

#[test]
fn masks_secrets_registered_after_the_error_was_created() {
    let e = AppError::new(ErrorCode::GitFailed, Message::new("k", "failed"))
        .with_stderr_tail("remote: token late-registered-secret-42 rejected");
    let _late = Secret::new("late-registered-secret-42");
    assert!(
        !serde_json::to_string(&dto::error(&e))
            .unwrap()
            .contains("late-registered-secret-42")
    );
}

#[test]
fn keeps_no_more_than_the_stderr_tail_and_bounds_every_other_string() {
    let head = "HEAD-MARKER";
    let e = AppError::new(ErrorCode::GitFailed, Message::new("k", "x".repeat(10_000)))
        .with_stderr_tail(format!("{head}{}TAIL", "e".repeat(20_000)))
        .with_detail("stdout", format!("{head}{}", "o".repeat(20_000)))
        .with_detail("note", "n".repeat(20_000));
    // Details may also be built by hand with oversized output.
    let forged = e
        .clone()
        .with_detail("stderr", format!("{head}{}", "s".repeat(9000)));
    for d in [dto::error(&e), dto::error(&forged)] {
        let tail = d.details["stderrTail"].as_str().unwrap();
        assert!(tail.len() <= STDERR_TAIL_MAX);
        assert!(tail.ends_with("TAIL"));
        assert!(!d.details["stdout"].as_str().unwrap().contains(head));
        assert!(d.details["note"].as_str().unwrap().len() <= STDERR_TAIL_MAX);
        assert!(d.message.fallback.len() <= STDERR_TAIL_MAX);
    }
    assert!(
        !dto::error(&forged).details["stderr"]
            .as_str()
            .unwrap()
            .contains(head)
    );
}

#[test]
fn turns_nested_errors_into_error_dtos_without_their_cause() {
    // Adapted: Rust details hold plain data (`DetailValue`), never an `AppError`; a nested error
    // DTO travels as a map and is bounded and redacted like any detail.
    let inner = ErrorDto::from_app_error(
        &AppError::new(
            ErrorCode::IndexLocked,
            Message::new("inner", "locked").with_param("p", "x"),
        )
        .with_path(".git/index.lock")
        .with_cause_message("inner cause"),
    );
    let inner_value: DetailValue =
        serde_json::from_value::<DetailMirror>(serde_json::to_value(&inner).unwrap())
            .unwrap()
            .0;
    let outer = AppError::new(ErrorCode::GitFailed, Message::new("outer", "outer"))
        .with_detail("errors", DetailValue::List(vec![inner_value.clone()]))
        .with_detail("first", inner_value);
    let d = dto::error(&outer);
    round_trip(&d);
    assert_eq!(
        d.details["first"],
        json!({
            "code": "IndexLocked",
            "message": { "key": "inner", "fallback": "locked", "params": { "p": "x" } },
            "retryable": true,
            "details": { "path": ".git/index.lock" },
        })
    );
    assert!(!serde_json::to_string(&d).unwrap().contains("inner cause"));
}

/// A `DetailValue` read from JSON (test helper).
struct DetailMirror(DetailValue);

impl<'de> serde::Deserialize<'de> for DetailMirror {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        fn conv(v: serde_json::Value) -> DetailValue {
            match v {
                serde_json::Value::Null => DetailValue::Null,
                serde_json::Value::Bool(b) => DetailValue::Bool(b),
                serde_json::Value::Number(n) => DetailValue::Int(n.as_i64().unwrap_or(0)),
                serde_json::Value::String(s) => DetailValue::Text(s),
                serde_json::Value::Array(a) => DetailValue::List(a.into_iter().map(conv).collect()),
                serde_json::Value::Object(o) => {
                    DetailValue::Map(o.into_iter().map(|(k, v)| (k, conv(v))).collect())
                }
            }
        }
        serde_json::Value::deserialize(d).map(|v| Self(conv(v)))
    }
}

// --- graph rows DTO ---------------------------------------------------------------------------

fn edge(from_lane: u16, to_lane: u16, to_row: u32, kind: EdgeKind) -> Edge {
    Edge {
        from_lane,
        to_lane,
        to_row,
        kind,
    }
}

fn view() -> GraphRowsView {
    GraphRowsView {
        from: 10,
        rows: vec![
            GraphRow {
                oid: oid('a'),
                lane: 0,
                color: 2,
                edges: vec![
                    edge(0, 0, 11, EdgeKind::Parent),
                    edge(0, 1, UNLOADED_ROW, EdgeKind::Merge),
                ],
                author_id: 7,
                time: 1_700_000_000,
                subject: "Merge “x” 🎉".into(),
                is_merge: true,
                labels: vec![RowLabel {
                    kind: RowLabelKind::Branch,
                    ref_name: Some(ref_name("refs/heads/main")),
                    name: "main".into(),
                    is_head: true,
                    grouped: vec![ref_name("refs/remotes/origin/main")],
                    decorations: vec![Decoration {
                        kind: "pr".into(),
                        text: Some("#1".into()),
                        data: Some(
                            [("open".to_owned(), DecorationValue::Bool(true))]
                                .into_iter()
                                .collect(),
                        ),
                    }],
                }],
                synthetic: None,
            },
            GraphRow {
                oid: oid('b'),
                lane: 0,
                color: 2,
                edges: vec![],
                author_id: -1,
                time: 0,
                subject: String::new(),
                is_merge: false,
                labels: vec![],
                synthetic: Some(SyntheticRow::Wip(WipRow {
                    id: "wip:/repo".into(),
                    worktree_path: RepoPath::parse("/repo").unwrap(),
                    is_main: true,
                    parent: Some(oid('a')),
                    branch: None,
                    counts: Some(WipCounts {
                        staged: 1,
                        unstaged: 2,
                        untracked: 3,
                        conflicted: 0,
                    }),
                    operation: Some(OperationKind::Merge),
                })),
            },
            GraphRow {
                oid: oid('c'),
                lane: 1,
                color: 0,
                edges: vec![edge(1, 0, 12, EdgeKind::Parent)],
                author_id: -1,
                time: 5,
                subject: "On main: wip".into(),
                is_merge: false,
                labels: vec![],
                synthetic: Some(SyntheticRow::Stash(StashRow {
                    id: format!("stash:{}", oid('c')),
                    index: 0,
                    oid: oid('c'),
                    parent: oid('a'),
                    message: "wip".into(),
                    time: 5,
                })),
            },
        ],
        authors: [(7, Identity::new("Zoë", "z@example.com"))]
            .into_iter()
            .collect(),
    }
}

#[test]
fn is_columnar_with_typed_arrays_and_validates() {
    let d: GraphRowsDto = dto::graph_rows(&view());
    round_trip(&d);
    assert!(d.issues().is_empty());
    assert_eq!(d.count, 3);
    assert_eq!(d.author_ids, [7, -1, -1]);
    assert_eq!(d.flags, [1, 0, 0]);
    assert_eq!(d.edge_offsets, [0, 2, 2, 3]);
    assert_eq!(d.edges.len(), 12);
    assert_eq!(d.edges[7], 1);
    assert_eq!(d.edges[6], 0xffff_ffff);
    assert_eq!(d.labels.iter().map(|l| l.row).collect::<Vec<_>>(), [0]);
    assert_eq!(
        d.synthetic.iter().map(|s| s.row).collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        serde_json::to_value(&d.authors).unwrap(),
        json!([{ "id": 7, "name": "Zoë", "email": "z@example.com" }])
    );
    assert_eq!(
        serde_json::to_value(&d).unwrap()["lanes"]["$bin"],
        json!("Uint32Array")
    );
}

#[test]
fn decodes_back_to_the_rows() {
    let rows = dto::graph_rows_from_dto(&dto::graph_rows(&view()));
    assert_eq!(rows.iter().map(|r| r.row).collect::<Vec<_>>(), [10, 11, 12]);
    assert_eq!(rows[0].oid, "a".repeat(40));
    assert!(rows[0].is_merge);
    assert_eq!(rows[0].author.as_ref().unwrap().name, "Zoë");
    assert_eq!(
        serde_json::to_value(&rows[0].edges).unwrap(),
        json!([
            { "fromLane": 0, "toLane": 0, "toRow": 11, "kind": "parent" },
            { "fromLane": 0, "toLane": 1, "toRow": null, "kind": "merge" },
        ])
    );
    assert_eq!(rows[0].labels[0].grouped, ["refs/remotes/origin/main"]);
    let wip = serde_json::to_value(rows[1].synthetic.as_ref().unwrap()).unwrap();
    assert_eq!(wip["kind"], json!("wip"));
    assert_eq!(wip["counts"]["untracked"], json!(3));
    assert!(rows[1].author.is_none());
    let stash = serde_json::to_value(rows[2].synthetic.as_ref().unwrap()).unwrap();
    assert_eq!(
        (stash["kind"].clone(), stash["index"].clone()),
        (json!("stash"), json!(0))
    );
}

#[test]
fn an_empty_window() {
    let d = dto::graph_rows(&GraphRowsView {
        from: 0,
        rows: vec![],
        authors: BTreeMap::new(),
    });
    round_trip(&d);
    assert!(d.issues().is_empty());
    assert_eq!(d.edge_offsets, [0]);
    assert!(dto::graph_rows_from_dto(&d).is_empty());
}

#[test]
fn the_schema_rejects_inconsistent_columns() {
    let d = dto::graph_rows(&view());
    let paths = |d: GraphRowsDto| d.issues().into_iter().map(|i| i.path).collect::<Vec<_>>();
    assert_eq!(
        paths(GraphRowsDto {
            lanes: vec![0, 0],
            ..d.clone()
        }),
        ["lanes"]
    );
    assert_eq!(
        paths(GraphRowsDto {
            edge_offsets: vec![0, 0, 0],
            ..d.clone()
        }),
        ["edgeOffsets"]
    );
    assert_eq!(
        paths(GraphRowsDto {
            edges: vec![0; 4],
            ..d.clone()
        }),
        ["edges"]
    );
    // A plain array is not a binary column.
    let mut wire_form = serde_json::to_value(&d).unwrap();
    wire_form["lanes"] = json!([0, 0, 1]);
    assert!(serde_json::from_value::<GraphRowsDto>(wire_form).is_err());
}

#[test]
fn graph_handle_carries_the_repository_id() {
    let d = dto::graph_handle(
        &GraphHandle {
            id: "graph-1".into(),
            refs_generation: 3,
            total: 10,
            complete: true,
            order: GraphOrder::Topo,
            commit_graph: CommitGraphPresence::Absent,
        },
        "repo-1",
    );
    round_trip(&d);
    assert_eq!(
        serde_json::to_value(&d).unwrap(),
        json!({
            "id": "graph-1", "repoId": "repo-1", "refsGeneration": 3, "total": 10, "complete": true,
            "order": "topo", "commitGraph": "absent",
        })
    );
}

// --- dto.prop.test.ts -------------------------------------------------------------------------

proptest! {
    #[test]
    fn never_contains_a_registered_secret_nor_more_than_the_stderr_tail(
        raw in "[a-z0-9]{12,40}",
        before in ".{0,50}",
        after in ".{0,50}",
        padding in 0..(3 * STDERR_TAIL_MAX),
        nested in any::<bool>(),
    ) {
        let s = Secret::new(raw.clone());
        let leak = format!("{before}{}{after}", s.expose());
        let mut e = AppError::new(
            ErrorCode::GitFailed,
            Message::new("k", leak.clone())
                .with_param("arg", leak.clone())
                .with_param("n", padding),
        )
        .with_stderr_tail(format!("{}{leak}", "x".repeat(padding)))
        .with_command(["git".to_owned(), "fetch".to_owned(), leak.clone()])
        .with_detail(
            "extra",
            DetailValue::Map(
                [(
                    "deep".to_owned(),
                    DetailValue::List(vec![
                        DetailValue::from(leak.clone()),
                        DetailValue::Map([("leak".to_owned(), DetailValue::from(leak.clone()))].into_iter().collect()),
                    ]),
                )]
                .into_iter()
                .collect(),
            ),
        )
        .with_cause_message(&leak);
        if nested {
            e = e.with_detail(
                "inner",
                DetailValue::Map([("stderrTail".to_owned(), DetailValue::from(leak.clone()))].into_iter().collect()),
            );
        }
        let d = dto::error(&e);
        let text = serde_json::to_string(&d).unwrap();
        prop_assert!(!text.contains(&raw));
        prop_assert!(serde_json::to_value(&d).unwrap().get("cause").is_none());
        prop_assert!(d.details["stderrTail"].as_str().unwrap().len() <= STDERR_TAIL_MAX);
    }

    #[test]
    fn decode_of_encode_of_rows_is_the_rows(
        rows in prop::collection::vec(row(), 0..40),
        from in 0usize..1_000_000,
    ) {
        let d = dto::graph_rows(&GraphRowsView { from, rows: rows.clone(), authors: BTreeMap::new() });
        prop_assert!(d.issues().is_empty());
        let back = dto::graph_rows_from_dto(&d);
        prop_assert_eq!(back.len(), rows.len());
        for (i, (r, original)) in back.iter().zip(&rows).enumerate() {
            prop_assert_eq!(r.row, (from + i) as u64);
            prop_assert_eq!(&r.oid, &original.oid.to_string());
            prop_assert_eq!(r.lane, u32::from(original.lane));
            prop_assert_eq!(r.color, u32::from(original.color));
            prop_assert_eq!(i64::from(r.author_id), original.author_id);
            prop_assert_eq!(r.time, original.time as f64);
            prop_assert_eq!(&r.subject, &original.subject);
            prop_assert_eq!(r.is_merge, original.is_merge);
            let edges: Vec<(u32, u32, Option<u32>, EdgeKind)> =
                r.edges.iter().map(|e| (e.from_lane, e.to_lane, e.to_row, e.kind)).collect();
            let expected: Vec<(u32, u32, Option<u32>, EdgeKind)> = original
                .edges
                .iter()
                .map(|e| (
                    u32::from(e.from_lane),
                    u32::from(e.to_lane),
                    (e.to_row != UNLOADED_ROW).then_some(e.to_row),
                    e.kind,
                ))
                .collect();
            prop_assert_eq!(edges, expected);
        }
    }
}

fn row() -> impl Strategy<Value = GraphRow> {
    let edge = (
        any::<u16>(),
        any::<u16>(),
        prop_oneof![0u32..0x7fff_fffe, Just(UNLOADED_ROW)],
        any::<bool>(),
    )
        .prop_map(|(f, t, r, merge)| {
            edge(
                f,
                t,
                r,
                if merge {
                    EdgeKind::Merge
                } else {
                    EdgeKind::Parent
                },
            )
        });
    (
        "[0-9a-f]{40}",
        any::<u16>(),
        0u16..1000,
        prop::collection::vec(edge, 0..6),
        -1i64..50,
        0i64..(1 << 40),
        ".{0,30}",
        any::<bool>(),
    )
        .prop_map(
            |(oid, lane, color, edges, author_id, time, subject, is_merge)| GraphRow {
                oid: Oid::parse(&oid).unwrap(),
                lane,
                color,
                edges,
                author_id,
                time,
                subject,
                is_merge,
                labels: vec![],
                synthetic: None,
            },
        )
}
