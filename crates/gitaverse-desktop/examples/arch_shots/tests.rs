//! Tests of the harness itself: what a run takes with another repository's model and with
//! `--size` (run with `cargo test -p gitaverse-desktop --example arch_shots`).

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gitaverse_ui_model::architecture::ArchDocument;

use crate::measure::Measure;
use crate::run::{Config, Mode, Run, Target};
use crate::scenes;
use crate::table::{LARGE, Scene};

/// The model the discovery gives the fixture `name` of `gitaverse-arch-detect` (its golden
/// model), as a saved document.
fn fixture_document(name: &str) -> Arc<ArchDocument> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../gitaverse-arch-detect/tests/golden/models")
        .join(format!("{name}.expected.json"));
    let model = std::fs::read_to_string(&path).unwrap();
    let text = format!(
        "{{\"schema\":\"gitaverse.architecture\",\"version\":1,\"model\":{model},\
         \"overrides\":{{}},\"export\":{{\"sections\":{{\"context\":true,\"containers\":true,\
         \"components\":true,\"data\":true,\"flows\":true,\"pipelines\":true,\"evidence\":true}}}}}}"
    );
    Arc::new(ArchDocument::from_json(&text).unwrap())
}

fn config(size: Option<(f32, f32)>, model: Option<Arc<ArchDocument>>) -> Config {
    Config {
        size,
        model,
        root: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        only: Vec::new(),
    }
}

#[test]
fn another_repositorys_model_skips_the_states_of_gitaverses_own_parts() {
    // infra-mini has no component and no part named "gitaverse".
    let cfg = config(Some(LARGE), Some(fixture_document("infra-mini")));
    let states = vec![
        "gitaverse-cicd-dark",
        "gitaverse-select-component-dark",
        "gitaverse-select-desktop-evidence-dark",
    ];
    let run = Rc::new(Run {
        cfg,
        mode: Mode::Measure(RefCell::new(Target {
            states,
            selectors: Box::new(|_| Vec::new()),
            found: Vec::new(),
        })),
        captures: RefCell::new(Vec::new()),
    });
    scenes::run::<Measure>(&run, Scene::Model);
    let Mode::Measure(target) = &run.mode else {
        unreachable!("a measuring run")
    };
    let reached: Vec<&str> = target.borrow().found.iter().map(|(n, _)| *n).collect();
    assert_eq!(reached, ["gitaverse-cicd-dark"]);
}

#[test]
fn with_a_size_every_picture_is_of_that_size_and_named_so() {
    let cfg = config(Some((1440.0, 900.0)), Some(fixture_document("infra-mini")));
    let states = cfg.states();
    assert!(!states.is_empty());
    for s in states {
        assert_eq!(
            s.scene.fixed_size(),
            None,
            "{} has a size of its own",
            s.name
        );
        assert_eq!(cfg.window(s.scene), (1440.0, 900.0), "{}", s.name);
        assert!(cfg.file_name(s).ends_with("-1440x900"), "{}", s.name);
    }
    // Without a size, the pictures of a fixed size keep theirs.
    let cfg = config(None, Some(fixture_document("infra-mini")));
    assert!(cfg.states().iter().any(|s| s.scene == Scene::ModelLarge));
}
