//! Golden tests (G): the documents of the three hand-written models, and of the shop with what
//! changed since its baseline, against `tests/golden/render/*.expected.txt` (`.txt`, so that
//! `cargo xtask check-docs` does not read them as Markdown). `GOLDEN_RECORD=1` rewrites them;
//! review the diff, and read each one as a person reads the diagrams.

mod support;

use support::{MODELS, golden, rendered, shop_with_changes};

#[test]
fn every_model_renders_its_golden_document() {
    for name in MODELS {
        golden(name, &rendered(name));
    }
}

#[test]
fn the_shop_with_its_changes_renders_its_golden_document() {
    golden("shop-changes", &shop_with_changes());
}
