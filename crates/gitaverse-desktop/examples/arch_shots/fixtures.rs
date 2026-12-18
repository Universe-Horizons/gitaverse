//! Data invented for the pictures (a folder home, an Export plan) and the fake bridge that serves
//! a saved model.

use std::path::Path;
use std::sync::Arc;

use gitaverse_ui_model::architecture::{
    ArchDiscovery, ArchDocument, ArchDrift, ArchExportPlan, ArchExportRequest, ArchRootSummary,
    ArchSource, ArchSummary, EXPORT_CHANGES_DISABLED, Excerpt, ExportChange, ExportChangesChoice,
    ExportChoice, ExportDialog, ExportFile, PinnedBaseline, SavedFile,
};
use gitaverse_ui_model::test_support::{FakeBridge, bridge_error};
use gitaverse_ui_model::{
    AppStore, FolderHome, FolderRepo, FolderRepoKind, FolderRepoRow, FolderRepoSummary,
    FolderRepos, FolderSummary, LastCommit, Modal, ScanStatus, ServicesState, SummaryState, Tab,
    TabKind, folder_tab_id, services_line,
};

/// The fake bridge's path of the repository that holds the saved model.
pub(crate) const OWN_ROOT: &str = "/home/ana/code/gitaverse";

/// A fictional folder with three repositories and their services lines (ui-spec.md section 12),
/// shown on a folder tab in front.
pub(crate) fn folder_home(store: &AppStore) {
    const FOLDER: &str = "/home/alex/code/workspace";
    const DAY: i64 = 86_400_000;
    let now = store.now_ms();
    let repo = |rel: &str| FolderRepo {
        path: format!("{FOLDER}/{rel}"),
        rel: rel.to_owned(),
        kind: FolderRepoKind::Repository,
        via_symlink: false,
        depth: 1,
    };
    let summary = |rel: &str, branch: &str, changed: u32| {
        SummaryState::Ready(FolderRepoSummary {
            path: format!("{FOLDER}/{rel}"),
            branch: Some(branch.to_owned()),
            changed,
            dirty: changed > 0,
            last_commit: Some(LastCommit {
                oid: "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned(),
                summary: "fix login".to_owned(),
                author: "Alex Example".to_owned(),
                time_ms: now - 2 * DAY,
            }),
            ..FolderRepoSummary::default()
        })
    };
    let line =
        |s: &ArchRootSummary| services_line(s).map_or(ServicesState::Nothing, ServicesState::Ready);
    let names = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let shop = ArchRootSummary {
        root: format!("{FOLDER}/shop"),
        source: ArchSource::Saved,
        services: names(&["api", "web", "worker"]),
        data_stores: names(&["PostgreSQL", "Redis"]),
        externals: names(&["Stripe", "SendGrid"]),
        caches_only: false,
        counts: ArchSummary {
            services: 3,
            data_stores: 2,
            external_systems: 2,
            ..ArchSummary::default()
        },
        drift: Some(ArchDrift {
            added: 1,
            removed: 1,
        }),
    };
    let billing = ArchRootSummary {
        root: format!("{FOLDER}/billing"),
        source: ArchSource::Quick,
        services: names(&["billing"]),
        data_stores: names(&["Redis"]),
        externals: names(&[
            "Stripe",
            "Amazon S3",
            "Sentry",
            "Twilio",
            "Slack",
            "Datadog",
        ]),
        caches_only: true,
        counts: ArchSummary {
            services: 1,
            data_stores: 1,
            external_systems: 9,
            ..ArchSummary::default()
        },
        drift: None,
    };
    let rows = vec![
        FolderRepoRow {
            repo: repo("shop"),
            summary: summary("shop", "main", 3),
            services: line(&shop),
        },
        FolderRepoRow {
            repo: repo("billing"),
            summary: summary("billing", "feature/invoices", 0),
            services: line(&billing),
        },
        FolderRepoRow {
            repo: repo("notes"),
            summary: summary("notes", "main", 0),
            services: ServicesState::Nothing,
        },
    ];
    store.update(|s| {
        s.tabs.push(Tab {
            id: folder_tab_id(FOLDER),
            name: "workspace".to_owned(),
            kind: TabKind::Folder,
            path: Some(FOLDER.to_owned()),
            repo_id: None,
        });
        s.active = s.tabs.len() - 1;
        s.no_git.insert(FOLDER.to_owned());
        s.folder_homes.insert(
            FOLDER.to_owned(),
            FolderHome {
                summary: Some(FolderSummary {
                    files: 12,
                    folders: 3,
                    drawings: 0,
                    last_edited_ms: Some(now),
                    ..FolderSummary::default()
                }),
                error: None,
            },
        );
        s.folder_repos.insert(
            FOLDER.to_owned(),
            FolderRepos {
                status: ScanStatus::Done,
                rows,
                ..FolderRepos::default()
            },
        );
        true
    });
}

