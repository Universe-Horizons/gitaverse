//! The checks `--check` runs over a run's pictures. A check returns what it saw when it passes
//! and why when it fails; the visual fixes register theirs here.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use gitaverse_ui_model::architecture::{ExcerptState, Rect, evidence_of, label_text, name_zone};
use gitaverse_ui_theme::Theme;
use gpui::{Bounds, Pixels, point, px, size};
use image::RgbaImage;

use crate::measure::{self, mean_color};
use crate::run::{Capture, Config};
use crate::table::{Scene, Zoom};

/// A check: its name and what it judges of the run's captures.
pub(crate) type Check = (
    &'static str,
    fn(&Config, &[Capture]) -> Result<String, String>,
);

/// Every registered check, in the order they run.
pub(crate) const CHECKS: &[Check] = &[
    ("pictures have the window's size and are not flat", sizes),
    ("every name of the table written once", names),
    ("no toast in a state that raises none", toasts),
    ("a stepped-back card is the card, dimmer", stepped_back),
    ("no border crosses a badge's word", badges_on_border),
    ("no two labels of the api cover each other", labels_apart),
    ("no label covers a card's name", labels_off_names),
    ("no two link marks cover each other", marks_apart),
    (
        "a fitted picture keeps clear of the corner controls",
        fit_clear_of_corner,
    ),
    (
        "the layers of Gitaverse's Components share their left and right edges",
        layers_aligned,
    ),
    (
        "an open evidence row shows its own file",
        evidence_rows_own_file,
    ),
    (
        "at the smallest zoom every card names itself at 9 px inside it",
        names_far_out,
    ),
    (
        "the canvas's hint stands clear of the corner controls until the canvas is used",
        hint_clear,
    ),
    (
        "the pane head's sentence is drawn only where it fits whole",
        live_sentence,
    ),
    (
        "every control of the bars around the graph is whole inside its bar",
        controls_fit,
    ),
];

