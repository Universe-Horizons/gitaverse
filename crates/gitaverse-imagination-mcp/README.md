# gitaverse-imagination-mcp

An MCP server that lets an AI agent (Claude Code, or any other MCP client) draw in Gitaverse's
Imagination tab. The agent sends pen strokes, looks at the result as a picture, and saves the
drawing into a repository's `.imagination/` folder, where it opens in the app like any drawing
made by hand.

It draws through the app's own code. Each stroke goes through Imagination's editor exactly as a
pen stroke in the canvas does: the pressure curve, the stabilizer, the minimum point distance,
the taper and each brush's pressure settings. Pictures come from the app's canvas viewport,
including the sharp screen-resolution view used when zoomed in. So a drawing made here looks the
same as the same pen input in the app. The tests check this (see "Tests").

The server needs no window and no display. It speaks MCP (JSON-RPC 2.0) on stdin and stdout,
one message per line, protocol version `2025-06-18` (it also accepts `2025-03-26`, `2024-11-05`
and `2024-10-07`). Logs go to stderr.

## Build

```text
cargo build --release -p gitaverse-imagination-mcp
```

The binary is `target/release/gitaverse-imagination-mcp`. A debug build also works and is fast
enough for drawings of the default size.

## Use it from Claude Code

Register the server once (use the absolute path of the binary):

```text
claude mcp add gitaverse-imagination -- /path/to/git-averse/target/release/gitaverse-imagination-mcp
```

Add `--scope project` to share it with everyone working in a repository; Claude Code then writes
a `.mcp.json` like this one at the repository root (this repository does not commit one):

```json
{
  "mcpServers": {
    "gitaverse-imagination": {
      "command": "/path/to/git-averse/target/release/gitaverse-imagination-mcp",
      "args": ["--out", "/tmp/gitaverse-renders"]
    }
  }
}
```

Then ask Claude to draw, for example: "Use the gitaverse-imagination tools to draw a small house
with a tree, look at it, fix what looks wrong, and save it into this repository as House".
Check that the server is connected with `/mcp` in Claude Code.

Options of the binary:

| Option | What |
|---|---|
| `--out <folder>` | Where renders without a `path` are saved. Default: `$GITAVERSE_IMAGINATION_MCP_OUT`, else `<temp>/gitaverse-imagination-mcp` |
| `--help`, `--version` | Usage and version |

## Tools

Coordinates are canvas pixels: x to the right, y down, (0, 0) at the canvas's top-left corner.
Pressure is 0 to 1: a light touch is 0.1 to 0.3, normal writing 0.4 to 0.7, pressing hard 0.8 to
1. Drawing tools create a 1600 × 1200 white canvas when none exists.

