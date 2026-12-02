//! The server draws exactly what the app's editor draws from the same pen input, and the same
//! calls always give the same picture.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::needless_pass_by_value,
    clippy::cast_precision_loss,
    missing_docs
)]

use std::time::{Duration, Instant};

use gitaverse_imagination_mcp::Server;
use gitaverse_imagination_mcp::pen::{self, PenPoint, TimedSample};
use gitaverse_imagination_mcp::svg;
use gitaverse_ui_imagination::editor::{BrushSettings, Editor, Tool};
use gitaverse_ui_imagination::feel::PressureCurve;
use gitaverse_ui_imagination::model::{BrushKind, Drawing, Notebook, Rgb8, TaperLength};
use gitaverse_ui_imagination::pressure::PenSample;
use gitaverse_ui_imagination::storage::{Library, MemoryImaginationFs};
use gitaverse_ui_imagination::transform::ViewTransform;
use gitaverse_ui_imagination::viewport::{FrameStyle, Viewport};
use gitaverse_ui_imagination::{DrawingRef, export, preview};
use serde_json::{Value, json};

fn call(server: &mut Server, name: &str, args: Value) -> Value {
    let reply = server
        .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}))
        .unwrap();
    let result = reply["result"].clone();
    assert_eq!(result["isError"], false, "{name}: {result}");
    result
}

/// The same input straight into the app's editor, set up as the canvas view would be at
/// 100 % zoom (no server code involved).
fn direct_editor(w: u32, h: u32) -> Editor {
    let mut d = Drawing::new(w, h);
    d.background = Rgb8::WHITE;
    let mut e = Editor::new(Notebook::from_drawing(d), (w as f32, h as f32));
    e.view = ViewTransform {
        zoom: 1.0,
        rotation: 0.0,
        pan: (0.0, 0.0),
        canvas: (w as f32, h as f32),
        view: (w as f32, h as f32),
    };
    e
}

fn feed(e: &mut Editor, samples: &[TimedSample]) {
    let t0 = Instant::now();
    let at = |ms: f64| t0 + Duration::from_secs_f64(ms / 1000.0);
    let pen = |s: &TimedSample| PenSample {
        pressure: s.pressure,
        tilt: s.tilt,
    };
    e.begin_stroke(
        (samples[0].x, samples[0].y),
        pen(&samples[0]),
        at(samples[0].t_ms),
    )
    .unwrap();
    for s in &samples[1..] {
        e.extend_stroke((s.x, s.y), pen(s), at(s.t_ms));
    }
    e.end_stroke();
}

/// A hand-made pen trace: a loop with varying pressure and tilt, 200 Hz.
fn trace() -> Vec<TimedSample> {
    (0..240)
        .map(|i| {
            let t = i as f32 / 239.0;
            let a = t * std::f32::consts::TAU * 1.3;
            TimedSample {
                x: 300.0 + 180.0 * t + 70.0 * a.cos(),
                y: 220.0 + 60.0 * a.sin() + 20.0 * (a * 3.0).sin(),
                pressure: 0.15 + 0.7 * (t * std::f32::consts::PI).sin(),
                t_ms: f64::from(i) * 5.0 + if i % 7 == 0 { 1.5 } else { 0.0 },
                tilt: Some((0.2 * a.cos(), -0.3 + 0.1 * a.sin())),
            }
        })
        .collect()
}

fn points_json(samples: &[TimedSample]) -> Value {
    json!(
        samples
            .iter()
            .map(|s| {
                let (tx, ty) = s.tilt.unwrap_or((0.0, 0.0));
                json!([s.x, s.y, s.pressure, s.t_ms, tx, ty])
            })
            .collect::<Vec<_>>()
    )
}

