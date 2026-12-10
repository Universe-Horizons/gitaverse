//! Token values against `tokens.css` (spot checks of each theme).

use gitaverse_ui_model::architecture::Tone;
use gpui::rgb;

use super::*;

#[test]
fn the_dark_theme_is_the_starfield_of_the_prototype() {
    assert_eq!(Theme::DARK.bg, rgb(0x0004_050b));
    assert_eq!(Theme::DARK.accent, rgb(0x008e_7cff));
    assert!((Theme::DARK.panel.a - 0.74).abs() < f32::EPSILON);
    assert_eq!(Theme::DARK.shadow.blur, 50.0);
}

#[test]
fn light_and_high_contrast_override_the_root_tokens_and_inherit_the_rest() {
    assert_eq!(Theme::LIGHT.accent, rgb(0x005a_45e0));
    assert_eq!(Theme::HIGH_CONTRAST.accent, rgb(0x00ff_d400));
    assert_eq!(Theme::HIGH_CONTRAST.star.a, 0.0);
    // `--oursBg` is defined in the root block only.
    assert_eq!(Theme::LIGHT.ours_bg, Theme::DARK.ours_bg);
    assert_eq!(Theme::HIGH_CONTRAST.shadow.spread, 2.0);
}

#[test]
fn for_kind_picks_the_theme() {
    for kind in [ThemeKind::Dark, ThemeKind::Light, ThemeKind::HighContrast] {
        assert_eq!(Theme::for_kind(kind).kind, kind);
    }
}

/// `color` over an opaque `under` (alpha compositing).
fn over(color: Rgba, under: Rgba) -> Rgba {
    let a = color.a;
    Rgba {
        r: color.r * a + under.r * (1.0 - a),
        g: color.g * a + under.g * (1.0 - a),
        b: color.b * a + under.b * (1.0 - a),
        a: 1.0,
    }
}