| Tool | Arguments | What it does |
|---|---|---|
| `new_canvas` | `width?`, `height?` (16 to 8192, default 1600 × 1200), `background?` (`#rrggbb`), `name?` | Starts a new drawing with one layer. Brush settings and the pressure curve carry over |
| `set_brush` | `brush?` (`pencil`, `ink`, `marker`, `airbrush`, `eraser`), `size?`, `colour?`, `opacity?`, `pressure_drives?` (`size`, `opacity`, `both`), `smoothing?`, `classic_smoothing?`, `taper?`, `taper_length?` (1 to 8 brush sizes), `tilt_shading?`, `reset?` | Chooses the brush and changes its settings. Omitted fields keep their value; every brush starts from the app's defaults (pencil 3 px, ink 6 px with taper, marker 24 px at 0.8, airbrush 80 px at 0.6, eraser 30 px; smoothing 0.2 with the averaging stabilizer). The pencil darkens where a stroke goes back over itself or crosses itself, as separate strokes over each other would (the app's engine 4), and the airbrush builds up; the other brushes do not darken within one stroke. `classic_smoothing` is the app's "Classic smoothing" chip, each brush's own (see "The stabilizer"). `taper_length` is the app's **Taper length** slider, each brush's own: how long the tapered ends are, in brush sizes, from 1 to 8 in steps of 0.5 (another number is rounded to the nearest step), 2.5 by default; it applies while `taper` is on, and each stroke records the length it was drawn with. `reset` restores the brush's defaults first |
| `set_pressure_curve` | `firmness?` (0 soft, 0.5 linear, 1 firm), `minimum?` (0 to 0.9), `top?` (0.3 to 1), `reset?` | Sets the pen pressure curve for the strokes that follow, as the app's Pen popover and its "Fit to my hand" do (see "Pressure curve"). Omitted fields keep their value; `reset` goes back to the linear curve first. The curve lasts for the session, over `new_canvas` and `open`; it needs no canvas and makes none |
| `stroke` | `points`, `brush?`, `speed_px_per_s?` | One pen-down to pen-up stroke. Each point is `[x, y, pressure, t_ms?, tilt_x?, tilt_y?]` (or an object with those names). `brush` applies to this stroke only, colour included |
| `strokes` | `strokes` (up to 500 items, each the arguments of `stroke` or `stroke_path`) | Several strokes in one call. Every item is checked before anything is drawn |
| `stroke_path` | `svg_path`, `pressure?`, `brush?`, `speed_px_per_s?` | Samples SVG path data (`M L H V C S Q T A Z`, absolute and relative) like a pen moving along it. Each subpath is one stroke. `pressure` is a number, `[start, end]` or `[[t, p], ...]` along each subpath (the same profile for every subpath: give lettering strokes their own items in `strokes`) |
| `fill` | `x`, `y`, `colour?`, `tolerance?`, `opacity?`, `sample_all?` | The paint bucket: fills the closed area around the point on the active layer. It finds the edges on all visible layers by default, so outlines can sit on a layer above the colour |
| `add_layer` | `name?` | Adds a layer above the active one and makes it active |
| `select_layer` | `index` or `name` | Makes a layer active (0 is the bottom one) |
| `set_layer` | `index?` or `layer?`, `name?`, `visible?`, `opacity?`, `move_to?` | Renames, hides or shows, sets the opacity of, or moves a layer (the active one by default), each one undoable edit |
| `delete_layer` | `index` or `name` | Deletes a layer (not the only one) |
| `set_layer_opacity` | `opacity`, `index?` | Sets a layer's opacity (the active layer by default) |
| `undo`, `redo` | `steps?` | Undo and redo, like Ctrl+Z and Ctrl+Shift+Z |
| `clear` | `layer_only?` | Clears the page back to one empty layer, or only the active layer. One undoable edit |
| `render` | `zoom?` (default 1), `retina?` (default true), `region?` (`[x, y, w, h]`), `path?`, `max_side?` (128 to 4096, default 1024) | Renders the drawing as the canvas shows it. Returns the PNG as MCP image content, scaled down to at most `max_side` on its long side, and saves the full size to disk (the path is in the result) |
| `save` | `folder`, `name?`, `idea?` | Writes `<folder>/.imagination/[<idea>/]<name>/drawing.json` and `preview.png` in the app's format. Saving again from the same session to the same name replaces it; a drawing of that name made elsewhere is never replaced (the new one gets a number) |
| `open` | `folder`, `name`, `idea?` | Opens a saved drawing in place of the current one, to go on with it without redrawing it. Saving it again from this session under the same folder, name and idea replaces it |
| `canvas_info` | none | The canvas, the layers, the current brush (with its `smoothing`, `classic_smoothing`, `taper` and `taper_length`) and the pressure curve (`pressure_curve`: `firmness`, `minimum`, `top` and the `gamma` they give) |

Bad arguments come back as a tool error (`isError: true`) with a message that says what to fix;
an unknown tool or method is a JSON-RPC error.

### The stabilizer

A stroke's points are steadied before they are stored, as in the app (`smoothing`, 0 to 1; 0
stores every sample as given). A jitter filter follows the pen sample by sample, within
0.75 px of it, and above a smoothing of 0.2 the stroke also trails the pen on a string of up
to 16 px at 1, which rounds corners and makes small shapes smaller. Then the averaging
stabilizer, the default, steadies the points along the stroke: a slow, shaky line loses its
tremor and its pressure stops shivering, while sharp corners (a turn of 60° or more), loops
and both ends stay where the pen put them. It averages over up to 12 px of line each way
and moves a point by at most 1.2 px, both reached at 0.2 and kept above it, so a stored
pressure is no longer the sample's own: it is the pressures around it, evened out.
Above 0 the backward skid of a pen landing or lifting is cut too, as in the app: a tip that
first runs back more than 0.3 px within 6 px of it (view pixels), within 50 ms of the
touch-down (or before the lift), while the pressure is still rising (or already falling).
A tip that turns back on purpose is cut too when it is that short and quick: it stays when
the pen reaches the turn more than 50 ms after the touch-down (`t_ms`), or when the tip is
12 px long or more (one of 6 to 12 px may stay, depending on the angle). The tool's points
all have the pressure given (or 0.6), which always passes the pressure test, so the length
and the time decide. At the end the 50 ms count from when the pen left the tip's first point:
its first point at least 0.4 px (view pixels) from it. `classic_smoothing: true` gives a
brush the stabilizer of earlier versions instead: the same jitter filter and string, with
no steadying behind the pen and no tip cut, and pressures stored as given (after the
pressure curve). A drawing that must come out point for point as an
earlier version stored it needs `classic_smoothing: true` on its brushes.