#[test]
fn a_stroke_through_the_server_equals_the_same_input_through_the_editor() {
    for brush in BrushKind::ALL {
        let samples = trace();
        let mut server = Server::new(std::env::temp_dir());
        call(
            &mut server,
            "new_canvas",
            json!({"width": 800, "height": 500}),
        );
        // The eraser needs paint to remove: a marker stroke first, on both sides.
        let base: Vec<TimedSample> = (0..100)
            .map(|i| TimedSample {
                x: 200.0 + 4.0 * i as f32,
                y: 230.0,
                pressure: 0.8,
                t_ms: f64::from(i) * 5.0,
                tilt: None,
            })
            .collect();
        call(
            &mut server,
            "stroke",
            json!({"points": points_json(&base).as_array().unwrap().iter().map(|p| json!([p[0], p[1], p[2], p[3]])).collect::<Vec<_>>(), "brush": {"brush": "marker", "size": 60}}),
        );
        call(
            &mut server,
            "stroke",
            json!({"points": points_json(&samples), "brush": {"brush": brush.as_str(), "colour": "#3366cc"}}),
        );

        let mut e = direct_editor(800, 500);
        e.set_tool(Tool::Brush(BrushKind::Marker));
        e.set_size(60.0);
        feed(&mut e, &base);
        // The server's per-stroke brush lasts one stroke.
        e.set_brush_presets(BrushSettings::defaults());
        e.set_tool(Tool::Brush(brush));
        e.set_rgb(Rgb8::new(0x33, 0x66, 0xcc));
        feed(&mut e, &samples);

        let served = server.drawer().session.editor().unwrap();
        assert_eq!(
            served.drawing().layers[0].strokes,
            e.drawing().layers[0].strokes,
            "{brush:?}: the stored strokes differ"
        );
        let a = export::render_flat(served.drawing(), 1.0, true).unwrap();
        let b = export::render_flat(e.drawing(), 1.0, true).unwrap();
        assert!(a.data() == b.data(), "{brush:?}: the pixels differ");
    }
}

#[test]
fn an_untimed_path_is_the_paced_samples_through_the_editor() {
    let d = "M 100 300 C 200 100 400 500 500 300 S 700 100 700 300";
    let mut server = Server::new(std::env::temp_dir());
    call(
        &mut server,
        "new_canvas",
        json!({"width": 800, "height": 600}),
    );
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": d, "pressure": [0.2, 0.9], "brush": {"brush": "pencil"}}),
    );

    let sub = &svg::parse(d).unwrap()[0];
    let pts: Vec<PenPoint> = sub
        .points
        .iter()
        .map(|p| PenPoint::new(p.0, p.1, 0.6))
        .collect();
    let mut samples = pen::pace(&pts, pen::DEFAULT_SPEED).unwrap();
    pen::set_pressure_along(&mut samples, |t| 0.2 + 0.7 * t);
    let mut e = direct_editor(800, 600);
    e.set_tool(Tool::Brush(BrushKind::Pencil));
    feed(&mut e, &samples);

    let served = server.drawer().session.editor().unwrap();
    assert_eq!(
        served.drawing().layers[0].strokes,
        e.drawing().layers[0].strokes
    );
}

#[test]
fn the_same_calls_give_the_same_png() {
    let dir = tempfile::tempdir().unwrap();
    let run = |sub: &str| {
        let mut server = Server::new(dir.path().join(sub));
        call(
            &mut server,
            "new_canvas",
            json!({"width": 600, "height": 400}),
        );
        call(
            &mut server,
            "strokes",
            json!({"strokes": [
                {"svg_path": "M 50 200 Q 300 0 550 200", "pressure": [[0, 0.1], [0.5, 0.9], [1, 0.1]], "brush": {"brush": "ink"}},
                {"points": [[60, 300, 0.4], [300, 360, 0.7], [540, 300, 0.4]], "brush": {"brush": "airbrush", "colour": "#cc4422"}},
                {"svg_path": "M 300 200 m -60 0 a 60 60 0 1 0 120 0 a 60 60 0 1 0 -120 0", "brush": {"brush": "marker", "colour": "#2288aa"}}
            ]}),
        );
        call(&mut server, "add_layer", json!({"name": "Top"}));
        call(
            &mut server,
            "stroke",
            json!({"points": [[100, 100, 0.5], [500, 120, 0.5]], "brush": {"brush": "pencil"}}),
        );
        let full = call(&mut server, "render", json!({"retina": true}));
        let zoomed = call(
            &mut server,
            "render",
            json!({"zoom": 3, "region": [250, 150, 100, 100]}),
        );
        let path = |r: &Value| -> std::path::PathBuf {
            let info: Value =
                serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
            info["path"].as_str().unwrap().into()
        };
        (
            full["content"][1]["data"].as_str().unwrap().to_owned(),
            std::fs::read(path(&full)).unwrap(),
            std::fs::read(path(&zoomed)).unwrap(),
        )
    };
    let a = run("a");
    let b = run("b");
    assert!(a.0 == b.0, "the returned images differ");
    assert!(a.1 == b.1, "the full-size renders differ");
    assert!(a.2 == b.2, "the zoomed renders differ");
}