/// An invented Export plan: a new document and a link in the README, with a short preview.
fn export_plan() -> ArchExportPlan {
    ArchExportPlan {
        files: vec![
            ExportFile {
                path: "docs/architecture.md".to_owned(),
                exists: false,
                change: ExportChange::NewFile,
                lines: 214,
                region_lines: 214,
            },
            ExportFile {
                path: "README.md".to_owned(),
                exists: true,
                change: ExportChange::LinkAdded,
                lines: 341,
                region_lines: 1,
            },
        ],
        preview: Arc::from(
            "## Architecture\n\n### What changed since v1.2.0\n\n```mermaid\nflowchart LR\n  web[\"web\"] --> api[\"api\"]\n  api --> db[(\"db\")]\n```\n",
        ),
        recommended: ExportChoice::Docs,
        readme_lines: Some(340),
    }
}

/// The three choices of "What changed since" the pictures show.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ExportCase {
    /// On, pinned to the tag v1.2.0, with the link to the view's own baseline.
    OnWithLink,
    /// Off, pinned to a commit.
    Off,
    /// Nothing to pin: disabled with its reason.
    Disabled,
}

/// Opens the Export dialog over the invented plan with `case`'s choice (the demo writes no files
/// and answers Export with a toast, so the dialog is put in the store directly).
pub(crate) fn show_export(store: &AppStore, case: ExportCase) {
    let pin = |rev: &str, label: &str| PinnedBaseline {
        rev: rev.to_owned(),
        label: label.to_owned(),
    };
    let commit = || {
        pin(
            "1ec0ffee5c0ffee5c0ffee5c0ffee5c0ffee5c0f",
            "1ec0ffe, 21 Sep 2026",
        )
    };
    let choice = match case {
        ExportCase::OnWithLink => ExportChangesChoice {
            pinned: Some(pin("v1.2.0", "v1.2.0")),
            on: true,
            view_choice: Some(commit()),
            disabled: None,
        },
        ExportCase::Off => ExportChangesChoice {
            pinned: Some(commit()),
            on: false,
            view_choice: None,
            disabled: None,
        },
        ExportCase::Disabled => ExportChangesChoice {
            pinned: None,
            on: false,
            view_choice: None,
            disabled: Some(EXPORT_CHANGES_DISABLED.to_owned()),
        },
    };
    store.close_all_overlays();
    store.update(|s| {
        let Some(key) = s.architecture_key() else {
            return false;
        };
        let Some(v) = s.architecture.views.get_mut(&key) else {
            return false;
        };
        v.export = Some((
            ArchExportRequest::default(),
            ExportDialog::Ready(Arc::new(export_plan())),
        ));
        v.export_changes = Some(choice);
        s.modal = Some(Modal::ArchExport);
        true
    });
}

/// A fake bridge whose one repository, named gitaverse, discovers `document`'s model. It answers
/// an excerpt nobody gave it with an error, never with the fake's two default lines: a scene
/// gives the lines of the row it opens (`excerpt_of`) before it selects.
pub(crate) fn model_bridge(document: &ArchDocument) -> Arc<FakeBridge> {
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        b.launch = vec![OWN_ROOT.to_owned()];
        // The fake repository's tab carries this repository's name (its history stays the fake
        // bridge's few commits; only Architecture is looked at).
        "gitaverse".clone_into(&mut b.snap.name);
        b.architecture.excerpt_result = Err(bridge_error(
            "NotFound",
            "the harness gave no lines for this row",
        ));
        OWN_ROOT.clone_into(&mut b.snap.path);
        b.architecture.discoveries.insert(
            OWN_ROOT.to_owned(),
            Ok(ArchDiscovery {
                model: Arc::new(document.model.clone()),
                saved: SavedFile::Missing,
                saved_document: None,
            }),
        );
    }
    bridge
}