/// A place of the window and the controls that have to be whole inside it.
type Bar = (&'static str, &'static [&'static str]);

/// The search box of the graph's header says all it looks for in a header this wide
/// (`gitaverse_ui_graph`, `metrics::header::SEARCH_HINT_FROM`), and needs this much room for it.
const SEARCH_HINT_FROM: Pixels = px(870.0);
const SEARCH_HINT_ROOM: Pixels = px(200.0);

/// The bars whose controls make room for each other when a panel gets narrow.
const BARS: [Bar; 7] = [
    (
        "tool-bar",
        &[
            "tool-left-panel",
            "tool-undo",
            "tool-fetch",
            "tool-push",
            "tool-architecture",
            "palette-trigger",
            "tool-bottom-pane",
            "tool-right-panel",
        ],
    ),
    (
        "split-start",
        &["left-filter", "icon-button-hide-left-panel"],
    ),
    ("split-end", &["icon-button-hide-right-panel"]),
    (
        "stack-main",
        &[
            "search-box",
            "chip-focus-head",
            "seg-size-lines",
            "seg-size-files",
            "seg-size-uniform",
            "zoom-out",
            "zoom-reset",
            "zoom-in",
            "button-load-older-head",
        ],
    ),
    (
        "stack-below",
        &[
            "tab-bottom-tab-diff",
            "tab-bottom-tab-impact",
            "tab-bottom-tab-tour",
            "button-analyse",
            "chip-diff-ws",
            "chip-diff-history",
            "chip-diff-meld",
            "icon-button-hide-bottom-pane",
        ],
    ),
    (
        "stack-below",
        &["button-stage-hunk-0", "button-discard-hunk-0"],
    ),
    (
        "stack-below",
        &[
            "chip-merge-show-base",
            "chip-merge-take-ours",
            "chip-merge-take-theirs",
            "button-merge-mark-resolved",
            "icon-button-merge-close",
            "icon-button-hide-bottom-pane",
        ],
    ),
];

/// In every `panels-` state the controls of each bar are inside it and apart from each other.
/// A bar without its first control is not drawn there (a hidden panel, the other mode).
fn controls_fit(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    let taken: Vec<_> = captures
        .iter()
        .map(|c| c.state)
        .filter(|s| s.name.starts_with("panels-"))
        .collect();
    let (mut bars, mut wrong) = (0, Vec::new());
    for scene in Scene::PANELS {
        let states: Vec<_> = taken
            .iter()
            .filter(|s| s.scene == scene)
            .map(|s| s.name)
            .collect();
        let found = measure::measure_all(cfg, &states, |_| {
            BARS.iter()
                .flat_map(|(bar, controls)| std::iter::once(bar).chain(*controls))
                .map(|s| (*s).to_owned())
                .collect()
        });
        for (state, found) in &found {
            let header = bounds_in(found, "stack-main").zip(bounds_in(found, "search-box"));
            if let Some((header, search)) = header
                && header.size.width >= SEARCH_HINT_FROM
                && search.size.width < SEARCH_HINT_ROOM
            {
                wrong.push(format!("{state}: the search box cuts its hint"));
            }
            for (bar, controls) in BARS {
                let drawn = controls.first().and_then(|c| bounds_in(found, c));
                let Some((_, inside)) = drawn.zip(bounds_in(found, bar)) else {
                    continue;
                };
                bars += 1;
                let mut placed: Vec<(&str, Bounds<Pixels>)> = Vec::new();
                for control in controls {
                    let Some(b) = bounds_in(found, control) else {
                        wrong.push(format!("{state}: {control} is not drawn"));
                        continue;
                    };
                    if b.left() < inside.left() - px(0.6) || b.right() > inside.right() + px(0.6) {
                        wrong.push(format!("{state}: {control} leaves {bar}"));
                    }
                    placed.push((control, b));
                }
                wrong.extend(
                    overlaps(&placed)
                        .into_iter()
                        .map(|o| format!("{state}: {o}")),
                );
            }
        }
    }
    if wrong.is_empty() {
        Ok(format!("{bars} bars in {} states", taken.len()))
    } else {
        Err(wrong.join("; "))
    }
}

/// Whether the run took `name`.
fn took(captures: &[Capture], name: &str) -> bool {
    captures.iter().any(|c| c.state.name == name)
}

/// The bounds `found` gives `selector`.
fn bounds_in(found: &[(String, Option<Bounds<Pixels>>)], selector: &str) -> Option<Bounds<Pixels>> {
    found
        .iter()
        .find(|(s, _)| s == selector)
        .and_then(|(_, b)| *b)
}

/// The owner's decision D7 C: at the smallest zoom every card of the demo's Containers draws its
/// name at 9 px, its title's box inside the card.
fn names_far_out(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    const STATE: &str = "decisions-d7-zoom-min-dark";
    if !took(captures, STATE) {
        return Ok("not taken in this run".to_owned());
    }
    let cards = Cards::of(cfg, STATE, &["", "-title", "-name-font-9.00"]);
    let mut wrong = Vec::new();
    for k in &cards.keys {
        let get = |x: &str| cards.found.get(&format!("arch-card-{k}{x}")).copied();
        match (get(""), get("-title"), get("-name-font-9.00")) {
            (Some(card), Some(title), Some(_)) => {
                let inside = title.origin.x >= card.origin.x - px(0.6)
                    && title.origin.y >= card.origin.y - px(0.6)
                    && title.origin.x + title.size.width
                        <= card.origin.x + card.size.width + px(0.6)
                    && title.origin.y + title.size.height
                        <= card.origin.y + card.size.height + px(0.6);
                if !inside {
                    wrong.push(format!("{k}'s name {title:?} leaves its card {card:?}"));
                }
            }
            (_, _, None) => wrong.push(format!("{k}'s name is not at 9 px")),
            _ => wrong.push(format!("{k}'s card or name is not drawn")),
        }
    }
    if wrong.is_empty() && !cards.keys.is_empty() {
        Ok(format!("{} cards", cards.keys.len()))
    } else if cards.keys.is_empty() {
        Err("no card".to_owned())
    } else {
        Err(wrong.join("; "))
    }
}

/// The owner's decision D8 3: the hint at the canvas's bottom left, left of the corner controls,
/// and gone after a press on the canvas.
fn hint_clear(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    const SHOWN: &str = "decisions-d8-hint-dark";
    const PRESSED: &str = "decisions-d8-hint-pressed-dark";
    if !took(captures, SHOWN) && !took(captures, PRESSED) {
        return Ok("not taken in this run".to_owned());
    }
    let found = measure::measure_all(cfg, &[SHOWN, PRESSED], |_| {
        vec![
            "arch-hint".to_owned(),
            "arch-zoom".to_owned(),
            "arch-canvas".to_owned(),
        ]
    });
    let at = |state: &str| {
        found
            .iter()
            .find(|(s, _)| *s == state)
            .map(|(_, f)| f.clone())
            .unwrap_or_default()
    };
    let shown = at(SHOWN);
    let (Some(hint), Some(zoom), Some(canvas)) = (
        bounds_in(&shown, "arch-hint"),
        bounds_in(&shown, "arch-zoom"),
        bounds_in(&shown, "arch-canvas"),
    ) else {
        return Err(format!(
            "{SHOWN}: the hint, the corner controls or the canvas is not drawn"
        ));
    };
    let mut wrong = Vec::new();
    if hint.origin.x + hint.size.width >= zoom.origin.x {
        wrong.push(format!(
            "the hint {hint:?} runs into the corner controls {zoom:?}"
        ));
    }
    let left = f32::from(hint.origin.x - canvas.origin.x);
    let bottom = f32::from(canvas.origin.y + canvas.size.height - hint.origin.y - hint.size.height);
    if (left - 10.0).abs() > 0.6 || (bottom - 10.0).abs() > 0.6 {
        wrong.push(format!(
            "the hint stands {left:.1} from the canvas's left and {bottom:.1} from its bottom"
        ));
    }
    if bounds_in(&at(PRESSED), "arch-hint").is_some() {
        wrong.push(format!("{PRESSED} still shows the hint"));
    }
    if wrong.is_empty() {
        Ok(format!(
            "{:.0} points wide, {:.0} clear of the controls",
            f32::from(hint.size.width),
            f32::from(zoom.origin.x - hint.origin.x - hint.size.width)
        ))
    } else {
        Err(wrong.join("; "))
    }
}

/// The owner's decision D8 4: the live region is in the pane head in both windows, its sentence
/// hidden at 1440 x 900 with the outline open, and drawn whole at 1728 x 1117.
fn live_sentence(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    let mut seen = Vec::new();
    let mut wrong = Vec::new();
    for (state, want) in [
        ("decisions-d8-live-1440-dark", "arch-live-hidden"),
        ("decisions-d8-live-1728-dark", "arch-live-drawn"),
    ] {
        if !took(captures, state) {
            continue;
        }
        let found = measure::measure(cfg, state, |s| {
            let text = s
                .active_architecture()
                .map(|v| v.announce.clone())
                .unwrap_or_default();
            vec![
                format!("arch-live:{text}"),
                "arch-live-drawn".to_owned(),
                "arch-live-hidden".to_owned(),
            ]
        });
        let node = found
            .first()
            .is_some_and(|(sel, b)| b.is_some() && sel.len() > "arch-live:".len());
        if !node {
            wrong.push(format!(
                "{state}: no live region with its sentence as its name"
            ));
        }
        if bounds_in(&found, want).is_none() {
            wrong.push(format!("{state}: not {want}"));
        }
        seen.push(format!("{state} {want}"));
    }
    if !wrong.is_empty() {
        Err(wrong.join("; "))
    } else if seen.is_empty() {
        Ok("not taken in this run".to_owned())
    } else {
        Ok(seen.join(", "))
    }
}

/// Every capture is the window's size times its scale factor, and not one flat colour; the file
/// on disk says the same size.
fn sizes(_: &Config, captures: &[Capture]) -> Result<String, String> {
    let mut wrong = Vec::new();
    for c in captures {
        let want = (
            (c.window.0 * c.scale).round() as u32,
            (c.window.1 * c.scale).round() as u32,
        );
        let on_disk =
            image::image_dimensions(&c.path).map_err(|e| format!("{}: {e}", c.path.display()))?;
        if c.pixels != want || on_disk != want {
            wrong.push(format!(
                "{} is {}x{} ({}x{} on disk), not {}x{}",
                c.state.name, c.pixels.0, c.pixels.1, on_disk.0, on_disk.1, want.0, want.1
            ));
        }
        if c.flat {
            wrong.push(format!("{} is one flat colour", c.state.name));
        }
    }
    if wrong.is_empty() {
        Ok(format!("{} pictures", captures.len()))
    } else {
        Err(wrong.join("; "))
    }
}

/// The run wrote each state of its table once, and nothing else.
fn names(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    let mut written: BTreeMap<&str, usize> = BTreeMap::new();
    for c in captures {
        *written.entry(c.state.name).or_default() += 1;
    }
    let mut wrong = Vec::new();
    let expected = cfg.states();
    for s in &expected {
        match written.get(s.name) {
            None => wrong.push(format!("{} was not written", s.name)),
            Some(1) => {}
            Some(n) => wrong.push(format!("{} was written {n} times", s.name)),
        }
    }
    for name in written.keys() {
        if !expected.iter().any(|s| s.name == *name) {
            wrong.push(format!("{name} is not in this run's table"));
        }
    }
    if wrong.is_empty() {
        Ok(format!("{} names", expected.len()))
    } else {
        Err(wrong.join("; "))
    }
}

/// A toast shows only in a state that raises one.
fn toasts(_: &Config, captures: &[Capture]) -> Result<String, String> {
    let wrong: Vec<String> = captures
        .iter()
        .filter(|c| c.toasts > 0 && !c.state.toast)
        .map(|c| format!("{} shows {} toast(s)", c.state.name, c.toasts))
        .collect();
    if wrong.is_empty() {
        let raised = captures.iter().filter(|c| c.state.toast).count();
        Ok(format!("{raised} state(s) raise one"))
    } else {
        Err(wrong.join("; "))
    }
}

/// The cards drawn in a state: the key of every part of its layout, and the window bounds of
/// each `arch-card-<key><suffix>` that is drawn.
struct Cards {
    keys: Vec<String>,
    found: HashMap<String, Bounds<Pixels>>,
}

impl Cards {
    /// Measures `suffixes` of every card in `state`.
    fn of(cfg: &Config, state: &'static str, suffixes: &'static [&'static str]) -> Self {
        let keys = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&keys);
        let found = measure::measure(cfg, state, move |s| {
            let ks: Vec<String> = s
                .active_architecture()
                .and_then(|v| v.layout.as_deref())
                .map(|l| l.nodes.iter().map(|n| n.key.clone()).collect())
                .unwrap_or_default();
            let selectors = ks
                .iter()
                .flat_map(|k| suffixes.iter().map(move |x| format!("arch-card-{k}{x}")))
                .collect();
            *seen.borrow_mut() = ks;
            selectors
        });
        let keys = keys.borrow().clone();
        Self {
            keys,
            found: found
                .into_iter()
                .filter_map(|(sel, b)| Some((sel, b?)))
                .collect(),
        }
    }

    /// The bounds of `arch-card-<key><suffix>`, if it is drawn.
    fn get(&self, key: &str, suffix: &str) -> Option<Bounds<Pixels>> {
        self.found.get(&format!("arch-card-{key}{suffix}")).copied()
    }
}

/// The capture of `name` in this run and its picture; `None` when the run did not take it.
fn picture<'a>(
    captures: &'a [Capture],
    name: &str,
) -> Result<Option<(&'a Capture, RgbaImage)>, String> {
    let Some(c) = captures.iter().find(|c| c.state.name == name) else {
        return Ok(None);
    };
    let img = image::open(&c.path)
        .map_err(|e| format!("{}: {e}", c.path.display()))?
        .to_rgba8();
    Ok(Some((c, img)))
}

/// The distance in RGB between two mean colours.
fn distance(a: [f64; 4], b: [f64; 4]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The strip of a card between its band and its icon chip, as high as the name row: only the
/// card's fill stands there. Half a point is left out on each side for the edges' smoothing.
fn fill_strip(cards: &Cards, key: &str) -> Option<Bounds<Pixels>> {
    let band = cards.get(key, "-band")?;
    let name = cards.get(key, "-name")?;
    let x0 = band.origin.x + band.size.width + px(0.5);
    let x1 = name.origin.x - px(0.5);
    (x1 > x0).then(|| Bounds::new(point(x0, name.origin.y), size(x1 - x0, name.size.height)))
}

/// The canvas beside a card: four 3-point patches 6 points outside its sides, a quarter of the
/// way along each (the middles are where links meet the card), and of them the one nearest the
/// canvas's own colour: the darkest in a dark theme, the lightest in the light one (a link or a
/// dot of the background is lighter than the dark canvas and darker than the light one).
fn canvas_beside(
    img: &RgbaImage,
    scale: f32,
    card: Bounds<Pixels>,
    light: bool,
) -> Option<[f64; 4]> {
    let (l, t) = (card.origin.x, card.origin.y);
    let (r, b) = (l + card.size.width, t + card.size.height);
    let (w4, h4) = (card.size.width / 4.0, card.size.height / 4.0);
    let patch = |x: Pixels, y: Pixels| Bounds::new(point(x, y), size(px(3.0), px(3.0)));
    let patches = [
        patch(l - px(9.0), t + h4 - px(1.5)),
        patch(r + px(6.0), b - h4 - px(1.5)),
        patch(l + w4 - px(1.5), t - px(9.0)),
        patch(l + w4 - px(1.5), b + px(6.0)),
    ];
    let lum = |c: &[f64; 4]| c[0] + c[1] + c[2];
    let means = patches
        .into_iter()
        .filter_map(|p| mean_color(img, scale, p));
    if light {
        means.max_by(|a, b| lum(a).total_cmp(&lum(b)))
    } else {
        means.min_by(|a, b| lum(a).total_cmp(&lum(b)))
    }
}

/// The most a stepped-back card's fill may differ from the canvas, as a share of how much the
/// resting card's fill differs from it (30 % is the aim: the card at 30 %).
const STEPPED_MAX_SHARE: f64 = 0.45;

/// A card that steps back is the same card, dimmer (ui-spec.md section 15.2): the strip between
/// its band and its chip is no further from the canvas than [`STEPPED_MAX_SHARE`] of the same
/// strip's distance with nothing highlighted. A removed card is left out (its fill is grey and
/// hatched).
fn stepped_back(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    const PAIRS: [(&str, &str); 3] = [
        ("select-worker-dark", "containers-dark"),
        ("select-worker-light", "containers-light"),
        ("since-select-new-worker-dark", "since-containers-dark"),
    ];
    let mut wrong = Vec::new();
    let mut seen = Vec::new();
    for (stepped, rest) in PAIRS {
        let (Some((sc, simg)), Some((rc, rimg))) =
            (picture(captures, stepped)?, picture(captures, rest)?)
        else {
            seen.push(format!("{stepped}: not in this run"));
            continue;
        };
        let light = stepped.contains("-light");
        let at = Cards::of(
            cfg,
            sc.state.name,
            &["", "-stepped", "-band", "-name", "-status-removed"],
        );
        let calm = Cards::of(cfg, rc.state.name, &["", "-band", "-name"]);
        let mut worst: f64 = 0.0;
        let mut count = 0;
        for key in &at.keys {
            if at.get(key, "-stepped").is_none() || at.get(key, "-status-removed").is_some() {
                continue;
            }
            let (Some(card), Some(strip), Some(calm_strip)) = (
                at.get(key, ""),
                fill_strip(&at, key),
                fill_strip(&calm, key),
            ) else {
                wrong.push(format!("{stepped}: {key}'s card is not measured"));
                continue;
            };
            let (Some(s), Some(r), Some(canvas)) = (
                mean_color(&simg, sc.scale, strip),
                mean_color(&rimg, rc.scale, calm_strip),
                canvas_beside(&simg, sc.scale, card, light),
            ) else {
                wrong.push(format!("{stepped}: {key}'s card is outside the picture"));
                continue;
            };
            let rest_d = distance(r, canvas);
            let share = distance(s, canvas) / rest_d.max(1.0);
            count += 1;
            worst = worst.max(share);
            if share > STEPPED_MAX_SHARE {
                wrong.push(format!(
                    "{stepped}: {key} is {share:.2} of its resting distance from the canvas \
                     ({:.0} against {rest_d:.0})",
                    distance(s, canvas)
                ));
            }
        }
        if count == 0 {
            wrong.push(format!("{stepped}: no card steps back"));
        }
        seen.push(format!("{stepped}: {count} cards, at most {worst:.2}"));
    }
    if wrong.is_empty() {
        Ok(seen.join("; "))
    } else {
        Err(wrong.join("; "))
    }
}

/// The least share of a badge's pixels on the rows of the card's top border that are its
/// word's or icon's `ink`: a border painted over the badge leaves none.
const BADGE_INK_MIN_SHARE: f64 = 0.05;

/// No border crosses a badge's word (ui-spec.md section 15.3: the badge lies on the border): on
/// the pixel rows where a card's top border runs, inside its badge, at least
/// [`BADGE_INK_MIN_SHARE`] of the pixels are nearer to `ink` than to the badge's colour.
fn badges_on_border(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    const STATES: [&str; 3] = [
        "since-containers-dark",
        "since-zoom-100-dark",
        "since-containers-dark-1728",
    ];
    let t = Theme::DARK;
    let words = [("NEW", t.add), ("CHANGED", t.warn), ("REMOVED", t.del)];
    let rgb = |c: gpui::Rgba| {
        [
            f64::from(c.r) * 255.0,
            f64::from(c.g) * 255.0,
            f64::from(c.b) * 255.0,
        ]
    };
    let ink = rgb(t.ink);
    let near = |p: [u8; 4], c: [f64; 3]| {
        (0..3)
            .map(|i| (f64::from(p[i]) - c[i]).powi(2))
            .sum::<f64>()
    };
    let mut wrong = Vec::new();
    let mut seen = Vec::new();
    for state in STATES {
        let Some((c, img)) = picture(captures, state)? else {
            seen.push(format!("{state}: not in this run"));
            continue;
        };
        let cards = Cards::of(
            cfg,
            c.state.name,
            &[
                "",
                "-band",
                "-badge-NEW-1.00",
                "-badge-CHANGED-1.00",
                "-badge-REMOVED-1.00",
            ],
        );
        let mut least = f64::INFINITY;
        let mut count = 0;
        for key in &cards.keys {
            for (word, color) in words {
                let Some(badge) = cards.get(key, &format!("-badge-{word}-1.00")) else {
                    continue;
                };
                let (Some(card), Some(band)) = (cards.get(key, ""), cards.get(key, "-band")) else {
                    wrong.push(format!("{state}: {key}'s card is not measured"));
                    continue;
                };
                // The band starts at the face's inner top: the painted border is above it.
                let top = f32::from(card.origin.y);
                let border = f32::from(band.origin.y - card.origin.y);
                let y0 = (top * c.scale).floor().max(0.0) as u32;
                let y1 = (((top + border) * c.scale).ceil() as u32).min(img.height());
                let x0 = (f32::from(badge.origin.x) * c.scale).ceil() as u32 + 1;
                let x1 = ((f32::from(badge.origin.x + badge.size.width) * c.scale).floor() as u32)
                    .saturating_sub(1)
                    .min(img.width());
                let badge_rgb = rgb(color);
                let (mut inked, mut all) = (0_u32, 0_u32);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let p = img.get_pixel(x, y).0;
                        all += 1;
                        inked += u32::from(near(p, ink) < near(p, badge_rgb));
                    }
                }
                let share = f64::from(inked) / f64::from(all.max(1));
                count += 1;
                least = least.min(share);
                if all == 0 || share < BADGE_INK_MIN_SHARE {
                    wrong.push(format!(
                        "{state}: on {key}'s border rows {inked} of {all} pixels of its {word} \
                         badge are ink"
                    ));
                }
            }
        }
        if count == 0 {
            wrong.push(format!("{state}: no badge"));
        }
        seen.push(format!(
            "{state}: {count} badges, ink at least {:.0} %",
            least * 100.0
        ));
    }
    if wrong.is_empty() {
        Ok(seen.join("; "))
    } else {
        Err(wrong.join("; "))
    }
}