#[test]
fn the_render_is_the_app_viewport_frame() {
    let mut server = Server::new(std::env::temp_dir());
    call(
        &mut server,
        "new_canvas",
        json!({"width": 300, "height": 200}),
    );
    call(
        &mut server,
        "stroke",
        json!({"points": points_json(&trace()).as_array().unwrap().iter().map(|p| json!([p[0].as_f64().unwrap() - 250.0, p[1].as_f64().unwrap() - 120.0, p[2], p[3]])).collect::<Vec<_>>()}),
    );
    let r = call(
        &mut server,
        "render",
        json!({"zoom": 2, "retina": true, "region": [50, 50, 100, 80]}),
    );
    let info: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(info["width"], 400);
    assert_eq!(info["height"], 320);
    assert_eq!(info["detail_view"], true);
    let png = std::fs::read(info["path"].as_str().unwrap()).unwrap();

    // The same frame straight from the app's viewport.
    let mut e = gitaverse_imagination_mcp::session::editor_for(
        server.drawer().session.editor().unwrap().notebook().clone(),
    );
    let (frame, detail) =
        gitaverse_imagination_mcp::session::frame(&mut e, 2.0, 2.0, [50.0, 50.0, 100.0, 80.0])
            .unwrap();
    assert!(detail);
    let view = ViewTransform {
        zoom: 2.0,
        rotation: 0.0,
        pan: ((150.0 - 100.0) * 2.0, (100.0 - 90.0) * 2.0),
        canvas: (300.0, 200.0),
        view: (200.0, 160.0),
    };
    e.ensure_cache();
    let mut vp = Viewport::default();
    let style = FrameStyle {
        workspace: Rgb8::new(20, 20, 28),
        outline: [255, 255, 255, 40],
        ruler: [140, 120, 255, 255],
    };
    let direct = vp
        .render(
            e.cache(),
            e.drawing(),
            e.active(),
            &view,
            2.0,
            (400, 320),
            style,
            false,
        )
        .unwrap()
        .clone();
    assert!(
        frame.data() == direct.data(),
        "the frame differs from the viewport's"
    );
    let encoded = gitaverse_imagination_mcp::png::encode_frame(&direct).unwrap();
    assert!(encoded.full == png, "the saved PNG differs");
}

#[test]
fn a_saved_drawing_loads_in_imagination() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::new(dir.path().join("out"));
    call(
        &mut server,
        "new_canvas",
        json!({"width": 500, "height": 400, "background": "#fff8e7"}),
    );
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": "M 50 50 L 450 350"}),
    );
    call(&mut server, "add_layer", json!({"name": "Colour"}));
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": "M 50 350 L 450 50", "brush": {"brush": "marker", "colour": "#ff8800"}}),
    );
    call(&mut server, "set_layer_opacity", json!({"opacity": 0.5}));
    call(
        &mut server,
        "save",
        json!({"folder": dir.path(), "name": "Cross", "idea": "Tests"}),
    );
    // Saving again replaces this session's drawing; another session gets a new name.
    call(
        &mut server,
        "save",
        json!({"folder": dir.path(), "name": "Cross", "idea": "Tests"}),
    );
    let mut other = Server::new(dir.path().join("out"));
    call(
        &mut other,
        "stroke_path",
        json!({"svg_path": "M 5 5 L 50 50"}),
    );
    call(
        &mut other,
        "save",
        json!({"folder": dir.path(), "name": "Cross", "idea": "Tests"}),
    );
    // That session asking for "Cross" again replaces its "Cross 2" (no "Cross 3").
    call(
        &mut other,
        "stroke_path",
        json!({"svg_path": "M 50 5 L 5 50"}),
    );
    call(
        &mut other,
        "save",
        json!({"folder": dir.path(), "name": "Cross", "idea": "Tests"}),
    );

    let ideas = dir.path().join(".imagination/Tests");
    assert!(ideas.join("idea.json").is_file());
    assert!(ideas.join("Cross/preview.png").is_file());
    assert!(ideas.join("Cross 2/drawing.json").is_file());
    assert!(!ideas.join("Cross 3").exists());

    // Read back through the app's storage, from a copy in memory.
    let fs = MemoryImaginationFs::default();
    let json = std::fs::read(ideas.join("Cross/drawing.json")).unwrap();
    let lib = Library::new("/repo", std::sync::Arc::new(fs.clone()));
    let reference = DrawingRef::in_idea("Tests", "Cross");
    futures_lite::future::block_on(lib.save(&reference, json, None)).unwrap();
    let nb = futures_lite::future::block_on(lib.load(&reference)).unwrap();
    let served = server.drawer().session.editor().unwrap();
    assert_eq!(&nb, served.notebook());
    // Its thumbnail is the app's: the first page, area-averaged as the editor saves it.
    let png = std::fs::read(ideas.join("Cross/preview.png")).unwrap();
    let first = preview::render_page(&nb.pages[0].drawing).unwrap();
    assert_eq!(png, preview::encode_png(&first).unwrap());
    let page = &nb.pages[0].drawing;
    assert_eq!(page.background, Rgb8::new(0xff, 0xf8, 0xe7));
    assert_eq!(page.layers.len(), 2);
    assert_eq!(page.layers[1].name, "Colour");
    assert!((page.layers[1].opacity - 0.5).abs() < 1e-6);
}

