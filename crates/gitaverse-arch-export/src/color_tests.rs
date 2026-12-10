//! Unit tests of `color`: the one test that pins the palette, and the class lines built on it.

use gitaverse_arch_model::{Tone, layer_tone};

use super::*;

/// The one place of the tests that spells the colours: the eleven rows of the palette (the
/// proposal of decision J15, ui-spec.md §15.1) and the four status colours (§15.11).
#[test]
fn the_palette_and_the_status_colours_are_pinned() {
    let rows = [
        (Tone::Actor, "#FFAE93", "#C2736E", "#0D0F13"),
        (Tone::Frontend, "#E679B4", "#B43278", "#0D0F13"),
        (Tone::Service, "#56B4E9", "#0072B2", "#0D0F13"),
        (Tone::Worker, "#CB5A01", "#8B3111", "#0D0F13"),
        (Tone::Queue, "#A959D4", "#721D99", "#0D0F13"),
        (Tone::Cache, "#C6A002", "#757313", "#0D0F13"),
        (Tone::Database, "#019A78", "#015F4D", "#0D0F13"),
        (Tone::Storage, "#48EDFF", "#049A99", "#0D0F13"),
        (Tone::External, "#E6E84F", "#4C9D00", "#0D0F13"),
        (Tone::Pipeline, "#00729E", "#0030DE", "#FFFFFF"),
        (Tone::Neutral, "#D7DBE3", "#566070", "#0D0F13"),
    ];
    for (tone, fill, stroke, ink) in rows {
        assert_eq!(doc_color(tone), DocColor { fill, stroke, ink }, "{tone:?}");
    }
    assert_eq!(STATUS.new, "#167A55");
    assert_eq!(STATUS.changed, "#9A6200");
    assert_eq!(STATUS.removed, "#C13636");
    assert_eq!(STATUS.removed_fill, "#ECEEF2");
}

#[test]
fn every_class_is_built_from_the_table() {
    let service = doc_color(Tone::Service);
    assert_eq!(
        class_def(Paint::Kind(Tone::Service), Style::Plain),
        format!(
            "classDef k_service fill:{},stroke:{},stroke-width:1.5px,color:{};",
            service.fill, service.stroke, service.ink
        )
    );
    assert_eq!(
        class_def(Paint::Kind(Tone::Service), Style::Approx),
        format!(
            "classDef k_service_approx fill:{},stroke:{},stroke-width:1.5px,color:{},stroke-dasharray:4 3;",
            service.fill, service.stroke, service.ink
        )
    );
    assert_eq!(
        class_def(Paint::Kind(Tone::Service), Style::New),
        format!(
            "classDef k_service_new fill:{},stroke:{},stroke-width:3px,color:{};",
            service.fill, STATUS.new, service.ink
        )
    );
    assert_eq!(
        class_def(Paint::Kind(Tone::Service), Style::Changed),
        format!(
            "classDef k_service_changed fill:{},stroke:{},stroke-width:3px,color:{};",
            service.fill, STATUS.changed, service.ink
        )
    );
    // A removed part shows no kind: the pale fill, the removed border, the neutral row's grey.
    assert_eq!(
        class_def(Paint::Kind(Tone::Worker), Style::Removed),
        format!(
            "classDef removed fill:{},stroke:{},stroke-width:2px,stroke-dasharray:2 3,color:{};",
            STATUS.removed_fill,
            STATUS.removed,
            doc_color(Tone::Neutral).stroke
        )
    );
    assert_eq!(
        class_name(Paint::Kind(Tone::Storage), Style::Plain),
        "k_storage"
    );
    assert_eq!(
        class_name(Paint::Kind(Tone::Neutral), Style::Approx),
        "k_neutral_approx"
    );
}

#[test]
fn a_layer_wears_its_tones_colours_under_its_own_class() {
    let queue = doc_color(layer_tone(2));
    assert_eq!(
        class_def(Paint::Layer(2), Style::Plain),
        format!(
            "classDef layer_2 fill:{},stroke:{},stroke-width:1.5px,color:{};",
            queue.fill, queue.stroke, queue.ink
        )
    );
    assert_eq!(class_name(Paint::Layer(0), Style::Approx), "layer_0_approx");
    assert_eq!(Paint::layer(9), Paint::Layer(9));
    // From the eleventh layer on, a layer has no colour of its own.
    assert_eq!(Paint::layer(10), Paint::Kind(Tone::Neutral));
    assert_eq!(Paint::Layer(3).tone(), layer_tone(3));
}

#[test]
fn links_are_styled_by_status_only() {
    assert_eq!(
        link_style(Style::New),
        Some(format!("stroke:{},stroke-width:2.5px;", STATUS.new))
    );
    assert_eq!(
        link_style(Style::Removed),
        Some(format!(
            "stroke:{},stroke-width:1.5px,stroke-dasharray:2 3;",
            STATUS.removed
        ))
    );
    assert_eq!(
        link_style(Style::Changed),
        Some(format!("stroke:{},stroke-width:2.5px;", STATUS.changed))
    );
    assert_eq!(link_style(Style::Plain), None);
    assert_eq!(link_style(Style::Approx), None);
}