/// The cited lines `start`.. (`lines` of them) of `path` below `root`, with three lines of
/// context on each side, as the core reads them.
pub(crate) fn excerpt_of(root: &Path, path: &str, (start, lines): (u32, u32)) -> Excerpt {
    let text = std::fs::read_to_string(root.join(path))
        .unwrap_or_else(|e| panic!("{}: {e}", root.join(path).display()));
    let all: Vec<&str> = text.lines().collect();
    let total = u32::try_from(all.len()).unwrap();
    let first = start.saturating_sub(3).max(1);
    let last = total.min(start + lines.max(1) - 1 + 3);
    Excerpt {
        path: path.to_owned(),
        first_line: first,
        lines: all[(first - 1) as usize..last as usize]
            .iter()
            .map(|l| (*l).to_owned())
            .collect(),
        cited_start: start,
        cited_lines: lines.max(1),
        masked: false,
    }
}

/// The fake bridge's path of the polyglot shop.
pub(crate) const POLYGLOT_ROOT: &str = "/home/ana/code/polyglot-shop";

/// The golden model of the polyglot shop's `version` (`v1`, `v3`), as the detectors' own tests
/// pin it.
fn polyglot_model(version: &str) -> gitaverse_ui_model::architecture::ArchModel {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../gitaverse-arch-detect/tests/golden/models/polyglot-{version}.expected.json"
    ));
    let model =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let text = format!(
        "{{\"schema\":\"gitaverse.architecture\",\"version\":1,\"model\":{model},\
         \"overrides\":{{}},\"export\":{{\"sections\":{{\"context\":true,\"containers\":true,\
         \"components\":true,\"data\":true,\"flows\":true,\"pipelines\":true,\"evidence\":true}}}}}}"
    );
    ArchDocument::from_json(&text)
        .unwrap_or_else(|e| panic!("{}: {e:?}", path.display()))
        .model
}

/// A fake bridge serving the polyglot shop of the detectors' fixtures as a repository: v3's
/// model as its discovery and as HEAD's, v1's as the commit of 30 days ago (scripted as the
/// store's tests of wave 4 script `architecture_at` and `architecture_baselines`), and the
/// commit that removed the mailer.
pub(crate) fn polyglot_bridge() -> Arc<FakeBridge> {
    use gitaverse_ui_model::architecture::{
        ArchBaseline, ArchBaselines, ArchCommit, ArchRemovals, ArchRemovedBy, DAY_MS,
    };
    const HEAD: &str = "3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c";
    const V2: &str = "2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b";
    const V1: &str = "1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a";
    let now = gitaverse_ui_model::demo::DEMO_NOW;
    let v1 = Arc::new(polyglot_model("v1"));
    let v3 = Arc::new(polyglot_model("v3"));
    let commit = |oid: &str, days: i64, summary: &str| ArchCommit {
        oid: oid.to_owned(),
        time_ms: now - days * DAY_MS,
        summary: summary.to_owned(),
    };
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        b.launch = vec![POLYGLOT_ROOT.to_owned()];
        "polyglot-shop".clone_into(&mut b.snap.name);
        POLYGLOT_ROOT.clone_into(&mut b.snap.path);
        let a = &mut b.architecture;
        a.discoveries.insert(
            POLYGLOT_ROOT.to_owned(),
            Ok(ArchDiscovery {
                model: Arc::clone(&v3),
                saved: SavedFile::Missing,
                saved_document: None,
            }),
        );
        a.baselines.insert(
            POLYGLOT_ROOT.to_owned(),
            Ok(ArchBaselines {
                head: Some(commit(HEAD, 1, "Shop v3")),
                days_ago: [(30, commit(V1, 31, "Shop v1"))].into_iter().collect(),
                ..ArchBaselines::default()
            }),
        );
        a.at.insert(
            (POLYGLOT_ROOT.to_owned(), "HEAD".to_owned()),
            Ok(ArchBaseline {
                model: Arc::clone(&v3),
                oid: HEAD.to_owned(),
                time_ms: now - DAY_MS,
            }),
        );
        a.at.insert(
            (POLYGLOT_ROOT.to_owned(), V1.to_owned()),
            Ok(ArchBaseline {
                model: Arc::clone(&v1),
                oid: V1.to_owned(),
                time_ms: now - 31 * DAY_MS,
            }),
        );
        // The api's first evidence row opens on its cited lines in v3's files.
        let api = v3.containers.iter().find(|c| &*c.name == "api");
        if let Some(first) = api.and_then(|c| {
            gitaverse_ui_model::architecture::evidence_of(&v3, &c.id)
                .into_iter()
                .next()
        }) {
            let v3_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../gitaverse-arch-detect/tests/fixtures/polyglot/v3");
            a.excerpt_result = Ok(excerpt_of(
                &v3_dir,
                &first.path,
                first.lines.map_or((1, 1), |l| (l.start, l.lines)),
            ));
        }
        let mailer = v1
            .containers
            .iter()
            .find(|c| &*c.name == "mailer")
            .map(|c| c.id.clone());
        a.removals.insert(
            (POLYGLOT_ROOT.to_owned(), V1.to_owned()),
            Ok(ArchRemovals {
                base: V1.to_owned(),
                parts: mailer
                    .into_iter()
                    .map(|id| {
                        (
                            id,
                            ArchRemovedBy {
                                by_oid: HEAD.to_owned(),
                                by_summary: "Shop v3".to_owned(),
                                last_oid: V2.to_owned(),
                                exact: true,
                            },
                        )
                    })
                    .collect(),
            }),
        );
    }
    bridge
}

