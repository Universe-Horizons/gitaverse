//! Property tests (P): the canonical form does not depend on the order facts arrive in, and the
//! diff is reflexive, symmetric and blind to what is not architecture.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and helpers outside #[test] functions"
)]

mod support;

use std::collections::BTreeMap;

use gitaverse_arch_model::{
    ArchDocument, ArchModel, Confidence, ElementId, Override, apply_overrides, canonicalize, diff,
    validate,
};
use proptest::prelude::*;

use support::{exact, mirrored, s, shop};

/// A small deterministic generator for shuffles (proptest gives the seed).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn shuffle<T: Clone>(&mut self, v: &mut Vec<T>) {
        for i in (1..v.len()).rev() {
            let j = usize::try_from(self.next() % (i as u64 + 1)).unwrap();
            v.swap(i, j);
        }
        // Sometimes repeat an element: canonicalize drops exact duplicates.
        if !v.is_empty() && self.next().is_multiple_of(3) {
            let k = usize::try_from(self.next() % v.len() as u64).unwrap();
            let copy = v[k].clone();
            v.push(copy);
        }
    }
}

/// Shuffles every list of `model` whose order canonicalize decides (not the sequences: layers,
/// participants, steps).
fn shuffle_model(model: &mut ArchModel, seed: u64) {
    let mut r = Rng(seed);
    r.shuffle(&mut model.system.evidence);
    r.shuffle(&mut model.actors);
    r.shuffle(&mut model.externals);
    for e in &mut model.externals {
        r.shuffle(&mut e.evidence);
    }
    r.shuffle(&mut model.containers);
    for c in &mut model.containers {
        r.shuffle(&mut c.technology);
        r.shuffle(&mut c.ports);
        r.shuffle(&mut c.config);
        r.shuffle(&mut c.entrypoints);
        r.shuffle(&mut c.evidence);
    }
    r.shuffle(&mut model.components);
    for c in &mut model.components {
        r.shuffle(&mut c.containers);
        r.shuffle(&mut c.technology);
    }
    r.shuffle(&mut model.entities);
    for e in &mut model.entities {
        r.shuffle(&mut e.fields);
    }
    r.shuffle(&mut model.relations);
    r.shuffle(&mut model.environments);
    for e in &mut model.environments {
        r.shuffle(&mut e.deployments);
        r.shuffle(&mut e.config);
    }
    r.shuffle(&mut model.pipelines);
    for p in &mut model.pipelines {
        r.shuffle(&mut p.triggers);
        r.shuffle(&mut p.jobs);
        for j in &mut p.jobs {
            r.shuffle(&mut j.needs);
            r.shuffle(&mut j.artifacts);
        }
    }
    r.shuffle(&mut model.flows);
    for f in &mut model.flows {
        r.shuffle(&mut f.branches);
    }
    r.shuffle(&mut model.config);
    for k in &mut model.config {
        r.shuffle(&mut k.used_by);
        r.shuffle(&mut k.hints);
    }
    r.shuffle(&mut model.notes);
    r.shuffle(&mut model.coverage.detectors);
    r.shuffle(&mut model.coverage.not_found);
}

/// Every element id of the shop that can be hidden or renamed.
fn shop_ids() -> Vec<ElementId> {
    let m = shop();
    let mut ids: Vec<ElementId> = Vec::new();
    ids.extend(m.actors.iter().map(|a| a.id.clone()));
    ids.extend(m.externals.iter().map(|a| a.id.clone()));
    ids.extend(m.containers.iter().map(|a| a.id.clone()));
    ids.extend(m.components.iter().map(|a| a.id.clone()));
    ids.extend(m.entities.iter().map(|a| a.id.clone()));
    ids.extend(m.relations.iter().map(|a| a.id.clone()));
    ids.extend(m.environments.iter().map(|a| a.id.clone()));
    for p in &m.pipelines {
        ids.push(p.id.clone());
        ids.extend(p.jobs.iter().map(|j| j.id.clone()));
    }
    ids.extend(m.flows.iter().map(|a| a.id.clone()));
    ids
}

/// A variant of the shop: some elements hidden, some renamed.
fn variant() -> impl Strategy<Value = ArchModel> {
    let n = shop_ids().len();
    (
        proptest::collection::vec(any::<bool>(), n),
        proptest::collection::vec(any::<bool>(), n),
    )
        .prop_map(|(hide, rename)| {
            let mut overrides = BTreeMap::new();
            for ((id, h), r) in shop_ids().into_iter().zip(hide).zip(rename) {
                if h || r {
                    overrides.insert(
                        id.clone(),
                        Override {
                            name: r.then(|| s(&format!("{} renamed", id.key()))),
                            hidden: h,
                            ..Override::default()
                        },
                    );
                }
            }
            let (model, _) = apply_overrides(&shop(), &overrides);
            model
        })
}

/// What is not architecture: evidence lines, new evidence, coverage, confidence, detectors.
fn touch_non_semantic(model: &mut ArchModel, seed: u64) {
    let mut r = Rng(seed);
    for c in &mut model.containers {
        for e in &mut c.evidence {
            if let Some(l) = &mut e.lines {
                l.start += u32::try_from(r.next() % 50).unwrap();
            }
        }
        if r.next().is_multiple_of(2) {
            c.evidence
                .push(exact("elsewhere/extra.ts", 3, "import extra"));
        }
        c.confidence = Confidence::Guess;
    }
    for rel in &mut model.relations {
        rel.confidence = Confidence::Exact;
    }
    model.coverage.files_listed += r.next() % 1000;
    model.coverage.bytes_read += r.next() % 1000;
    model.detectors += 1;
    model.notes.clear();
    canonicalize(model);
}

proptest! {
    #[test]
    fn shuffling_every_list_before_canonicalize_gives_the_same_bytes(seed in any::<u64>()) {
        let expected = ArchDocument::new(shop()).to_json().unwrap();
        let mut model = shop();
        shuffle_model(&mut model, seed);
        canonicalize(&mut model);
        validate(&model).unwrap();
        prop_assert_eq!(ArchDocument::new(model).to_json().unwrap(), expected);
    }

    #[test]
    fn shuffling_a_variant_gives_the_same_bytes(model in variant(), seed in any::<u64>()) {
        validate(&model).unwrap();
        let expected = ArchDocument::new(model.clone()).to_json().unwrap();
        let mut shuffled = model;
        shuffle_model(&mut shuffled, seed);
        canonicalize(&mut shuffled);
        prop_assert_eq!(ArchDocument::new(shuffled).to_json().unwrap(), expected);
    }

    #[test]
    fn a_model_compared_with_itself_is_unchanged(model in variant()) {
        let d = diff(&model, &model);
        prop_assert!(d.is_unchanged());
        prop_assert_eq!(d.counts.new + d.counts.changed + d.counts.removed, 0);
    }

    #[test]
    fn a_diff_mirrors_the_diff_the_other_way(a in variant(), b in variant()) {
        prop_assert_eq!(diff(&b, &a), mirrored(&diff(&a, &b)));
    }

    #[test]
    fn what_is_not_architecture_never_changes_a_diff(
        a in variant(),
        b in variant(),
        seed in any::<u64>(),
    ) {
        let mut touched = b.clone();
        touch_non_semantic(&mut touched, seed);
        prop_assert_eq!(diff(&a, &touched), diff(&a, &b));
        let mut same = a.clone();
        touch_non_semantic(&mut same, seed);
        prop_assert!(diff(&a, &same).is_unchanged());
    }
}
