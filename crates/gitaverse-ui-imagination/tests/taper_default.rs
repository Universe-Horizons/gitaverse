//! A stroke whose taper is the default length (2.5 brush sizes) renders pixel for pixel as it
//! did before a brush could set its taper length.
//!
//! The pencil's strokes are rendered with engine 3, as recorded, and with engine 4 (the
//! pencil's current engine, which builds up only where a stroke comes back over itself; none
//! of these shapes does), against the same hashes.
//!
//! The hashes were recorded from the tree before the taper length existed (step 6), on the
//! machine the work was done on, and are pinned to it: a pixel's last bit may differ on
//! another platform's maths (the same pinning as `raster`'s own goldens, which are Linux's and
//! cover the same ground there). The engine's other tests hold the rest of the contract
//! (`feel::tests`, `outline::tests`, `format::tests`).

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp,
    clippy::many_single_char_names,
    reason = "test data"
)]

use gitaverse_ui_imagination::model::{BrushKind, Dynamics, Engine, Rgb8, Stroke, StrokePoint};
use gitaverse_ui_imagination::raster::render_stroke_scaled;
use tiny_skia::{Color, Pixmap};

/// FNV-1a over a pixmap's bytes.
fn fnv(p: &Pixmap) -> u64 {
    p.data().iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The shapes the strokes are drawn along: a long wave with a pressure that grows, a short
/// stroke (it keeps its body), an arc and a circle that closes on itself.
fn shape(name: &str) -> Vec<StrokePoint> {
    let point = |x: f32, y: f32, p: f32| StrokePoint::new(x, y, p);
    match name {
        "wave" => (0..40)
            .map(|i| {
                let t = i as f32 / 39.0;
                let u = t * t * 0.5 + t * 0.5;
                point(
                    10.0 + u * 95.0,
                    60.0 + (t * 9.0).sin() * 30.0,
                    0.05 + 0.95 * t,
                )
            })
            .collect(),
        "short" => (0..7)
            .map(|i| point(40.0 + 2.0 * i as f32, 60.0, 0.4 + 0.1 * i as f32))
            .collect(),
        "arc" => (0..30)
            .map(|i| {
                let a = 0.2 + 2.4 * i as f32 / 29.0;
                point(60.0 + 45.0 * a.cos(), 100.0 - 70.0 * a.sin(), 0.8)
            })
            .collect(),
        "circle" => (0..=36)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / 36.0;
                point(60.0 + 35.0 * a.cos(), 60.0 + 35.0 * a.sin(), 0.9)
            })
            .collect(),
        other => panic!("no shape {other}"),
    }
}

/// Every brush with its ends tapered, over every shape, at 1 and 2 pixels a canvas pixel; the
/// pencil's strokes with `pencil` as their engine.
fn renders(pencil: Engine) -> Vec<(String, u64)> {
    let dynamics = |brush: BrushKind| {
        let d = Dynamics::default_for(brush);
        if brush == BrushKind::Pencil {
            Dynamics {
                engine: pencil,
                ..d
            }
        } else {
            d
        }
    };
    let mut out = Vec::new();
    let brushes = [
        (BrushKind::Ink, 6.0, 1.0),
        (BrushKind::Ink, 2.0, 1.0),
        (BrushKind::Marker, 24.0, 0.5),
        (BrushKind::Eraser, 18.0, 1.0),
        (BrushKind::Pencil, 3.0, 1.0),
        (BrushKind::Airbrush, 30.0, 0.6),
    ];
    for (brush, size, opacity) in brushes {
        for name in ["wave", "short", "arc", "circle"] {
            for scale in [1.0_f32, 2.0] {
                let stroke = Stroke {
                    brush,
                    color: Rgb8::new(200, 30, 20),
                    size,
                    opacity,
                    points: shape(name),
                    fill: None,
                    dynamics: Some(Dynamics {
                        taper: true,
                        ..dynamics(brush)
                    }),
                };
                let side = (130.0 * scale) as u32;
                let mut p = Pixmap::new(side, side).unwrap();
                if brush == BrushKind::Eraser {
                    p.fill(Color::from_rgba8(40, 60, 80, 255));
                }
                render_stroke_scaled(&mut p, &stroke, scale);
                out.push((format!("{brush:?} {size} {name} x{scale}"), fnv(&p)));
            }
        }
    }
    // The pencil's own lift-off taper, without the chip.
    for name in ["wave", "short"] {
        let stroke = Stroke {
            brush: BrushKind::Pencil,
            color: Rgb8::new(30, 30, 30),
            size: 3.0,
            opacity: 1.0,
            points: shape(name),
            fill: None,
            dynamics: Some(dynamics(BrushKind::Pencil)),
        };
        let mut p = Pixmap::new(130, 130).unwrap();
        render_stroke_scaled(&mut p, &stroke, 1.0);
        out.push((format!("Pencil 3 untapered {name} x1"), fnv(&p)));
    }
    out
}

