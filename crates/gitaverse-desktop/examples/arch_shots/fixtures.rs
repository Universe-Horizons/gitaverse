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