### Timing

The jitter filter works on time and speed, so timing changes how a stroke looks. Points without
`t_ms` are walked like a hand moving a pen: samples at 200 per second along the path, at
`speed_px_per_s` (default 600), easing in after the touch-down and out before the lift, and
slower in tight curves and corners (the two-thirds power law of hand movement). The pen looks
ahead by at least one step, and a sample always lands on each corner of the path (where it
turns by about 10 degrees or more), so fast strokes keep their corners. A few points are enough
for a straight line; for curves give a point every 5 to 20 px, or use `stroke_path`.

Points with `t_ms` (milliseconds from the first point, on every point or on none) are fed exactly
as given, like a recorded pen. Give at least 60 samples per second; real tablets give 100 to 300.
A timed stroke may last at most 10 minutes, and every point (given or on an SVG path) must be
within -20000 to 20000 canvas pixels on both axes.

A `stroke_path` pressure profile is applied by the distance travelled along each subpath, so a
plain `M 0 0 L 300 0` with `[[0, 0.1], [0.5, 0.9], [1, 0.1]]` swells in the middle.

Strokes are drawn as if at 100 % zoom: a canvas pixel is a view pixel for the stabilizer and the
minimum point distance.

### Pressure curve

Every pen pressure goes through the pen pressure curve before the brush turns it into width
or opacity, and a stroke stores its pressures after the curve, as in the app:

```text
after = minimum + (1 - minimum) * min(pressure / top, 1) ^ gamma      gamma = 3 ^ (2 * firmness - 1)
```

The session starts with the linear curve (`firmness` 0.5, `minimum` 0, `top` 1), which stores
every pressure as given. `set_pressure_curve` changes it, so a curve can be tried on the same
strokes without the app:

- `firmness` is the app's Soft … firm slider: 0 is a gamma of 1/3 (a light touch already
  draws wide and dark), 1 a gamma of 3 (it takes a hard press).
- `minimum` is the pressure a touch never goes below (a minimum width or opacity).
- `top` is the pen pressure that counts as full pressure. With `top` 0.6 every pressure from
  0.6 up is stored as full pressure, so a hand that never presses harder still reaches the
  brush's full width.

The app's "Fit to my hand" sets `top` just above the firmest pressure a hand usually reaches
and the firmness that draws its median pressure at half: for a hand whose median is 0.706 and
which reaches full pressure, that is `{"firmness": 0.813, "top": 1}` (a gamma of 1.99). The
server has no hand to measure, so it has no such tool: give it the numbers.

```json
[
  {"tool": "set_pressure_curve", "arguments": {"firmness": 0.813}},
  {"tool": "stroke_path", "arguments": {"svg_path": "M 100 300 L 700 300", "pressure": [0.5, 0.95]}},
  {"tool": "canvas_info"}
]
```

Strokes drawn before a change keep the pressures they stored. Every result that carries the
state (`canvas_info`, `set_brush`, `new_canvas`, `open` and others) reports the curve.

### Rendering

`render` uses the app's canvas viewport. With `retina` (scale 2) the frame has two device pixels
per view pixel, so even `zoom: 1` uses the screen-resolution detail view (it applies whenever
zoom × scale is above 1, unless `GITAVERSE_IMAGINATION_DETAIL=0` turns it off, as in the app).
To inspect a detail, render a `region` at a higher `zoom`. A render shows the view as the app
does once the zoom has settled: the tiles drawn at the zoom itself (at 180 %, not tiles at 200 %
scaled down). A frame may be at most 8192 pixels a side and 48 million pixels in all.

## Driving it without an MCP host

`call.py` (Python 3, no packages) starts the server, runs the handshake, sends a list of tool
calls and saves the returned images:

```text
python3 crates/gitaverse-imagination-mcp/call.py calls.json --out out/
python3 crates/gitaverse-imagination-mcp/call.py --list
echo '[{"tool": "stroke_path", "arguments": {"svg_path": "M 100 100 L 500 300"}}, {"tool": "render"}]' \
  | python3 crates/gitaverse-imagination-mcp/call.py -
```