/// The JSON a tool answered with (its first content item's text).
fn answer(result: &Value) -> Value {
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn the_pressure_curve_tool_sets_the_editors_curve_for_the_session() {
    let samples = trace();
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::new(dir.path().join("out"));
    // Before any canvas: the linear curve, and setting the curve makes no canvas.
    let info = answer(&call(&mut server, "canvas_info", json!({})));
    assert_eq!(info["canvas"], Value::Null);
    assert_eq!(
        info["pressure_curve"],
        json!({"firmness": 0.5, "minimum": 0.0, "top": 1.0, "gamma": 1.0})
    );
    let set = answer(&call(
        &mut server,
        "set_pressure_curve",
        json!({"firmness": 0.813, "minimum": 0.05, "top": 0.6}),
    ));
    assert_eq!(set["canvas"], Value::Null);
    assert_eq!(
        set["pressure_curve"],
        json!({"firmness": 0.813, "minimum": 0.05, "top": 0.6, "gamma": 1.989})
    );
    assert!(server.drawer().session.editor().is_none());

    // A stroke through the server is the same input through the editor with that curve.
    call(
        &mut server,
        "new_canvas",
        json!({"width": 800, "height": 500}),
    );
    call(
        &mut server,
        "stroke",
        json!({"points": points_json(&samples), "brush": {"brush": "ink"}}),
    );
    let curve = PressureCurve::new(0.813, 0.05).with_top(0.6);
    let direct = |curve: PressureCurve| {
        let mut e = direct_editor(800, 500);
        e.set_pressure_curve(curve);
        e.set_tool(Tool::Brush(BrushKind::Ink));
        feed(&mut e, &samples);
        e
    };
    let e = direct(curve);
    let served = server.drawer().session.editor().unwrap();
    assert_eq!(served.pressure_curve(), curve);
    assert_eq!(
        served.drawing().layers[0].strokes,
        e.drawing().layers[0].strokes
    );
    let a = export::render_flat(served.drawing(), 1.0, true).unwrap();
    let b = export::render_flat(e.drawing(), 1.0, true).unwrap();
    assert!(a.data() == b.data(), "the pixels differ");
    // The curve is in what is stored: the trace presses from 0.15 to 0.85, and with a top of
    // 0.6 its firm half is stored as full pressure, where the linear curve stores it as given
    // (the same points at the same places).
    let stored = &served.drawing().layers[0].strokes[0].points;
    let linear = direct(PressureCurve::default());
    let plain = &linear.drawing().layers[0].strokes[0].points;
    assert_eq!(stored.len(), plain.len());
    assert!(
        stored
            .iter()
            .zip(plain)
            .all(|(a, b)| (a.x, a.y) == (b.x, b.y))
    );
    assert!(stored.iter().any(|p| p.pressure >= 1.0));
    assert!(stored.iter().all(|p| p.pressure >= 0.05));
    assert!(plain.iter().all(|p| p.pressure < 0.86));

    // The curve is the session's: it lasts over a new canvas and over an opened drawing, and
    // fields left out keep their value.
    call(
        &mut server,
        "save",
        json!({"folder": dir.path(), "name": "Curved"}),
    );
    call(
        &mut server,
        "new_canvas",
        json!({"width": 300, "height": 200}),
    );
    assert_eq!(
        server.drawer().session.editor().unwrap().pressure_curve(),
        curve
    );
    let opened = answer(&call(
        &mut server,
        "open",
        json!({"folder": dir.path(), "name": "Curved"}),
    ));
    assert_eq!(opened["pressure_curve"], set["pressure_curve"]);
    assert_eq!(
        server.drawer().session.editor().unwrap().pressure_curve(),
        curve
    );
    let whole = answer(&call(&mut server, "set_pressure_curve", json!({"top": 1})));
    assert_eq!(
        whole["pressure_curve"],
        json!({"firmness": 0.813, "minimum": 0.05, "top": 1.0, "gamma": 1.989})
    );
    // The strokes drawn before keep their stored pressures.
    assert_eq!(
        &server.drawer().session.editor().unwrap().drawing().layers[0].strokes,
        &e.drawing().layers[0].strokes
    );
    // `reset` is the linear curve, before the other fields.
    let reset = answer(&call(
        &mut server,
        "set_pressure_curve",
        json!({"reset": true, "minimum": 0.2}),
    ));
    assert_eq!(
        reset["pressure_curve"],
        json!({"firmness": 0.5, "minimum": 0.2, "top": 1.0, "gamma": 1.0})
    );
    assert_eq!(
        server.drawer().session.editor().unwrap().pressure_curve(),
        PressureCurve::new(0.5, 0.2)
    );
    assert_eq!(
        answer(&call(&mut server, "canvas_info", json!({})))["pressure_curve"],
        reset["pressure_curve"]
    );

    // A value out of range is a tool error that names its field, and changes nothing.
    for (bad, name) in [
        (json!({"top": 0.1}), "top"),
        (json!({"firmness": 2}), "firmness"),
        (json!({"minimum": 0.95, "firmness": 0.1}), "minimum"),
    ] {
        let reply = server
            .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "set_pressure_curve", "arguments": bad}}))
            .unwrap();
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let why = reply["result"]["content"][0]["text"].as_str().unwrap();
        assert!(why.contains(name), "{why}");
    }
    assert_eq!(
        server.drawer().session.pressure_curve(),
        PressureCurve::new(0.5, 0.2)
    );
}

