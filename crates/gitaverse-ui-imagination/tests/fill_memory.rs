//! Peak memory of a paint-bucket fill of a whole 2560 × 1600 canvas through the editor: the
//! layer cache's buffers plus the fill's two bit masks, measured as the growth of the process's
//! peak resident set (`VmHWM`, Linux only), and its time.
//!
//! Alone in its own test binary so no other test shares the process.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::cast_precision_loss
)]

use std::time::Instant;

use gitaverse_ui_imagination::editor::{Editor, Tool};
use gitaverse_ui_imagination::model::{Notebook, Rgb8};

fn status_kib(field: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find(|l| l.starts_with(field))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[test]
fn a_whole_canvas_fill_stays_within_its_memory_and_time_bounds() {
    let mut editor = Editor::new(Notebook::new(2560, 1600), (1600.0, 1000.0));
    editor.ensure_cache();
    let cache = editor.cache().memory_bytes();
    let before = status_kib("VmHWM:");
    editor.set_tool(Tool::Fill);
    editor.set_rgb(Rgb8::new(40, 90, 200));
    let started = Instant::now();
    assert_eq!(editor.fill_at((1280.0, 800.0)), Ok(true));
    let took = started.elapsed();
    let after = status_kib("VmHWM:");
    let fill = editor.drawing().layers[0].strokes[0].fill.clone().unwrap();
    assert_eq!(fill.runs, [0, 4_096_000]);
    eprintln!(
        "imagination fill: 2560×1600 in {took:?}; cache {:.1} MiB; peak RSS {before:?} → {after:?} KiB",
        cache as f64 / 1_048_576.0
    );
    // An unoptimized build on a loaded machine; an optimized one takes milliseconds.
    assert!(took.as_secs_f32() < 30.0, "took {took:?}");
    if let (Some(before), Some(after)) = (before, after) {
        // The first fill writes every pixel of the active layer's buffer (16,000 KiB, made
        // resident now); the fill's own working set is two bit masks of 500 KiB and its stack.
        let layer_kib = 2560 * 1600 * 4 / 1024;
        let growth = after - before;
        assert!(
            growth < layer_kib + 8 * 1024,
            "the fill grew the peak by {growth} KiB"
        );
    }
}