It finds the newest of `target/release` and `target/debug`, or takes `--server PATH` (or
`$GITAVERSE_IMAGINATION_MCP`). A `render` without its own `path` saves its full-size PNG as
`NN-render.png` in `--out` (default `mcp-out`, created on the first call; `NN` is the call's
number), and the returned copy as `NN-render-returned.png` when it is smaller. `--list` creates
no folder. `--quiet` prints only errors and the saved paths. The exit status is 1 when a call
returned an error.

Each run of `call.py` starts a new server, so a drawing does not survive between runs unless it
was saved: start the next run with `open` instead of drawing everything again.

## Example session

`calls.json`:

```json
[
  {"tool": "new_canvas", "arguments": {"width": 800, "height": 600, "name": "Wave"}},
  {"tool": "set_brush", "arguments": {"brush": "ink", "size": 8}},
  {"tool": "stroke_path", "arguments": {
    "svg_path": "M 100 300 C 250 100 450 500 700 300",
    "pressure": [[0, 0.2], [0.3, 0.8], [1, 0.3]]}},
  {"tool": "strokes", "arguments": {"strokes": [
    {"points": [[100, 450, 0.3], [400, 520, 0.9], [700, 450, 0.3]],
     "brush": {"brush": "marker", "colour": "#e8553e"}},
    {"svg_path": "M 400 120 m -40 0 a 40 40 0 1 0 80 0 a 40 40 0 1 0 -80 0",
     "brush": {"brush": "airbrush", "colour": "#7a4fd1"}}
  ]}},
  {"tool": "render"},
  {"tool": "render", "arguments": {"zoom": 4, "region": [80, 260, 120, 80]}},
  {"tool": "save", "arguments": {"folder": "/path/to/repo"}}
]
```

The same over the wire (one line each; replies abridged):

```text
→ {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"me","version":"1"}}}
← {"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"gitaverse-imagination-mcp",...},"instructions":"..."}}
→ {"jsonrpc":"2.0","method":"notifications/initialized"}
→ {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"stroke","arguments":{"points":[[100,100,0.5],[300,200,0.7]]}}}
← {"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":"{\"drawn\": 1, ...}"}],"isError":false}}
→ {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"render","arguments":{}}}
← {"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"{\"path\": ...}"},{"type":"image","data":"iVBORw0KGgo...","mimeType":"image/png"}],"isError":false}}
```

## What it does not do

Pages, layer groups, layer locking, the eyedropper and the symmetry ruler are not tools yet;
the app does all of them on a saved drawing. Strokes always go to the first page. There is no
"Fit to my hand": the pen is scripted, so there is no hand to measure, and the curve is set
with `set_pressure_curve`. A pressure profile cannot change within one stroke of an SVG path other than by
distance along it, and there is no nib angle.

## Tests

`cargo test -p gitaverse-imagination-mcp`:

- `tests/protocol.rs` runs the binary over real stdio: initialize, ping, tools/list (with
  `classic_smoothing` in the brush's schema), stroke, render, save, and the error replies;
- `tests/parity.rs` checks that a stroke through the server stores the same points and draws the
  same pixels as the same input fed straight into Imagination's `Editor`, for every brush (and
  for a paced SVG path); that `render` is the app viewport's frame; that the same calls always
  give byte-identical PNGs; that a saved drawing loads through Imagination's storage and opens
  again with `open`; `fill`, `max_side`, and undo, redo, clear and the layer tools; and that
  `set_pressure_curve` gives the editor's own curve (the same stored strokes and pixels as
  the editor with that curve), lasts over `new_canvas` and `open`, is reported by
  `canvas_info`, and refuses a value out of range without changing anything; and that
  `classic_smoothing` is the editor's own switch (the same stored strokes as the editor with
  either stabilizer), each brush's own, reported by `canvas_info`, turned off by `reset`,
  and refused when it is not true or false; and that `taper_length` is the editor's own setting
  (the same stored strokes, each recording its length, as the editor with that length), a
  stroke's own `brush` takes it for that stroke only, between two steps it is the nearest one,
  `reset` brings back 2.5, and a value out of range or not a number is refused.

## Where it sits

A tool crate beside `gitaverse-xtask` ([rust-port-plan.md](../../docs/management/rust-port-plan.md)
§2 and §3): it depends only on `gitaverse-ui-imagination` (which links GPUI, but no window is
opened) and writes files with `std::fs` through Imagination's `ImaginationFs` contract.
[docs/documentation/imagination.md](../../docs/documentation/imagination.md#drawing-with-an-ai-agent-mcp)
describes it for users of the app.