/// What a state draws of each link: its key, its label's width at 100 % as the view model
/// estimates it, and the window bounds of each element `selectors` names for it that is drawn.
struct Links {
    found: Vec<Link>,
}

/// One link as a state draws it: its key, its label's estimated width at 100 % and its drawn
/// elements (selector and window bounds).
type Link = (String, f64, Vec<(String, Bounds<Pixels>)>);

impl Links {
    /// Measures, in `state`, the elements `selectors` names for each link (by its key).
    fn of(cfg: &Config, state: &'static str, selectors: fn(&str) -> Vec<String>) -> Self {
        let links = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&links);
        let found = measure::measure(cfg, state, move |s| {
            let ls: Vec<(String, f64)> = s
                .active_architecture()
                .and_then(|v| v.layout.as_deref())
                .map(|l| l.edges.iter().map(|e| (e.key.clone(), e.label_w)).collect())
                .unwrap_or_default();
            let sels = ls.iter().flat_map(|(k, _)| selectors(k)).collect();
            *seen.borrow_mut() = ls;
            sels
        });
        let bounds: HashMap<String, Bounds<Pixels>> = found
            .into_iter()
            .filter_map(|(sel, b)| Some((sel, b?)))
            .collect();
        let found = links
            .borrow()
            .iter()
            .map(|(k, w)| {
                let drawn = selectors(k)
                    .into_iter()
                    .filter_map(|sel| bounds.get(&sel).map(|b| (sel, *b)))
                    .collect();
                (k.clone(), *w, drawn)
            })
            .collect();
        Self { found }
    }

    /// Every drawn element, with its link's key.
    fn drawn(&self) -> Vec<(&str, Bounds<Pixels>)> {
        self.found
            .iter()
            .flat_map(|(k, _, d)| d.iter().map(move |(_, b)| (k.as_str(), *b)))
            .collect()
    }
}