// ------------------------------------------------------------------ wave 5: flows with Claude

/// The folder of the polyglot shop v3 of the detectors' fixtures.
pub(crate) fn polyglot_v3_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../gitaverse-arch-detect/tests/fixtures/polyglot/v3")
}

/// Lines of context before and after cited lines (the core's `CONTEXT_LINES`).
const FLOW_CONTEXT_LINES: u32 = 12;
/// The most lines of one window (the core's `MAX_WINDOW_LINES`).
const FLOW_MAX_WINDOW_LINES: u32 = 120;
/// The most characters of a window line (the core's `MAX_LINE_CHARS`).
const FLOW_MAX_LINE_CHARS: usize = 400;
/// Bytes per token of the estimate (the core's `BYTES_PER_TOKEN`).
const FLOW_BYTES_PER_TOKEN: f64 = 3.5;
/// The fence id of the rebuilt preview: the core draws a random one per request.
const FLOW_FENCE: &str = "gv-3f9a0c7d5b2e4a6f8c1d0e9b7a5f3c21";

/// The relations whose evidence gives windows (the core's `WINDOW_RELATIONS`).
const FLOW_WINDOW_RELATIONS: [gitaverse_ui_model::architecture::RelationKind; 7] = {
    use gitaverse_ui_model::architecture::RelationKind as K;
    [
        K::Calls,
        K::ReadsWrites,
        K::Publishes,
        K::Consumes,
        K::Sends,
        K::Authenticates,
        K::Webhook,
    ]
};

/// Whether the detectors read `path` as source code: the core asks the plan of
/// `gitaverse-arch-detect`; for the shop's files its extension and the test rule say the same.
fn flow_source(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    let code = matches!(
        ext,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "rs" | "java" | "kt" | "cs"
    );
    let test = path
        .split('/')
        .any(|s| matches!(s, "tests" | "test" | "__tests__"))
        || name.contains(".test.")
        || name.contains(".spec.");
    code && !test
}

/// One window of the rebuilt plan.
struct FlowWin {
    container: gitaverse_ui_model::architecture::ElementId,
    path: String,
    start: u32,
    lines: Vec<String>,
    /// It spans line 1 to the file's last line (the core's `whole_file`).
    whole_file: bool,
}

impl FlowWin {
    fn end(&self) -> u32 {
        (self.start + u32::try_from(self.lines.len()).unwrap())
            .saturating_sub(1)
            .max(self.start)
    }

    /// The bytes of its lines as the prompt writes them (number, space, text, line end).
    fn bytes(&self) -> u64 {
        self.lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let n = u64::from(self.start) + i as u64;
                n.to_string().len() as u64 + 2 + l.len() as u64
            })
            .sum()
    }
}

