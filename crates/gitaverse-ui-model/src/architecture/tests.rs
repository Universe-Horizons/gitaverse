//! The contract of Architecture's state: the tabs, the defaults and the key of a tab's view.

use super::*;
use crate::state::{AppState, Tab, TabKind};

fn with_tab(kind: TabKind, path: Option<&str>) -> AppState {
    let mut s = AppState::start_screen();
    s.tabs = vec![Tab {
        id: "t".to_owned(),
        name: "t".to_owned(),
        kind,
        path: path.map(str::to_owned),
        repo_id: None,
    }];
    s.active = 0;
    s
}

#[test]
fn the_diagram_tabs_have_labels_and_stable_names_in_the_pane_head_order() {
    let labels: Vec<_> = Diagram::ALL.iter().map(|d| d.label()).collect();
    assert_eq!(
        labels,
        [
            "Overview",
            "Context",
            "Containers",
            "Components",
            "Data",
            "Flows",
            "CI/CD"
        ]
    );
    let names: Vec<_> = Diagram::ALL.iter().map(|d| d.name()).collect();
    assert_eq!(
        names,
        [
            "overview",
            "context",
            "containers",
            "components",
            "data",
            "flows",
            "pipelines"
        ]
    );
    assert_eq!(Diagram::default(), Diagram::Overview);
}

#[test]
fn a_new_view_is_hidden_idle_at_full_size_with_motion_and_the_legend_on() {
    let v = ArchView::default();
    assert!(!v.shown);
    assert_eq!(v.status, ArchStatus::Idle);
    assert_eq!(v.diagram, Diagram::Overview);
    assert!((v.zoom - 1.0).abs() < f64::EPSILON);
    assert!(v.motion);
    assert!(v.legend_open);
    assert!(!v.labels_always);
    assert!(v.overrides.is_empty());
    assert_eq!(v.saved_file, SavedFile::Missing);
    assert!(v.export.is_none() && v.menu.is_none() && v.hover.is_none());
}

#[test]
fn an_export_request_lets_the_readme_decide_and_has_every_section() {
    let r = ArchExportRequest::default();
    assert_eq!(r.choice, None);
    assert_eq!(r.sections, ExportSections::default());
    assert!(r.sections.context && r.sections.pipelines && r.sections.evidence);
}

#[test]
fn a_repository_or_folder_tab_keys_its_view_by_its_folder_and_the_demo_by_demo() {
    assert_eq!(
        with_tab(TabKind::Repo, Some("/work/shop")).architecture_key(),
        Some("/work/shop".to_owned())
    );
    assert_eq!(
        with_tab(TabKind::Repo, None).architecture_key(),
        Some(DEMO_KEY.to_owned())
    );
    assert_eq!(
        with_tab(TabKind::Folder, Some("/work")).architecture_key(),
        Some("/work".to_owned())
    );
    for kind in [TabKind::Start, TabKind::Loading, TabKind::Imagination] {
        assert_eq!(
            with_tab(kind, Some("/work/shop")).architecture_key(),
            None,
            "{kind:?}"
        );
    }
    assert_eq!(AppState::start_screen().architecture_key(), None);
}

#[test]
fn the_active_view_is_shown_only_when_its_tab_shows_it() {
    let mut s = with_tab(TabKind::Repo, Some("/work/shop"));
    assert!(s.active_architecture().is_none());
    assert!(!s.architecture_shown());
    s.architecture
        .views
        .insert("/work/shop".to_owned(), ArchView::default());
    assert!(s.active_architecture().is_some());
    assert!(!s.architecture_shown());
    if let Some(v) = s.architecture.views.get_mut("/work/shop") {
        v.shown = true;
    }
    assert!(s.architecture_shown());
    // Another folder's view is not this tab's.
    let mut other = with_tab(TabKind::Folder, Some("/work"));
    other.architecture = s.architecture.clone();
    assert!(!other.architecture_shown());
}

#[test]
fn reduced_motion_is_off_until_the_window_says_otherwise() {
    assert!(!AppState::start_screen().reduce_motion);
}

// ------------------------------------------------------------------ fixtures for the module's tests

/// Evidence at `path`, line 1, exact.
pub(crate) fn ev(path: &str) -> Evidence {
    Evidence {
        path: Arc::from(path),
        lines: Some(LineSpan { start: 1, lines: 1 }),
        matched: Arc::from("fixture"),
        detector: Arc::from("fixture"),
        confidence: Confidence::Exact,
    }
}

/// A container `name` of `kind` at `svc/<name>`.
pub(crate) fn ctr(name: &str, kind: ContainerKind) -> Container {
    Container {
        id: ElementId::container(&format!("svc/{name}"), name),
        name: Arc::from(name),
        kind,
        root: Some(Arc::from(format!("svc/{name}").as_str())),
        technology: Vec::new(),
        image: None,
        product: None,
        ports: Vec::new(),
        command: None,
        config: Vec::new(),
        entrypoints: Vec::new(),
        evidence: vec![ev("compose.yml")],
        confidence: Confidence::Exact,
        note: None,
    }
}

/// An external system `key` named `name`.
pub(crate) fn ext(key: &str, name: &str, category: ExternalCategory) -> External {
    External {
        id: ElementId::external_product(key),
        name: Arc::from(name),
        category,
        product: Some(Arc::from(key)),
        evidence: vec![ev("package.json")],
        confidence: Confidence::Exact,
        note: None,
    }
}

/// A package component at `dir` in `layer`.
pub(crate) fn cmp(dir: &str, layer: Option<&str>) -> Component {
    Component {
        id: ElementId::component_package(dir),
        name: Arc::from(dir.rsplit('/').next().unwrap_or(dir)),
        kind: ComponentKind::Package,
        root: Arc::from(dir),
        containers: Vec::new(),
        layer: layer.map(Arc::from),
        technology: Vec::new(),
        evidence: vec![ev(&format!("{dir}/Cargo.toml"))],
        confidence: Confidence::Exact,
    }
}

/// A relation of `kind` from `from` to `to`.
pub(crate) fn rel(from: &ElementId, to: &ElementId, kind: RelationKind, label: &str) -> Relation {
    Relation {
        id: ElementId::relation(from, to, kind, None),
        from: from.clone(),
        to: to.clone(),
        kind,
        label: Arc::from(label),
        protocol: None,
        cardinality: None,
        evidence: vec![ev("compose.yml")],
        confidence: Confidence::Exact,
    }
}

/// A model built by `f`, canonical.
pub(crate) fn model(f: impl FnOnce(&mut ArchModel)) -> ArchModel {
    let mut m = ArchModel {
        system: System {
            name: Arc::from("mini"),
            ..System::default()
        },
        ..ArchModel::default()
    };
    f(&mut m);
    gitaverse_arch_model::canonicalize(&mut m);
    m
}

/// A view of `model` as discovered, with nothing saved.
pub(crate) fn view_of(model: ArchModel) -> ArchView {
    let model = Arc::new(model);
    ArchView {
        raw: Some(Arc::clone(&model)),
        model: Some(model),
        status: ArchStatus::Ready,
        ..ArchView::default()
    }
}

#[test]
fn a_new_view_has_no_layout() {
    assert!(ArchView::default().layout.is_none());
}
