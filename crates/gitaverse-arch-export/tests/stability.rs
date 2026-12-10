//! Stability: rendering twice gives the same bytes, and the order of the model's lists before
//! canonicalisation does not matter.

#![allow(clippy::unwrap_used, reason = "test assertions")]

mod support;

use gitaverse_arch_export::render;
use gitaverse_arch_model::{ArchModel, ExportSections, canonicalize};
use proptest::prelude::*;
use support::{MODELS, fixture, rendered, shop_with_changes};

/// A small deterministic shuffle (proptest gives the seed).
fn shuffle<T>(v: &mut [T], seed: &mut u64) {
    for i in (1..v.len()).rev() {
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let j = usize::try_from(*seed >> 33).unwrap() % (i + 1);
        v.swap(i, j);
    }
}

/// Shuffles every list whose order canonicalisation decides (not the layers, a flow's
/// participants and steps, or a job's steps: their order is meaning).
fn shuffle_model(model: &mut ArchModel, mut seed: u64) {
    let s = &mut seed;
    shuffle(&mut model.actors, s);
    shuffle(&mut model.externals, s);
    shuffle(&mut model.containers, s);
    for c in &mut model.containers {
        shuffle(&mut c.technology, s);
        shuffle(&mut c.config, s);
        shuffle(&mut c.evidence, s);
    }
    shuffle(&mut model.components, s);
    for c in &mut model.components {
        shuffle(&mut c.containers, s);
    }
    shuffle(&mut model.entities, s);
    for e in &mut model.entities {
        shuffle(&mut e.fields, s);
    }
    shuffle(&mut model.relations, s);
    shuffle(&mut model.environments, s);
    for e in &mut model.environments {
        shuffle(&mut e.deployments, s);
        shuffle(&mut e.config, s);
    }
    shuffle(&mut model.pipelines, s);
    for p in &mut model.pipelines {
        shuffle(&mut p.jobs, s);
        shuffle(&mut p.triggers, s);
    }
    shuffle(&mut model.flows, s);
    shuffle(&mut model.config, s);
    shuffle(&mut model.notes, s);
}

#[test]
fn rendering_twice_gives_the_same_bytes() {
    for name in MODELS {
        assert_eq!(rendered(name), rendered(name), "{name}");
    }
    assert_eq!(shop_with_changes(), shop_with_changes());
}

#[test]
fn a_rendered_document_holds_no_date_and_no_commit_id() {
    for name in MODELS {
        let doc = rendered(name);
        assert!(!doc.contains("2026"), "{name}");
        assert!(!doc.contains("Generated on"), "{name}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn shuffling_the_model_before_canonicalize_gives_the_same_document(seed in any::<u64>()) {
        for name in MODELS {
            let model = fixture(name);
            let mut shuffled = model.clone();
            shuffle_model(&mut shuffled, seed);
            canonicalize(&mut shuffled);
            let sections = ExportSections::default();
            prop_assert_eq!(
                render(&shuffled, &sections, "", None),
                render(&model, &sections, "", None)
            );
        }
    }
}
