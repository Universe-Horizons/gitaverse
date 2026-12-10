//! The second barrier for credentials: every [`Evidence::matched`] of a discovered model passes
//! the content rules of `gitaverse_app_analysis::secrets`. The detectors build `matched` from
//! names, so this should never fire; it is there for the day one does not.

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_app_analysis::secrets::scan_line;

use crate::model::{ArchModel, Evidence, REDACTED_MATCH, canonicalize};
use crate::walk::cut;

/// The limit of the coverage cut that counts the redacted texts.
pub(crate) const LIMIT_CREDENTIALS: &str = "credentials";

/// Replaces every `matched` text of `model` that a content rule flags with
/// [`REDACTED_MATCH`], and adds one coverage cut that names the rules and the count (never the
/// text). Answers how many texts were replaced.
pub(crate) fn redact_matched(model: &mut ArchModel) -> u32 {
    let mut hits = 0_u32;
    let mut rules: BTreeSet<&'static str> = BTreeSet::new();
    each_evidence_mut(model, &mut |e| {
        if let Some(rule) = scan_line(&e.matched) {
            e.matched = Arc::from(REDACTED_MATCH);
            hits = hits.saturating_add(1);
            rules.insert(rule);
        }
    });
    if hits > 0 {
        let rules: Vec<&str> = rules.into_iter().collect();
        model.coverage.cuts.push(cut(
            LIMIT_CREDENTIALS,
            format!(
                "{hits} evidence {} matched the credential rule {} and {} redacted",
                if hits == 1 { "text" } else { "texts" },
                rules.join(", "),
                if hits == 1 { "was" } else { "were" }
            ),
        ));
        canonicalize(model);
    }
    hits
}

/// Calls `f` on every evidence of `model`, mutably (the places `gitaverse_arch_model` keeps
/// evidence in).
fn each_evidence_mut(model: &mut ArchModel, f: &mut impl FnMut(&mut Evidence)) {
    model.system.evidence.iter_mut().for_each(&mut *f);
    for a in &mut model.actors {
        a.evidence.iter_mut().for_each(&mut *f);
    }
    for e in &mut model.externals {
        e.evidence.iter_mut().for_each(&mut *f);
    }
    for c in &mut model.containers {
        c.entrypoints
            .iter_mut()
            .map(|e| &mut e.evidence)
            .for_each(&mut *f);
        c.evidence.iter_mut().for_each(&mut *f);
    }
    for c in &mut model.components {
        c.evidence.iter_mut().for_each(&mut *f);
    }
    for e in &mut model.entities {
        e.fields
            .iter_mut()
            .filter_map(|x| x.evidence.as_mut())
            .for_each(&mut *f);
        e.evidence.iter_mut().for_each(&mut *f);
    }
    for r in &mut model.relations {
        r.evidence.iter_mut().for_each(&mut *f);
    }
    for env in &mut model.environments {
        for d in &mut env.deployments {
            d.evidence.iter_mut().for_each(&mut *f);
        }
        env.evidence.iter_mut().for_each(&mut *f);
    }
    for p in &mut model.pipelines {
        p.triggers
            .iter_mut()
            .map(|t| &mut t.evidence)
            .for_each(&mut *f);
        for j in &mut p.jobs {
            j.evidence.iter_mut().for_each(&mut *f);
        }
        p.evidence.iter_mut().for_each(&mut *f);
    }
    for fl in &mut model.flows {
        for s in &mut fl.steps {
            s.evidence.iter_mut().for_each(&mut *f);
        }
        for b in &mut fl.branches {
            for s in &mut b.steps {
                s.evidence.iter_mut().for_each(&mut *f);
            }
            b.evidence.iter_mut().for_each(&mut *f);
        }
    }
    for k in &mut model.config {
        k.evidence.iter_mut().for_each(&mut *f);
    }
    for n in &mut model.notes {
        n.evidence.iter_mut().for_each(&mut *f);
    }
}