/// The pairs of `rects` that share some area (touching edges do not), named by their keys.
fn overlaps(rects: &[(&str, Bounds<Pixels>)]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, (ka, a)) in rects.iter().enumerate() {
        for (kb, b) in rects.iter().skip(i + 1) {
            if a.intersects(b) {
                out.push(format!("{ka} {a:?} and {kb} {b:?}"));
            }
        }
    }
    out
}

/// The label's pill of a link.
fn label_selector(key: &str) -> Vec<String> {
    vec![format!("arch-label-{key}")]
}

/// The status mark of a link, whichever its status.
fn mark_selectors(key: &str) -> Vec<String> {
    ["new", "changed", "removed"]
        .iter()
        .map(|w| format!("arch-link-mark-{key}-{w}"))
        .collect()
}

/// The labels of a highlighted part lie apart (ui-spec.md section 5.2): with the api under the
/// pointer, as the view opens (Since at 30 days ago) and at 1728 x 1117 (with and without
/// Since), no two label pills, with the real fonts, share any area. It also judges the view
/// model's width estimate (`label_w`, which places the labels) against the pills drawn at 100 %
/// with Labels on: never more than [`SHORT_MAX`] points short, never more than [`LONG_MAX`] of
/// the pill's width long.
fn labels_apart(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    // Each state and the api's labelled links in it (Since at Nothing has no removed Mailgun).
    const STATES: [(&str, usize); 3] = [
        ("since-hover-api-dark", 9),
        ("since-hover-api-dark-1728", 9),
        ("hover-api-dark-1728", 8),
    ];
    let mut wrong = Vec::new();
    let mut seen = Vec::new();
    for (state, want) in STATES {
        if picture(captures, state)?.is_none() {
            seen.push(format!("{state}: not in this run"));
            continue;
        }
        let links = Links::of(cfg, state, label_selector);
        let drawn = links.drawn();
        if drawn.len() != want {
            wrong.push(format!(
                "{state}: {} labels drawn, not the api's {want}",
                drawn.len()
            ));
        }
        for o in overlaps(&drawn) {
            wrong.push(format!("{state}: {o}"));
        }
        seen.push(format!("{state}: {} labels apart", drawn.len()));
    }
    let width = "since-labels-on-dark";
    if picture(captures, width)?.is_some() {
        let links = Links::of(cfg, width, label_selector);
        let mut short: f64 = f64::NEG_INFINITY;
        let mut long: f64 = f64::NEG_INFINITY;
        let mut count = 0;
        for (key, w, drawn) in &links.found {
            for (_, b) in drawn {
                let d = f64::from(f32::from(b.size.width)) - w;
                count += 1;
                short = short.max(d);
                long = long.max(-d);
                let pill = f64::from(f32::from(b.size.width));
                if d > SHORT_MAX {
                    wrong.push(format!(
                        "{width}: {key}'s pill is {pill:.1} wide, {d:.1} more than its estimate {w:.1}"
                    ));
                }
                if -d > LONG_MAX * pill {
                    wrong.push(format!(
                        "{width}: {key}'s estimate {w:.1} is {:.1} longer than its pill {pill:.1}, \
                         more than {:.0} % of it",
                        -d,
                        LONG_MAX * 100.0
                    ));
                }
            }
        }
        seen.push(format!(
            "{width}: {count} widths, the estimate at most {short:.1} short and {long:.1} long"
        ));
    }
    if wrong.is_empty() {
        Ok(seen.join("; "))
    } else {
        Err(wrong.join("; "))
    }
}