/// WCAG 2 relative luminance.
fn luminance(c: Rgba) -> f32 {
    let lin = |v: f32| {
        if v <= 0.039_28 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// The chart colours of the composition bar (and "Other", `muted`) stand out from the surface
/// they sit on by at least 3:1 in every theme (WCAG 1.4.11, non-text contrast). "Other" uses
/// `muted`: `faint` is 2.7:1 in the light theme.
#[test]
fn chart_colours_have_three_to_one_contrast_against_the_surface() {
    for t in [Theme::DARK, Theme::LIGHT, Theme::HIGH_CONTRAST] {
        let surface = over(t.surface, over(t.panel, t.bg));
        for (i, c) in t.chart.iter().chain([&t.muted]).enumerate() {
            let ratio = contrast(*c, surface);
            assert!(ratio >= 3.0, "{:?} chart{} is {ratio:.2}:1", t.kind, i + 1);
        }
        assert_eq!(t.token("chart1"), Some(t.chart[0]));
        assert_eq!(t.token("chart6"), Some(t.chart[5]));
        assert_eq!(t.chart_color(7), t.chart[1]);
    }
}

/// Link-style buttons ("Show me" in "What's new") are accent text on a dialog's `raised`
/// background, and the dialog's icon glyphs use `accent`, `add` and `muted` there: each reads
/// at 4.5:1 or more in every theme (WCAG 1.4.3).
#[test]
fn link_buttons_are_readable_on_dialogs() {
    for t in [Theme::DARK, Theme::LIGHT, Theme::HIGH_CONTRAST] {
        let raised = over(t.raised, t.bg);
        for (name, c) in [("accent", t.accent), ("add", t.add), ("muted", t.muted)] {
            let ratio = contrast(c, raised);
            assert!(
                ratio >= 4.5,
                "{:?} {name} on raised is {ratio:.2}:1",
                t.kind
            );
        }
    }
}

const THEMES: [Theme; 3] = [Theme::DARK, Theme::LIGHT, Theme::HIGH_CONTRAST];

/// The ten kind colours of Architecture as José approved them on 2026-12-10 (ui-spec.md §15.1,
/// decision J15), in the order of `Tone::KINDS`. A change here is his to make, and the tests
/// below must still pass without a threshold lowered.
const ARCH_DARK: [u32; 10] = [
    0x00FF_AE93,
    0x00E6_79B4,
    0x0056_B4E9,
    0x00CB_5A01,
    0x00A9_59D4,
    0x00C6_A002,
    0x0001_9A78,
    0x0048_EDFF,
    0x00E6_E84F,
    0x0000_729E,
];
const ARCH_LIGHT: [u32; 10] = [
    0x00C2_736E,
    0x00B4_3278,
    0x0000_72B2,
    0x008B_3111,
    0x0072_1D99,
    0x0075_7313,
    0x0001_5F4D,
    0x0004_9A99,
    0x004C_9D00,
    0x0000_30DE,
];
const ARCH_HIGH_CONTRAST: [u32; 10] = [
    0x00FF_C392,
    0x00FF_8CC8,
    0x0000_C8FF,
    0x00E6_803A,
    0x00BC_70EE,
    0x00C9_C504,
    0x0000_B384,
    0x0069_FAFF,
    0x00FC_FF68,
    0x0000_88AC,
];

/// The token names of the ten kinds, in the order of `Tone::KINDS`.
const ARCH_TOKENS: [&str; 10] = [
    "archActor",
    "archFrontend",
    "archService",
    "archWorker",
    "archQueue",
    "archCache",
    "archDatabase",
    "archStorage",
    "archExternal",
    "archPipeline",
];

/// The four surfaces a part's chip, band and badge sit on, as painted: `bg`, `panel` over `bg`,
/// `surface` over `panel` over `bg`, and `raised` (the card) over `bg`.
fn surfaces(t: &Theme) -> [(&'static str, Rgba); 4] {
    let panel = over(t.panel, t.bg);
    [
        ("bg", over(t.bg, t.bg)),
        ("panel", panel),
        ("surface", over(t.surface, panel)),
        ("raised", over(t.raised, t.bg)),
    ]
}

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    Rgba { a, ..c }
}

#[test]
fn the_ten_kind_colours_are_the_approved_values_in_the_order_of_the_kinds() {
    for (t, values) in [
        (Theme::DARK, ARCH_DARK),
        (Theme::LIGHT, ARCH_LIGHT),
        (Theme::HIGH_CONTRAST, ARCH_HIGH_CONTRAST),
    ] {
        assert_eq!(t.arch, values.map(rgb), "{:?}", t.kind);
        for (i, (tone, name)) in Tone::KINDS.iter().zip(ARCH_TOKENS).enumerate() {
            assert_eq!(t.arch_color(*tone), t.arch[i], "{:?} {tone:?}", t.kind);
            assert_eq!(t.token(name), Some(t.arch[i]), "{:?} {name}", t.kind);
        }
        assert_eq!(t.arch_color(Tone::Neutral), t.muted);
    }
    // Service is `chart2` everywhere; frontend is `chart5` (`chart4` in high contrast).
    assert_eq!(Theme::DARK.arch_color(Tone::Service), Theme::DARK.chart[1]);
    assert_eq!(
        Theme::LIGHT.arch_color(Tone::Frontend),
        Theme::LIGHT.chart[4]
    );
    assert_eq!(
        Theme::HIGH_CONTRAST.arch_color(Tone::Frontend),
        Theme::HIGH_CONTRAST.chart[3]
    );
}

/// Every kind colour stands out from every surface it sits on by at least 3:1 (WCAG 1.4.11).
/// The lowest: 3.33 in the dark theme (pipeline on `surface`), 3.0025 in the light theme
/// (external on `surface`: it passes by a hair on purpose, the threshold is not rounded) and
/// 4.60 in high contrast (pipeline on `raised`).
#[test]
fn every_kind_colour_has_three_to_one_against_every_surface() {
    for t in THEMES {
        for (tone, c) in Tone::KINDS.iter().zip(t.arch) {
            for (name, surface) in surfaces(&t) {
                let ratio = contrast(c, surface);
                assert!(
                    ratio >= 3.0,
                    "{:?} {tone:?} on {name} is {ratio:.4}:1",
                    t.kind
                );
            }
        }
    }
}

/// The icon on a kind's chip is `ink`: at least 3:1 (lowest 3.56, 3.43 and 5.12).
#[test]
fn ink_has_three_to_one_on_every_kind_colour() {
    for t in THEMES {
        for (tone, c) in Tone::KINDS.iter().zip(t.arch) {
            let ratio = contrast(t.ink, c);
            assert!(ratio >= 3.0, "{:?} ink on {tone:?} is {ratio:.2}:1", t.kind);
        }
    }
}

/// The colours of NEW, CHANGED and REMOVED stand out from the four surfaces by at least 3:1
/// (lowest 4.47, the light theme's `warn` on `surface`).
#[test]
fn the_status_colours_have_three_to_one_against_every_surface() {
    for t in THEMES {
        for (status, c) in [("add", t.add), ("warn", t.warn), ("del", t.del)] {
            for (name, surface) in surfaces(&t) {
                let ratio = contrast(c, surface);
                assert!(
                    ratio >= 3.0,
                    "{:?} {status} on {name} is {ratio:.2}:1",
                    t.kind
                );
            }
        }
    }
}

/// A removed part is greyed, never made transparent (ui-spec.md §15.3): its text keeps 4.5:1,
/// also where a letter crosses a stripe of the hatch; its band and chip in `faint` keep 3:1
/// against the card and under the icon; its border and a removed link, `del` at 75 %, keep 3:1
/// against their ground.
#[test]
fn a_removed_part_keeps_its_contrast() {
    for t in THEMES {
        let k = t.kind;
        let raised = over(t.raised, t.bg);
        let text = contrast(t.muted, raised);
        assert!(text >= 4.5, "{k:?} muted on raised is {text:.2}:1");
        let stripe = over(t.arch_removed_hatch(), raised);
        let crossed = contrast(t.muted, stripe);
        assert!(crossed >= 4.5, "{k:?} muted on the hatch is {crossed:.2}:1");
        let band = contrast(t.faint, raised);
        assert!(band >= 3.0, "{k:?} faint on raised is {band:.2}:1");
        let icon = contrast(t.ink, t.faint);
        assert!(icon >= 3.0, "{k:?} ink on faint is {icon:.2}:1");
        let border = contrast(over(with_alpha(t.del, 0.75), raised), raised);
        assert!(border >= 3.0, "{k:?} the border is {border:.2}:1");
        let bg = over(t.bg, t.bg);
        let link = contrast(over(with_alpha(t.del, 0.75), bg), bg);
        assert!(link >= 3.0, "{k:?} a removed link is {link:.2}:1");
    }
    assert!((Theme::DARK.arch_removed_hatch().a - 0.2).abs() < f32::EPSILON);
    assert!((Theme::LIGHT.arch_removed_hatch().a - 0.2).abs() < f32::EPSILON);
    assert!((Theme::HIGH_CONTRAST.arch_removed_hatch().a - 0.4).abs() < f32::EPSILON);
    assert_eq!(
        with_alpha(Theme::LIGHT.arch_removed_hatch(), 1.0),
        Theme::LIGHT.del
    );
}

/// Protanopia and deuteranopia at full severity (Machado, Oliveira and Fernandes 2009), row by
/// row, applied to linear RGB.
const PROTANOPIA: [[f64; 3]; 3] = [
    [0.152_286, 1.052_583, -0.204_868],
    [0.114_503, 0.786_281, 0.099_216],
    [-0.003_882, -0.048_116, 1.051_998],
];
const DEUTERANOPIA: [[f64; 3]; 3] = [
    [0.367_322, 0.860_646, -0.227_968],
    [0.280_085, 0.672_501, 0.047_413],
    [-0.011_820, 0.042_940, 0.968_881],
];

/// `color` as a reader with the deficiency `matrix` sees it, in `OKLab`.
fn simulated_oklab(color: Rgba, matrix: &[[f64; 3]; 3]) -> [f64; 3] {
    let lin = |v: f32| {
        let v = f64::from(v);
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let rgb = [lin(color.r), lin(color.g), lin(color.b)];
    let [red, green, blue] =
        matrix.map(|row| (row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]).clamp(0.0, 1.0));
    let long = (0.412_221_470_8 * red + 0.536_332_536_3 * green + 0.051_445_992_9 * blue).cbrt();
    let medium = (0.211_903_498_2 * red + 0.680_699_545_1 * green + 0.107_396_956_6 * blue).cbrt();
    let short = (0.088_302_461_9 * red + 0.281_718_837_6 * green + 0.629_978_700_5 * blue).cbrt();
    [
        0.210_454_255_3 * long + 0.793_617_785_0 * medium - 0.004_072_046_8 * short,
        1.977_998_495_1 * long - 2.428_592_205_0 * medium + 0.450_593_709_9 * short,
        0.025_904_037_1 * long + 0.782_771_766_2 * medium - 0.808_675_766_0 * short,
    ]
}

/// The distance of `a` and `b` (`OKLab` × 100) for the reader who tells them apart worse: the
/// smaller of the protanopia and the deuteranopia distance.
fn cvd_distance(a: Rgba, b: Rgba) -> f64 {
    [&PROTANOPIA, &DEUTERANOPIA]
        .into_iter()
        .map(|m| {
            let (p, q) = (simulated_oklab(a, m), simulated_oklab(b, m));
            100.0 * ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

/// The colour-vision-deficiency helper agrees with itself and tells black from white.
#[test]
fn the_simulated_distance_is_symmetric_and_zero_for_one_colour() {
    let (a, b) = (rgb(0x0000_729E), rgb(0x00A9_59D4));
    assert!((cvd_distance(a, b) - cvd_distance(b, a)).abs() < 1e-12);
    assert!(cvd_distance(a, a).abs() < 1e-12);
    assert!(cvd_distance(rgb(0x0000_0000), rgb(0x00FF_FFFF)) > 99.0);
}

/// The ten kinds stay apart for a red-green colour-blind reader: neighbours in the legend and
/// the columns at least 8.0 (measured 8.6, 11.5 and 10.3), any two of the ten at least 7.0
/// (8.6, 7.4, 9.5: any two can meet in the Overview, the outline, an exported legend, or a
/// Containers diagram where a build tool wears the pipeline's colour), the nine kinds of a
/// Containers diagram at least 7.5 (8.6, 7.9, 9.7), and queue against pipeline at least 8.0
/// (9.1, 11.1, 10.6; an earlier palette had them 2.4 apart in the dark theme).
#[test]
fn the_kinds_stay_apart_under_colour_vision_deficiency() {
    let index = |tone: Tone| Tone::KINDS.iter().position(|k| *k == tone).unwrap();
    for t in THEMES {
        let k = t.kind;
        for (i, pair) in t.arch.windows(2).enumerate() {
            let d = cvd_distance(pair[0], pair[1]);
            let (a, b) = (Tone::KINDS[i], Tone::KINDS[i + 1]);
            assert!(
                d >= 8.0,
                "{k:?} neighbours {a:?} and {b:?} are {d:.2} apart"
            );
        }
        for i in 0..10 {
            for j in (i + 1)..10 {
                let d = cvd_distance(t.arch[i], t.arch[j]);
                let (a, b) = (Tone::KINDS[i], Tone::KINDS[j]);
                assert!(d >= 7.0, "{k:?} {a:?} and {b:?} are {d:.2} apart");
                if a != Tone::Actor {
                    assert!(
                        d >= 7.5,
                        "{k:?} in Containers, {a:?} and {b:?} are {d:.2} apart"
                    );
                }
            }
        }
        let d = cvd_distance(t.arch[index(Tone::Queue)], t.arch[index(Tone::Pipeline)]);
        assert!(d >= 8.0, "{k:?} queue and pipeline are {d:.2} apart");
    }
}
