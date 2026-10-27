"""Regenerates assets/icons from the Material Symbols Rounded font the TS prototype bundles.

Usage (in a virtual environment with fonttools, brotli and uharfbuzz; run with -I):

    python -I extract.py <node_modules>/material-symbols/material-symbols-rounded.woff2 \
        assets/icons names.txt

names.txt lists one ligature name per line (the IconName variants in src/icon.rs). Each name is
shaped with HarfBuzz at the font's default axes (wght 400, GRAD 0, opsz 24), once with FILL 0
(<name>.svg) and once with FILL 1 (<name>-fill.svg); the glyph outline is written as one SVG
path, y flipped into the 960-unit em box (viewBox "0 -960 960 960").
"""
import io, sys, pathlib
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
import uharfbuzz as hb

font_path, out_dir, names_file = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
names = [n.strip() for n in open(names_file) if n.strip()]
tt = TTFont(font_path); tt.flavor = None
buf = io.BytesIO(); tt.save(buf); data = buf.getvalue()
face = hb.Face(hb.Blob(data))
order = tt.getGlyphOrder()
def fmt(v):
    r = round(v, 1)
    return str(int(r)) if r == int(r) else str(r)
out_dir.mkdir(parents=True, exist_ok=True)
for fill in (0, 1):
    font = hb.Font(face)
    font.set_variations({"FILL": fill, "wght": 400, "GRAD": 0, "opsz": 24})
    for name in names:
        b = hb.Buffer(); b.add_str(name); b.guess_segment_properties()
        hb.shape(font, b, {"liga": True, "rlig": True})
        gids = [i.codepoint for i in b.glyph_infos]
        if len(gids) != 1:
            print("NOT A LIGATURE", name, [order[g] for g in gids]); sys.exit(1)
        svgpen = SVGPathPen(None, ntos=fmt)
        pen = TransformPen(svgpen, (1, 0, 0, -1, 0, 0))
        font.draw_glyph_with_pen(gids[0], pen)
        d = svgpen.getCommands()
        if not d:
            print("EMPTY", name); sys.exit(1)
        fn = f"{name}{'-fill' if fill else ''}.svg"
        (out_dir / fn).write_text(
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="{d}"/></svg>\n')
        if fill == 0: print(name, order[gids[0]], len(d))