/// How far the view model's estimate of a label's width may fall short of the pill drawn at
/// 100 %, in points.
const SHORT_MAX: f64 = 2.0;
/// How much longer than the pill drawn at 100 % the estimate may be, as a share of the pill's
/// width: a box much wider than its pill makes free places look taken.
const LONG_MAX: f64 = 0.15;

/// How far a pill may reach into a card's name zone, in points, in both directions at once: a
/// touch along an edge is not a cover.
const NAME_REACH_MAX: f32 = 1.0;

/// The states [`labels_off_names`] looks at, each with whether it is judged (`false`: what it
/// sees is reported and never fails the check). With the worker selected, its "thumbnails"
/// label stands in the gap above Amazon S3, a point or two over the top of S3's name zone
/// (above the text of the name, on the card's top padding): every other place of its route lies
/// on more of a card or on another of the worker's labels, so the view model's cost keeps that
/// touch. It is reported, not judged.
const NAME_STATES: [(&str, bool); 8] = [
    ("since-select-new-uncommitted-rabbitmq-dark", true),
    ("since-hover-api-dark", true),
    ("since-hover-api-dark-1728", true),
    ("hover-api-dark-1728", true),
    ("select-worker-dark", false),
    ("since-select-new-worker-dark", false),
    ("since-select-changed-redis-dark", true),
    ("since-select-removed-mailgun-dark", true),
];