#[test]
fn classic_smoothing_is_a_brush_setting_as_in_the_app() {
    // A slow, shaky line with a pressure that shivers: what the averaging stabilizer is for.
    let samples: Vec<TimedSample> = (0..260)
        .map(|i| {
            let x = 120.0 + 1.5 * i as f32;
            TimedSample {
                x,
                y: 240.0 + 0.5 * (x * 0.9).sin() + 0.4 * (x * 0.53).sin(),
                pressure: 0.6 + if i % 2 == 0 { 0.03 } else { -0.03 },
                t_ms: f64::from(i) * 5.0,
                tilt: Some((0.25, -0.125)),
            }
        })
        .collect();
    let mut server = Server::new(std::env::temp_dir());
    call(
        &mut server,
        "new_canvas",
        json!({"width": 800, "height": 500}),
    );
    // Off by default for every brush, and reported with the brush.
    let info = answer(&call(&mut server, "canvas_info", json!({})));
    assert_eq!(info["brush"]["classic_smoothing"], false);
    assert_eq!(info["brush"]["smoothing"], 0.2);
    // The averaging stabilizer: the same input through the editor at its defaults.
    call(
        &mut server,
        "stroke",
        json!({"points": points_json(&samples), "brush": {"brush": "ink", "smoothing": 0.6}}),
    );
    // Classic smoothing, set for the ink pen: reported, and kept for the strokes that follow.
    let set = answer(&call(
        &mut server,
        "set_brush",
        json!({"brush": "ink", "smoothing": 0.6, "classic_smoothing": true}),
    ));
    assert_eq!(set["brush"]["classic_smoothing"], true);
    call(
        &mut server,
        "stroke",
        json!({"points": points_json(&samples)}),
    );
    let info = answer(&call(&mut server, "canvas_info", json!({})));
    assert_eq!(info["brush"]["classic_smoothing"], true);
    // It is the ink pen's alone, and `reset` turns it off with the brush's other defaults.
    let pencil = answer(&call(&mut server, "set_brush", json!({"brush": "pencil"})));
    assert_eq!(pencil["brush"]["classic_smoothing"], false);
    let reset = answer(&call(
        &mut server,
        "set_brush",
        json!({"brush": "ink", "reset": true}),
    ));
    assert_eq!(reset["brush"]["classic_smoothing"], false);
    assert_eq!(reset["brush"]["smoothing"], 0.2);

    let direct = |classic: bool| {
        let mut e = direct_editor(800, 500);
        e.set_tool(Tool::Brush(BrushKind::Ink));
        e.set_smoothing(0.6);
        e.set_classic_smoothing(classic);
        feed(&mut e, &samples);
        e.drawing().layers[0].strokes[0].clone()
    };
    let served = server.drawer().session.editor().unwrap();
    let strokes = &served.drawing().layers[0].strokes;
    assert_eq!(strokes.len(), 2);
    assert_eq!(strokes[0], direct(false));
    assert_eq!(strokes[1], direct(true));
    // The two stabilizers store different strokes of the same input: the averaging one evens
    // out the pressure's shiver, classic smoothing stores the pressures as they came.
    let rough = |points: &[gitaverse_ui_imagination::StrokePoint]| {
        points
            .windows(3)
            .map(|w| (w[1].pressure - f32::midpoint(w[0].pressure, w[2].pressure)).abs())
            .sum::<f32>()
            / points.len() as f32
    };
    assert!(
        rough(&strokes[1].points) > 0.02,
        "{}",
        rough(&strokes[1].points)
    );
    assert!(
        rough(&strokes[0].points) < 0.005,
        "{}",
        rough(&strokes[0].points)
    );

    // Anything but true or false is a tool error that names the field and changes nothing.
    let reply = server
        .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "set_brush", "arguments": {"classic_smoothing": "yes"}}}))
        .unwrap();
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    let why = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(why.contains("classic_smoothing"), "{why}");
    assert_eq!(
        answer(&call(&mut server, "canvas_info", json!({})))["brush"]["classic_smoothing"],
        false
    );
}