#[test]
fn tapered_strokes_at_the_default_length_render_as_recorded() {
    const WANT: [(&str, u64); 50] = [
        ("Ink 6 wave x1", 0x5d3c_9c28_9cf3_7fa2),
        ("Ink 6 wave x2", 0x7c40_21c2_bbfc_fa32),
        ("Ink 6 short x1", 0x2d43_68c0_ade1_d255),
        ("Ink 6 short x2", 0xa3be_0181_6cb7_3861),
        ("Ink 6 arc x1", 0x65a5_e0df_4a13_1c36),
        ("Ink 6 arc x2", 0x2fe4_98e9_4ef0_8f5a),
        ("Ink 6 circle x1", 0x8a42_db42_bdd0_1461),
        ("Ink 6 circle x2", 0x130b_dc65_bcd9_5b67),
        ("Ink 2 wave x1", 0x12c1_e683_81cc_31ac),
        ("Ink 2 wave x2", 0x932c_0bd5_1aa8_6e24),
        ("Ink 2 short x1", 0x625a_f275_0fd9_ff39),
        ("Ink 2 short x2", 0x0523_4fff_c740_7141),
        ("Ink 2 arc x1", 0x99ab_9a3b_1337_bb10),
        ("Ink 2 arc x2", 0x9afa_7996_434b_3b23),
        ("Ink 2 circle x1", 0x1536_2c3f_1b19_26fd),
        ("Ink 2 circle x2", 0x560e_34b6_4a60_c1b5),
        ("Marker 24 wave x1", 0xa38d_fa40_6441_ad36),
        ("Marker 24 wave x2", 0x3e2f_8e0c_5caf_e07d),
        ("Marker 24 short x1", 0xb071_0e0e_652f_8671),
        ("Marker 24 short x2", 0xf36f_000d_8a11_b8ed),
        ("Marker 24 arc x1", 0xb64f_57ce_76ee_dae8),
        ("Marker 24 arc x2", 0x2437_71ac_7aee_64fb),
        ("Marker 24 circle x1", 0xd1eb_fa23_57dd_5dea),
        ("Marker 24 circle x2", 0x61d4_c8ac_637f_5c21),
        ("Eraser 18 wave x1", 0x1526_fa33_e5d9_1723),
        ("Eraser 18 wave x2", 0x4a15_2481_6333_0e71),
        ("Eraser 18 short x1", 0x2669_75f8_b25d_29d9),
        ("Eraser 18 short x2", 0x9188_515a_3303_6325),
        ("Eraser 18 arc x1", 0xbd67_51dd_4b32_3058),
        ("Eraser 18 arc x2", 0x060d_420b_9665_87dd),
        ("Eraser 18 circle x1", 0xd484_c5ac_e892_4cd9),
        ("Eraser 18 circle x2", 0x64c0_f9c8_173c_9665),
        ("Pencil 3 wave x1", 0xeb2c_d5ee_ed9b_e3d0),
        ("Pencil 3 wave x2", 0x4850_49e1_246e_eb48),
        ("Pencil 3 short x1", 0x47ca_b2ed_debd_8a34),
        ("Pencil 3 short x2", 0x44c8_399c_a26a_ea09),
        ("Pencil 3 arc x1", 0x6121_95d3_f86e_68af),
        ("Pencil 3 arc x2", 0xfde1_fabc_6347_f30f),
        ("Pencil 3 circle x1", 0xc423_a515_5a04_b7ce),
        ("Pencil 3 circle x2", 0x3c66_6fe2_b768_23d2),
        ("Airbrush 30 wave x1", 0x87c9_6eff_04ce_ebcb),
        ("Airbrush 30 wave x2", 0x0896_6d38_80d0_f26c),
        ("Airbrush 30 short x1", 0xeb56_0745_1dd3_f60d),
        ("Airbrush 30 short x2", 0x2eb6_d9e2_471c_8b0e),
        ("Airbrush 30 arc x1", 0xa5d4_8fe3_6b44_35cb),
        ("Airbrush 30 arc x2", 0x4b26_2031_1c8c_fa01),
        ("Airbrush 30 circle x1", 0x69a1_b957_45c7_17cc),
        ("Airbrush 30 circle x2", 0xfbf1_7999_0538_3c3b),
        ("Pencil 3 untapered wave x1", 0xe187_aad3_a57b_c27a),
        ("Pencil 3 untapered short x1", 0xb9a3_a81c_0da8_8efc),
    ];
    for pencil in [Engine::V3, Engine::V4] {
        check(&renders(pencil), &WANT, pencil);
    }
}

/// `got` against the recorded `want`, with the pencil's strokes drawn with engine `pencil`.
fn check(got: &[(String, u64)], want: &[(&str, u64)], pencil: Engine) {
    let all = got.iter().fold(String::new(), |mut out, (name, hash)| {
        use std::fmt::Write as _;
        let h = format!("{hash:016x}");
        let _ = writeln!(
            out,
            "        (\"{name}\", 0x{}_{}_{}_{}),",
            &h[0..4],
            &h[4..8],
            &h[8..12],
            &h[12..16]
        );
        out
    });
    assert_eq!(got.len(), want.len(), "\n{all}");
    for ((name, hash), (want_name, want)) in got.iter().zip(want) {
        assert_eq!(name, want_name);
        assert_eq!(
            hash,
            want,
            "{name} renders differently with the pencil's engine {}: 0x{hash:016x}\n{all}",
            pencil.number()
        );
    }
}
