# Real strokes

A sheet of strokes drawn by hand, recorded once, for the stroke scorecard (`examples/stroke_score.rs` and `tests/stroke_quality.rs`; see "Stroke scorecard" in the [crate README](../../../README.md#stroke-scorecard)).

- **`drawing.json`**: 65 strokes (33 pencil, 32 ink pen) with 6,631 points on one 1180 × 900 page, as Imagination saves a drawing (one stroke per line). They were recorded on 2026-11-30 with a Wacom One 14 and the engine-3 build, at the default smoothing of 20 and the linear pressure curve, each brush at its default size.
- **`groups.json`**: the group of each stroke, in the drawing's order.

  | Group | Strokes | What |
  |---|---|---|
  | `sketch` | 0 to 25 | a pencil sketch, as drawn and moved as a whole (2,740 points) |
  | `lines` | 26 to 28 | three ink line samples, as drawn and moved as a whole: a squiggle (26), a slow outline (27) and a light arc (28) (1,049 points). The scorecard measures their turning and tremor |
  | `letters` | 29 to 64 | handwriting, 29 strokes in ink and 7 in pencil (2,842 points). Each stroke was turned by quarter turns or mirrored, and the strokes were scattered, so no word can be read while each stroke's pen dynamics stay exact |

- **`reference-metrics.json`**: the scorecard's measures on these points, from an independent Python (numpy) implementation; the `note` of each block defines its measure. `tests/stroke_quality.rs` holds the Rust measures to these values. They describe the recorded points, not the engine, so they change only when the sheet does, and then they are computed again by code that shares nothing with `tests/support/scorecard`. The `hooks` block is the hook rule the editor cuts hooks by (`hooks`), as its Python reference gives it on these points: 65 strokes judged, 20 with a hook at the start, 8 at the end (at 5 ms a point, its 50 ms are 10 points).
- **`steady-reference.json`** and **`steady.py`**: the averaging stabilizer's rule as the prototype it was written and tuned as on this sheet (Python with numpy; it needs nothing else), and that prototype's output for every stroke of `drawing.json`, its stored points taken as the raw points, at the lengths of the default smoothing (`params`) and 100 %: `[x, y, pressure]` for each point, rounded to the stored precision, with what the prototype measured of its own output (`summary`). `tests/stroke_quality.rs` holds the Rust rule (`steady::steady`) to it at every point. It changes only when the rule does, and then with the prototype.
- **`classic-smoothing-000.json`**, **`-020`**, **`-060`** and **`-100`**: what the engine stored when the sheet was drawn again as pen input (a sample every 5 ms, 100 %, each stroke's own brush) at a smoothing of 0, 20, 60 and 100, before the averaging stabilizer existed (its `note` names the commit). A brush's "Classic smoothing" is that engine: `tests/stroke_quality.rs` holds it to these positions, pressures and tilts exactly, and judges the default stabilizer against it at 60 and 100. The files were written through the MCP server, which gives a point without tilt a tilt of 0: strokes 24 and 25, which have none, are stored without tilt and read as 0 against these files.

What the sheet is not: these are stored points, what the editor kept after the jitter filter and the minimum point distance. They carry no timestamps and not the pen's raw noise, and 98.7 % of their pressures are multiples of 1/255 (the pen's pressure reached the app in 256 steps when they were recorded). Strokes 24 and 25 have no tilt. Only the pencil and the ink pen were used.