#[test]
fn the_taper_length_is_a_brush_setting_as_in_the_app() {
    let samples: Vec<TimedSample> = (0..160)
        .map(|i| TimedSample {
            x: 60.0 + 3.0 * i as f32,
            y: 200.0 + 40.0 * (i as f32 * 0.05).sin(),
            pressure: 0.7,
            t_ms: f64::from(i) * 5.0,
            tilt: Some((0.0, 0.0)),
        })
        .collect();
    let mut server = Server::new(std::env::temp_dir());
    call(
        &mut server,
        "new_canvas",
        json!({"width": 800, "height": 400}),
    );
    // Reported with the brush: 2.5 sizes by default, for every brush.
    let info = answer(&call(&mut server, "canvas_info", json!({})));
    assert_eq!(info["brush"]["taper"], true);
    assert_eq!(info["brush"]["taper_length"], 2.5);
    // Set for the ink pen: reported, kept for the strokes that follow, and each brush's own.
    let set = answer(&call(
        &mut server,
        "set_brush",
        json!({"brush": "ink", "taper_length": 6}),
    ));
    assert_eq!(set["brush"]["taper_length"], 6.0);
    call(
        &mut server,
        "stroke",
        json!({"points": points_json(&samples)}),
    );
    // A stroke's own brush takes it too, for that stroke only; between two steps it is the
    // nearest one.
    call(
        &mut server,
        "stroke",
        json!({"points": points_json(&samples), "brush": {"brush": "ink", "taper_length": 3.3}}),
    );
    let info = answer(&call(&mut server, "canvas_info", json!({})));
    assert_eq!(info["brush"]["taper_length"], 6.0);
    let marker = answer(&call(&mut server, "set_brush", json!({"brush": "marker"})));
    assert_eq!(marker["brush"]["taper_length"], 2.5);
    // `reset` restores the brush's defaults, the length with them.
    let reset = answer(&call(
        &mut server,
        "set_brush",
        json!({"brush": "ink", "reset": true}),
    ));
    assert_eq!(reset["brush"]["taper_length"], 2.5);
    call(
        &mut server,
        "stroke",
        json!({"points": points_json(&samples)}),
    );

    // The strokes are what the app's editor stores for the same input and lengths.
    let direct = |sizes: f32| {
        let mut e = direct_editor(800, 400);
        e.set_tool(Tool::Brush(BrushKind::Ink));
        e.set_taper_length(TaperLength::from_sizes(sizes).unwrap());
        feed(&mut e, &samples);
        e.drawing().layers[0].strokes[0].clone()
    };
    let served = server.drawer().session.editor().unwrap();
    let strokes = &served.drawing().layers[0].strokes;
    assert_eq!(strokes.len(), 3);
    assert_eq!(strokes[0], direct(6.0));
    assert_eq!(strokes[1], direct(3.5));
    assert_eq!(strokes[2], direct(2.5));
    let lengths: Vec<f32> = strokes
        .iter()
        .map(|s| s.dynamics().taper_length.sizes())
        .collect();
    assert_eq!(lengths, [6.0, 3.5, 2.5]);
    // The default length is not written to the drawing, the others are.
    let json = gitaverse_ui_imagination::format::to_json(served.notebook());
    assert_eq!(json.matches("\"taper_length\"").count(), 2);

    // Out of range or not a number is a tool error that names the field and changes nothing.
    for bad in [json!(0.5), json!(9), json!("long")] {
        let reply = server
            .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "set_brush", "arguments": {"taper_length": bad}}}))
            .unwrap();
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let why = reply["result"]["content"][0]["text"].as_str().unwrap();
        assert!(why.contains("taper_length"), "{why}");
    }
    assert_eq!(
        answer(&call(&mut server, "canvas_info", json!({})))["brush"]["taper_length"],
        2.5
    );
}