/// The windows of the cited ranges of a file of `total` lines (the core's `spans`).
fn flow_spans(cited: &[(u32, u32)], total: u32) -> Vec<(u32, u32)> {
    let mut ranges: Vec<(u32, u32)> = cited
        .iter()
        .filter_map(|&(s, e)| {
            let s = s.max(1);
            if total == 0 || s > total {
                return None;
            }
            let e = e.max(s).min(total);
            Some((
                s.saturating_sub(FLOW_CONTEXT_LINES).max(1),
                (e + FLOW_CONTEXT_LINES).min(total),
            ))
        })
        .collect();
    ranges.sort_unstable();
    let cut = |s: u32, e: u32| (s, e.min(s + FLOW_MAX_WINDOW_LINES - 1));
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (s, e) in ranges {
        if let Some(last) = out.last_mut()
            && s <= last.1 + 1
        {
            if e <= last.1 {
                continue;
            }
            if e - last.0 < FLOW_MAX_WINDOW_LINES {
                last.1 = e;
                continue;
            }
            let next = last.1 + 1;
            out.push(cut(next, e));
            continue;
        }
        out.push(cut(s, e));
    }
    out
}

/// The wire name of a unit enum of the model (`webApp`, `queueConsumer`): its variant's name
/// with a lower-case first letter, as `#[serde(rename_all = "camelCase")]` writes it.
fn wire<T: std::fmt::Debug>(v: &T) -> String {
    let d = format!("{v:?}");
    let mut chars = d.chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_lowercase().chain(chars).collect::<String>()
    })
}