/// What [`labels_off_names`] needs of a state's layout: each card's key, title and rectangle at
/// 100 %, and each link's key and label.
type NameLayout = (Vec<(String, String, Rect)>, Vec<(String, String)>);

/// No label lies on a card's name (ui-spec.md section 5.2): in each of [`NAME_STATES`], no drawn
/// pill (`arch-label-<key>`) reaches more than [`NAME_REACH_MAX`] in both directions into the
/// name zone (the view model's `name_zone`, mapped into the window through the card's drawn
/// bounds) of a card drawn at full strength (`arch-card-<key>-opacity-1.00`).
fn labels_off_names(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    let mut wrong = Vec::new();
    let mut seen = Vec::new();
    for (state, judged) in NAME_STATES {
        if picture(captures, state)?.is_none() {
            seen.push(format!("{state}: not in this run"));
            continue;
        }
        let layout: Rc<RefCell<NameLayout>> = Rc::default();
        let keep = Rc::clone(&layout);
        let found = measure::measure(cfg, state, move |s| {
            let Some(l) = s.active_architecture().and_then(|v| v.layout.as_deref()) else {
                return Vec::new();
            };
            let cards: Vec<(String, String, Rect)> = l
                .nodes
                .iter()
                .map(|n| (n.key.clone(), n.title.clone(), n.rect))
                .collect();
            let links: Vec<(String, String)> = l
                .edges
                .iter()
                .map(|e| (e.key.clone(), label_text(e)))
                .collect();
            let mut sels: Vec<String> = cards
                .iter()
                .flat_map(|(k, _, _)| {
                    [
                        format!("arch-card-{k}"),
                        format!("arch-card-{k}-opacity-1.00"),
                    ]
                })
                .collect();
            sels.extend(links.iter().map(|(k, _)| format!("arch-label-{k}")));
            *keep.borrow_mut() = (cards, links);
            sels
        });
        let bounds: HashMap<String, Bounds<Pixels>> = found
            .into_iter()
            .filter_map(|(sel, b)| Some((sel, b?)))
            .collect();
        let (cards, links) = &*layout.borrow();
        let zones: Vec<(&str, Bounds<Pixels>)> = cards
            .iter()
            .filter(|(k, _, _)| bounds.contains_key(&format!("arch-card-{k}-opacity-1.00")))
            .filter_map(|(k, title, rect)| {
                let drawn = bounds.get(&format!("arch-card-{k}"))?;
                Some((title.as_str(), in_window(&name_zone(rect)?, rect, drawn)))
            })
            .collect();
        let mut pills = 0;
        let mut covers = Vec::new();
        for (key, text) in links {
            let Some(pill) = bounds.get(&format!("arch-label-{key}")) else {
                continue;
            };
            pills += 1;
            for (title, zone) in &zones {
                let (w, h) = reach_into(pill, zone);
                if w > NAME_REACH_MAX && h > NAME_REACH_MAX {
                    covers.push(format!(
                        "\"{text}\" covers {title}'s name by {w:.1} x {h:.1}"
                    ));
                }
            }
        }
        if covers.is_empty() {
            seen.push(format!("{state}: {pills} labels off {} names", zones.len()));
        } else if judged {
            wrong.extend(covers.into_iter().map(|c| format!("{state}: {c}")));
        } else {
            seen.push(format!(
                "{state} (reported, not judged): {}",
                covers.join(", ")
            ));
        }
    }
    if wrong.is_empty() {
        Ok(seen.join("; "))
    } else {
        Err(wrong.join("; "))
    }
}

/// `zone`, a part of the card `rect` at 100 %, in the window, where the card is drawn at
/// `drawn`.
fn in_window(zone: &Rect, rect: &Rect, drawn: &Bounds<Pixels>) -> Bounds<Pixels> {
    let sx = f64::from(f32::from(drawn.size.width)) / rect.w;
    let sy = f64::from(f32::from(drawn.size.height)) / rect.h;
    let x = f64::from(f32::from(drawn.origin.x)) + (zone.x - rect.x) * sx;
    let y = f64::from(f32::from(drawn.origin.y)) + (zone.y - rect.y) * sy;
    Bounds::new(
        point(px(x as f32), px(y as f32)),
        size(px((zone.w * sx) as f32), px((zone.h * sy) as f32)),
    )
}