#[test]
fn undo_clear_and_layers() {
    let mut server = Server::new(std::env::temp_dir());
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": "M 10 10 L 100 100"}),
    );
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": "M 10 100 L 100 10"}),
    );
    let strokes = |s: &Server| {
        s.drawer()
            .session
            .editor()
            .unwrap()
            .drawing()
            .stroke_count()
    };
    assert_eq!(strokes(&server), 2);
    call(&mut server, "undo", json!({}));
    assert_eq!(strokes(&server), 1);
    call(&mut server, "redo", json!({}));
    assert_eq!(strokes(&server), 2);
    call(&mut server, "add_layer", json!({}));
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": "M 50 10 L 50 100"}),
    );
    call(&mut server, "clear", json!({"layer_only": true}));
    assert_eq!(strokes(&server), 2);
    call(&mut server, "select_layer", json!({"index": 0}));
    assert_eq!(server.drawer().session.editor().unwrap().active(), 0);
    call(&mut server, "clear", json!({}));
    assert_eq!(strokes(&server), 0);
    assert_eq!(
        server
            .drawer()
            .session
            .editor()
            .unwrap()
            .drawing()
            .layers
            .len(),
        1
    );
    call(&mut server, "undo", json!({}));
    assert_eq!(strokes(&server), 2);
    // The default canvas.
    let d = server.drawer().session.editor().unwrap().drawing();
    assert_eq!((d.width, d.height), (1600, 1200));
}