/// `text` as a JSON string.
fn json_str(text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A JSON object of `fields` in their order (the core's `serde_json` keeps insertion order).
fn json_obj(fields: &[(&str, String)]) -> String {
    let inner: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{}:{v}", json_str(k)))
        .collect();
    format!("{{{}}}", inner.join(","))
}

/// The text of the string constant `name` in the Rust source `source` (`\` line continuations,
/// `\"`, `\\` and `\n` read as the compiler reads them).
fn rust_str_const(source: &str, name: &str) -> String {
    let at = source
        .find(&format!("const {name}: &str ="))
        .unwrap_or_else(|| panic!("no constant {name} in the flows prompt's source"));
    let rest = &source[at..];
    let open = rest.find('"').unwrap();
    let mut out = String::new();
    let mut chars = rest[open + 1..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => return out,
            '\\' => match chars.next() {
                Some('\n') => {
                    while chars.peek().is_some_and(|c| c.is_whitespace()) {
                        chars.next();
                    }
                }
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => break,
            },
            c => out.push(c),
        }
    }
    panic!("the constant {name} has no end")
}

/// The flows plan the core would prepare for the polyglot shop v3 and the text of its prompt,
/// rebuilt by the rules of `gitaverse-app-architecture`'s `flows::windows` and `flows::prompt`:
/// the windows around the cited lines of entry points and of the relations that call, read,
/// write, publish, consume, send, authenticate or call back, in source files only, twelve lines
/// of context on each side; the catalogue and the windows inside the fence; the two system
/// blocks and the final instruction read from the prompt's source. The facts of the backend,
/// the output and the cost are the fake bridge's (`fake_flows_plan`). Nothing is sent: this is
/// what the dialog would list and preview.
pub(crate) fn polyglot_flows_plan(
    model: &gitaverse_ui_model::architecture::ArchModel,
) -> (gitaverse_ui_model::architecture::ArchFlowsPlan, String) {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fmt::Write as _;

    use gitaverse_ui_model::analysis::{ConsentAsk, ConsentReason, PlannedFile};
    use gitaverse_ui_model::architecture::{ElementId, ElementKind, Evidence, FlowWindow};
    use gitaverse_ui_model::test_support::fake_flows_plan;

    let calling = |from: &ElementId, to: &ElementId| -> Option<ElementId> {
        if from.kind() == ElementKind::Container {
            Some(from.clone())
        } else if to.kind() == ElementKind::Container {
            Some(to.clone())
        } else {
            None
        }
    };
    // The cited lines, by file: the container of the smallest id and the ranges.
    let pipelines: BTreeSet<&str> = model.pipelines.iter().map(|p| &*p.path).collect();
    let mut files: BTreeMap<String, (ElementId, Vec<(u32, u32)>)> = BTreeMap::new();
    let mut push = |container: &ElementId, e: &Evidence| {
        let Some(l) = e.lines else { return };
        if pipelines.contains(&*e.path) || !flow_source(&e.path) {
            return;
        }
        let start = l.start.max(1);
        let entry = files
            .entry(e.path.to_string())
            .or_insert_with(|| (container.clone(), Vec::new()));
        if *container < entry.0 {
            entry.0 = container.clone();
        }
        entry.1.push((start, start + l.lines.max(1) - 1));
    };
    for c in &model.containers {
        for e in &c.entrypoints {
            push(&c.id, &e.evidence);
        }
    }
    for r in &model.relations {
        if !FLOW_WINDOW_RELATIONS.contains(&r.kind) {
            continue;
        }
        let Some(container) = calling(&r.from, &r.to) else {
            continue;
        };
        for e in &r.evidence {
            push(&container, e);
        }
    }
    // The windows, ordered by container, path and line.
    let dir = polyglot_v3_dir();
    let mut windows: Vec<FlowWin> = Vec::new();
    for (path, (container, ranges)) in &files {
        let text =
            std::fs::read_to_string(dir.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut all: Vec<&str> = text
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect();
        if text.is_empty() || text.ends_with('\n') {
            all.pop();
        }
        let total = u32::try_from(all.len()).unwrap();
        for (s, e) in flow_spans(ranges, total) {
            windows.push(FlowWin {
                container: container.clone(),
                path: path.clone(),
                start: s,
                whole_file: s == 1 && e == total,
                lines: all[(s - 1) as usize..e as usize]
                    .iter()
                    .map(|l| {
                        l.chars()
                            .take(FLOW_MAX_LINE_CHARS)
                            .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
                            .collect()
                    })
                    .collect(),
            });
        }
    }
    windows.sort_by(|a, b| (&a.container, &a.path, a.start).cmp(&(&b.container, &b.path, b.start)));

    // The fenced data: the catalogue, then the windows.
    let mut data = String::from(
        "# catalogue (JSON Lines; with the window headers, the only valid citation ids)\n",
    );
    let mut elements: Vec<ElementId> = Vec::new();
    let mut element =
        |id: &ElementId, kind: &str, detail: String, name: &str, root: Option<&str>| {
            let mut fields = vec![
                ("element", json_str(id.as_str())),
                ("type", json_str(kind)),
                ("kind", json_str(&detail)),
                ("name", json_str(name)),
            ];
            if let Some(root) = root {
                fields.push(("root", json_str(root)));
            }
            data.push_str(&json_obj(&fields));
            data.push('\n');
            elements.push(id.clone());
        };
    for a in &model.actors {
        element(&a.id, "actor", wire(&a.kind), &a.name, None);
    }
    for e in &model.externals {
        element(&e.id, "external", wire(&e.category), &e.name, None);
    }
    for c in &model.containers {
        element(
            &c.id,
            "container",
            wire(&c.kind),
            &c.name,
            c.root.as_deref(),
        );
    }
    for c in &model.components {
        element(&c.id, "component", wire(&c.kind), &c.name, Some(&c.root));
    }
    for r in &model.relations {
        if !(elements.contains(&r.from) && elements.contains(&r.to)) {
            continue;
        }
        data.push_str(&json_obj(&[
            ("relation", json_str(r.id.as_str())),
            ("kind", json_str(r.kind.name())),
            ("from", json_str(r.from.as_str())),
            ("to", json_str(r.to.as_str())),
            ("label", json_str(&r.label)),
        ]));
        data.push('\n');
    }
    let mut n = 0;
    for c in &model.containers {
        for e in &c.entrypoints {
            n += 1;
            data.push_str(&json_obj(&[
                ("entrypoint", json_str(&format!("P{n}"))),
                ("kind", json_str(&wire(&e.kind))),
                ("container", json_str(c.id.as_str())),
                ("method", json_str(e.method.as_deref().unwrap_or(""))),
                ("path", json_str(&e.path)),
                ("file", json_str(&e.evidence.path)),
                ("line", e.evidence.lines.map_or(0, |l| l.start).to_string()),
            ]));
            data.push('\n');
        }
    }
    data.push_str("# windows (each line starts with its line number and a space)\n");
    for (i, w) in windows.iter().enumerate() {
        data.push_str(&json_obj(&[
            ("window", json_str(&format!("W{}", i + 1))),
            ("path", json_str(&w.path)),
            ("start", w.start.to_string()),
            ("end", w.end().to_string()),
            ("container", json_str(w.container.as_str())),
        ]));
        data.push('\n');
        for (j, line) in w.lines.iter().enumerate() {
            let _ = writeln!(data, "{} {line}", w.start as usize + j);
        }
    }
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../gitaverse-app-architecture/src/flows/prompt.rs"),
    )
    .unwrap();
    let blocks = [
        rust_str_const(&source, "FLOWS_SYSTEM_RULES"),
        rust_str_const(&source, "FLOWS_SYSTEM_TASK"),
        format!(
            "<gitaverse-data id=\"{FLOW_FENCE}\">\n{data}</gitaverse-data id=\"{FLOW_FENCE}\">"
        ),
        rust_str_const(&source, "FINAL_INSTRUCTION"),
    ];
    let preview = blocks.join("\n\n");
    let schema = std::fs::metadata(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../gitaverse-app-architecture/src/flows/schema.json"),
    )
    .unwrap()
    .len();
    let bytes = blocks.iter().map(|b| b.len() as u64).sum::<u64>() + schema;
    let tokens = |b: u64| (b as f64 / FLOW_BYTES_PER_TOKEN).ceil() as u64;

    // The files that go, in prompt order, each with the bytes of its windows.
    let mut included: Vec<PlannedFile> = Vec::new();
    for w in &windows {
        let b = w.bytes();
        if let Some(f) = included.iter_mut().find(|f| *f.path == *w.path) {
            f.bytes += b;
            f.est_tokens = tokens(f.bytes);
        } else {
            let layer = model
                .containers
                .iter()
                .find(|c| c.id == w.container)
                .map_or_else(String::new, |c| c.name.to_string());
            included.push(PlannedFile {
                path: w.path.as_str().into(),
                bytes: b,
                est_tokens: tokens(b),
                layer: layer.into(),
            });
        }
    }
    let base = fake_flows_plan(ConsentAsk {
        reasons: vec![ConsentReason::First],
        new_paths: 0,
    });
    let plan = gitaverse_ui_model::architecture::ArchFlowsPlan {
        plan_id: "p0lyg10t".into(),
        included,
        excluded: Vec::new(),
        windows: windows
            .iter()
            .enumerate()
            .map(|(i, w)| FlowWindow {
                id: format!("W{}", i + 1).into(),
                path: w.path.as_str().into(),
                start: w.start,
                lines: u32::try_from(w.lines.len()).unwrap(),
                whole_file: w.whole_file,
            })
            .collect(),
        bytes,
        est_input_tokens: tokens(bytes),
        ..base
    };
    (plan, preview)
}

/// A fake bridge serving the polyglot shop v3 as a repository for its Flows tab: v3's model as
/// the discovery (no baseline is scripted), and for "Find flows with Claude" the plan of
/// [`polyglot_flows_plan`], which asks for consent the first time. Answers the prompt's preview
/// and the text the preview should show. The fake bridge answers every call itself: nothing is
/// sent anywhere.
pub(crate) fn flows_bridge() -> (Arc<FakeBridge>, String) {
    let v3 = Arc::new(polyglot_model("v3"));
    let (plan, preview) = polyglot_flows_plan(&v3);
    let bridge = FakeBridge::new();
    {
        let mut b = bridge.lock();
        b.launch = vec![POLYGLOT_ROOT.to_owned()];
        "polyglot-shop".clone_into(&mut b.snap.name);
        POLYGLOT_ROOT.clone_into(&mut b.snap.path);
        b.architecture.excerpt_result = Err(bridge_error(
            "NotFound",
            "the harness gave no lines for this row",
        ));
        b.architecture.discoveries.insert(
            POLYGLOT_ROOT.to_owned(),
            Ok(ArchDiscovery {
                model: v3,
                saved: SavedFile::Missing,
                saved_document: None,
            }),
        );
        b.architecture.flows.next_prepare = Some(Ok(plan));
    }
    (bridge, preview)
}