/// How far `a` reaches into `b`: the width and the height they share (0 for a direction they
/// do not share).
fn reach_into(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> (f32, f32) {
    let w = (a.origin.x + a.size.width).min(b.origin.x + b.size.width) - a.origin.x.max(b.origin.x);
    let h =
        (a.origin.y + a.size.height).min(b.origin.y + b.size.height) - a.origin.y.max(b.origin.y);
    (f32::from(w).max(0.0), f32::from(h).max(0.0))
}

/// With nothing highlighted, no two status marks of the links (ui-spec.md section 5.2) share any
/// area, as the view opens and at 1728 x 1117.
fn marks_apart(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    const STATES: [&str; 2] = ["since-containers-dark", "since-containers-dark-1728"];
    let mut wrong = Vec::new();
    let mut seen = Vec::new();
    for state in STATES {
        if picture(captures, state)?.is_none() {
            seen.push(format!("{state}: not in this run"));
            continue;
        }
        let links = Links::of(cfg, state, mark_selectors);
        let drawn = links.drawn();
        if drawn.len() < 2 {
            wrong.push(format!("{state}: {} marks drawn", drawn.len()));
        }
        for o in overlaps(&drawn) {
            wrong.push(format!("{state}: {o}"));
        }
        seen.push(format!("{state}: {} marks apart", drawn.len()));
    }
    if wrong.is_empty() {
        Ok(seen.join("; "))
    } else {
        Err(wrong.join("; "))
    }
}

/// The floor of the view's automatic fit (the mock's 50 %): a picture larger than the canvas
/// even at it may reach under the corner controls.
const FIT_FLOOR: f64 = 0.5;

/// What a state draws of its diagram, for [`fit_clear_of_corner`]: the cards' keys and the
/// layout's size at 100 %, or nothing when it shows no canvas.
type Drawn = Option<(Vec<String>, (f64, f64))>;

/// In every picture at the view's own fit (the table's `Zoom::Fit`) that shows a diagram on the
/// canvas, of the demo and of the model given with `--model`, no card shares any area with the
/// corner controls (Labels, the zoom and Fit), unless the picture is larger than the canvas
/// even at the fit's floor (it then starts at the canvas's edge as before).
fn fit_clear_of_corner(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    let mut scenes: Vec<(Scene, Vec<&'static str>)> = Vec::new();
    for c in captures.iter().filter(|c| c.state.zoom == Zoom::Fit) {
        match scenes.iter_mut().find(|(s, _)| *s == c.state.scene) {
            Some((_, names)) => names.push(c.state.name),
            None => scenes.push((c.state.scene, vec![c.state.name])),
        }
    }
    let mut wrong = Vec::new();
    let (mut clear, mut larger) = (Vec::new(), Vec::new());
    for (_, names) in scenes {
        let drawn: Rc<RefCell<Vec<Drawn>>> = Rc::new(RefCell::new(Vec::new()));
        let seen = Rc::clone(&drawn);
        let found = measure::measure_all(cfg, &names, move |s| {
            let layout = s
                .active_architecture()
                .filter(|v| v.shown)
                .and_then(|v| v.layout.as_deref())
                .filter(|l| !l.nodes.is_empty());
            let Some(l) = layout else {
                seen.borrow_mut().push(None);
                return Vec::new();
            };
            let keys: Vec<String> = l.nodes.iter().map(|n| n.key.clone()).collect();
            let mut sels: Vec<String> = keys.iter().map(|k| format!("arch-card-{k}")).collect();
            sels.push("arch-zoom".to_owned());
            sels.push("arch-canvas".to_owned());
            seen.borrow_mut().push(Some((keys, (l.width, l.height))));
            sels
        });
        for ((state, found), drawn) in found.into_iter().zip(drawn.borrow().iter()) {
            let Some((keys, (lw, lh))) = drawn else {
                continue;
            };
            let bounds: HashMap<String, Bounds<Pixels>> = found
                .into_iter()
                .filter_map(|(sel, b)| Some((sel, b?)))
                .collect();
            let (Some(corner), Some(canvas)) = (bounds.get("arch-zoom"), bounds.get("arch-canvas"))
            else {
                continue;
            };
            let too_large = lw * FIT_FLOOR > f64::from(f32::from(canvas.size.width))
                || lh * FIT_FLOOR > f64::from(f32::from(canvas.size.height));
            let under: Vec<&String> = keys
                .iter()
                .filter(|k| {
                    bounds
                        .get(&format!("arch-card-{k}"))
                        .is_some_and(|b| b.intersects(corner))
                })
                .collect();
            if too_large {
                larger.push(format!("{state} ({} under)", under.len()));
            } else if under.is_empty() {
                clear.push(state);
            } else {
                wrong.push(format!(
                    "{state}: {} under the corner controls {corner:?}",
                    under
                        .iter()
                        .map(|k| k.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
    }
    if wrong.is_empty() {
        Ok(format!(
            "{} pictures clear; larger than the canvas at {:.0} %: {}",
            clear.len(),
            FIT_FLOOR * 100.0,
            if larger.is_empty() {
                "none".to_owned()
            } else {
                larger.join(", ")
            }
        ))
    } else {
        Err(wrong.join("; "))
    }
}

/// How far apart two layers' edges may be drawn: half a point.
const EDGE_TOLERANCE: f32 = 0.5;

/// In Gitaverse's Components (`--model`), every layer's background (`arch-layer-*`) has the
/// same left and right edges, within half a point (ui-spec.md section 5, the mock: the bands
/// have the picture's width and their cards are centred in them).
fn layers_aligned(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    const STATE: &str = "gitaverse-components-dark";
    if picture(captures, STATE)?.is_none() {
        return Ok(format!("{STATE}: not in this run"));
    }
    let found = measure::measure(cfg, STATE, |s| {
        s.active_architecture()
            .and_then(|v| v.layout.as_deref())
            .map(|l| {
                l.groups
                    .iter()
                    .map(|g| format!("arch-layer-{}", g.key))
                    .collect()
            })
            .unwrap_or_default()
    });
    let mut edges = Vec::new();
    let mut wrong = Vec::new();
    for (sel, b) in found {
        match b {
            Some(b) => {
                let left = f32::from(b.origin.x);
                edges.push((sel, left, left + f32::from(b.size.width)));
            }
            None => wrong.push(format!("{sel} is not drawn")),
        }
    }
    if edges.len() < 2 {
        wrong.push(format!("{} layers drawn", edges.len()));
    }
    if let Some((_, left, right)) = edges.first().cloned() {
        for (sel, l, r) in &edges {
            if (l - left).abs() > EDGE_TOLERANCE || (r - right).abs() > EDGE_TOLERANCE {
                wrong.push(format!(
                    "{sel} spans {l:.1}..{r:.1}, the first layer {left:.1}..{right:.1}"
                ));
            }
        }
    }
    if wrong.is_empty() {
        Ok(format!(
            "{STATE}: {} layers, all {:.1}..{:.1}",
            edges.len(),
            edges.first().map_or(0.0, |e| e.1),
            edges.first().map_or(0.0, |e| e.2)
        ))
    } else {
        Err(wrong.join("; "))
    }
}

/// Runs every check, prints one line for each and says whether all passed.
pub(crate) fn run_all(cfg: &Config, captures: &[Capture]) -> bool {
    let mut ok = true;
    for (name, check) in CHECKS {
        match check(cfg, captures) {
            Ok(saw) => println!("check ok     {name}: {saw}"),
            Err(why) => {
                ok = false;
                println!("check FAILED {name}: {why}");
            }
        }
    }
    ok
}

/// The states that select a part with evidence; the last two take `--model`.
const EVIDENCE_STATES: [&str; 10] = [
    "select-worker-dark",
    "select-worker-evidence-dark",
    "select-config-evidence-dark",
    "since-select-new-worker-dark",
    "since-select-changed-redis-dark",
    "since-select-removed-mailgun-dark",
    "since-select-removed-mailgun-evidence-dark",
    "since-select-new-uncommitted-rabbitmq-dark",
    "gitaverse-select-component-dark",
    "gitaverse-select-desktop-evidence-dark",
];

/// In each state that selects a part with evidence, the store holds a ready excerpt of the
/// selection's first evidence row, and that excerpt is of the row's file: its path is the row's
/// and, where the row cites lines, its cited start and count are theirs. (An excerpt of
/// another file, such as the fake bridge's default lines, would open the row on text that does
/// not prove it.)
fn evidence_rows_own_file(cfg: &Config, captures: &[Capture]) -> Result<String, String> {
    let taken: Vec<&'static str> = EVIDENCE_STATES
        .iter()
        .copied()
        .filter(|name| captures.iter().any(|c| c.state.name == *name))
        .collect();
    if taken.is_empty() {
        return Ok("no such state in this run".to_owned());
    }
    // One pass of each scene that takes some of them.
    let mut scenes: Vec<(Scene, Vec<&'static str>)> = Vec::new();
    for name in &taken {
        let scene = crate::run::Run::state(name).scene;
        match scenes.iter_mut().find(|(s, _)| *s == scene) {
            Some((_, names)) => names.push(name),
            None => scenes.push((scene, vec![name])),
        }
    }
    let mut wrong = Vec::new();
    for (_, names) in &scenes {
        let seen: Rc<RefCell<Vec<Result<String, String>>>> = Rc::default();
        let log = Rc::clone(&seen);
        let found = measure::measure_all(cfg, names, move |s| {
            log.borrow_mut().push(open_row_of(s));
            Vec::new()
        });
        let seen = seen.borrow();
        for ((name, _), verdict) in found.iter().zip(seen.iter()) {
            if let Err(why) = verdict {
                wrong.push(format!("{name}: {why}"));
            }
        }
        if seen.len() != names.len() {
            wrong.push(format!("{} states judged of {}", seen.len(), names.len()));
        }
    }
    if wrong.is_empty() {
        Ok(format!(
            "{} states, each open on its own row's file",
            taken.len()
        ))
    } else {
        Err(wrong.join("; "))
    }
}

/// Whether the store's excerpt of the selection's first evidence row is of that row's file and
/// lines; what it saw when it is, why when it is not.
fn open_row_of(s: &gitaverse_ui_model::AppState) -> Result<String, String> {
    let view = s.active_architecture().ok_or("no architecture view")?;
    let selection = view.selection.clone().ok_or("nothing is selected")?;
    // A removed part is in the merged model only.
    let mut rows = view
        .model
        .as_deref()
        .map(|m| evidence_of(m, &selection))
        .unwrap_or_default();
    if rows.is_empty() {
        rows = view
            .merged
            .as_deref()
            .map(|m| evidence_of(m, &selection))
            .unwrap_or_default();
    }
    let row = rows.first().ok_or("the selection has no evidence")?;
    let at = format!("{}:{:?}", row.path, row.lines.map(|l| (l.start, l.lines)));
    match view.excerpts.get(&0) {
        Some(ExcerptState::Ready(x)) => {
            let mut off = Vec::new();
            if *x.path != *row.path {
                off.push(format!("its path is {}", x.path));
            }
            if let Some(span) = row.lines
                && (x.cited_start, x.cited_lines) != (span.start, span.lines)
            {
                off.push(format!("it cites {}+{}", x.cited_start, x.cited_lines));
            }
            if off.is_empty() {
                Ok(at)
            } else {
                Err(format!(
                    "the row {at} opens on another file or lines: {} (first line there: {:?})",
                    off.join(", "),
                    x.lines.first()
                ))
            }
        }
        Some(ExcerptState::Loading) => Err(format!("the row {at} is still loading")),
        Some(ExcerptState::Failed(why)) => Err(format!("the row {at} failed: {why}")),
        None => Err(format!("the row {at} has no excerpt")),
    }
}