/// A tool call that must fail; returns its message.
fn call_err(server: &mut Server, name: &str, args: Value) -> String {
    let reply = server
        .handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}))
        .unwrap();
    assert_eq!(reply["result"]["isError"], true, "{name}: {reply}");
    reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn text_json(result: &Value) -> Value {
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[test]
fn layers_can_be_renamed_hidden_moved_selected_by_name_and_deleted() {
    let mut server = Server::new(std::env::temp_dir());
    let layers = |s: &Server| {
        s.drawer()
            .session
            .editor()
            .unwrap()
            .drawing()
            .layers
            .iter()
            .map(|l| (l.name.clone(), l.visible))
            .collect::<Vec<_>>()
    };
    call(&mut server, "set_layer", json!({"name": "Sketch"}));
    call(&mut server, "add_layer", json!({"name": "Ink"}));
    call(&mut server, "add_layer", json!({"name": "Colour"}));
    call(
        &mut server,
        "set_layer",
        json!({"layer": "Colour", "move_to": 0, "visible": false}),
    );
    assert_eq!(
        layers(&server),
        vec![
            ("Colour".to_owned(), false),
            ("Sketch".to_owned(), true),
            ("Ink".to_owned(), true)
        ]
    );
    // A hidden layer cannot be drawn on, and says so.
    call(&mut server, "select_layer", json!({"name": "Colour"}));
    assert!(
        call_err(
            &mut server,
            "stroke_path",
            json!({"svg_path": "M 0 0 L 9 9"})
        )
        .contains("hidden")
    );
    call(&mut server, "set_layer", json!({"visible": true}));
    call(&mut server, "delete_layer", json!({"name": "Sketch"}));
    assert_eq!(layers(&server).len(), 2);
    assert!(call_err(&mut server, "select_layer", json!({"name": "Sketch"})).contains("no layer"));
    call(&mut server, "delete_layer", json!({"index": 1}));
    assert!(call_err(&mut server, "delete_layer", json!({"index": 0})).contains("only layer"));
    // Each change is one undo step.
    call(&mut server, "undo", json!({"steps": 2}));
    assert_eq!(layers(&server).len(), 3);
    assert!(call_err(&mut server, "set_layer", json!({})).contains("at least one"));
}

#[test]
fn fill_paints_the_closed_area_on_the_active_layer() {
    let mut server = Server::new(std::env::temp_dir());
    call(
        &mut server,
        "new_canvas",
        json!({"width": 200, "height": 200}),
    );
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": "M 50 50 L 150 50 L 150 150 L 50 150 Z", "pressure": 0.9}),
    );
    call(&mut server, "add_layer", json!({"name": "Colour"}));
    call(&mut server, "set_layer", json!({"move_to": 0}));
    let r = call(
        &mut server,
        "fill",
        json!({"x": 100, "y": 100, "colour": "#ff0000"}),
    );
    assert_eq!(text_json(&r)["filled"], true);
    let e = server.drawer().session.editor().unwrap();
    assert_eq!(e.drawing().layers[0].strokes.len(), 1);
    // The colour applied to the fill only.
    assert_ne!(e.color().to_rgb(), Rgb8::new(255, 0, 0));
    // Inside is red, outside is still paper.
    let r = call(&mut server, "render", json!({"retina": false}));
    let bytes = std::fs::read(text_json(&r)["path"].as_str().unwrap()).unwrap();
    let img = image::load_from_memory(&bytes).unwrap().to_rgb8();
    assert_eq!(img.get_pixel(100, 100).0, [255, 0, 0]);
    assert_eq!(img.get_pixel(20, 20).0, [255, 255, 255]);
    let r = call(&mut server, "fill", json!({"x": 500, "y": 5}));
    assert_eq!(text_json(&r)["filled"], false);
}

#[test]
fn a_saved_drawing_opens_again_and_saves_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::new(dir.path().join("out"));
    call(
        &mut server,
        "stroke_path",
        json!({"svg_path": "M 10 10 L 300 200"}),
    );
    call(
        &mut server,
        "save",
        json!({"folder": dir.path(), "name": "Again"}),
    );
    let saved = server.drawer().session.editor().unwrap().notebook().clone();

    let mut later = Server::new(dir.path().join("out"));
    call(
        &mut later,
        "open",
        json!({"folder": dir.path(), "name": "Again"}),
    );
    assert_eq!(later.drawer().session.editor().unwrap().notebook(), &saved);
    call(
        &mut later,
        "stroke_path",
        json!({"svg_path": "M 10 200 L 300 10"}),
    );
    call(
        &mut later,
        "save",
        json!({"folder": dir.path(), "name": "Again"}),
    );
    assert!(!dir.path().join(".imagination/Again 2").exists());
    let mut check = Server::new(dir.path().join("out"));
    call(
        &mut check,
        "open",
        json!({"folder": dir.path(), "name": "Again"}),
    );
    assert_eq!(
        check
            .drawer()
            .session
            .editor()
            .unwrap()
            .drawing()
            .stroke_count(),
        2
    );
    assert!(
        call_err(
            &mut check,
            "open",
            json!({"folder": dir.path(), "name": "Missing"})
        )
        .contains("Missing")
    );
}

#[test]
fn render_returns_an_image_up_to_max_side() {
    let mut server = Server::new(std::env::temp_dir());
    call(
        &mut server,
        "new_canvas",
        json!({"width": 1000, "height": 500}),
    );
    let r = call(&mut server, "render", json!({}));
    let info = text_json(&r);
    assert_eq!(
        (info["width"].clone(), info["returned_width"].clone()),
        (json!(2000), json!(1024))
    );
    let r = call(&mut server, "render", json!({"max_side": 2000}));
    assert_eq!(text_json(&r)["returned_width"], 2000);
    call_err(&mut server, "render", json!({"max_side": 10}));
}
