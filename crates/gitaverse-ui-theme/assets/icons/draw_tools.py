"""Draws Imagination's tool icons (the Rust addition's pencil, ink pen, marker, airbrush, eraser,
paint bucket and the hand, zoom and rotate navigation tools, which Material Symbols has no
glyphs for) and four kinds of the architecture view (kind_frontend, kind_worker,
kind_database, kind_storage: the mock's browser window, sun, cylinder and bucket), a worktree
(two folders, one behind the other), the padlock of a locked one (lock) and the three
buttons that hide and show the panels around the graph (panel_left, panel_bottom, panel_right:
a window with the panel marked off, solid in the -fill icon) as one filled path each in the
font's em box (viewBox "0 -960 960 960"): outlined, with 64-unit rings close to the font's
weight 400, and filled (<name>-fill.svg).

Usage: python -I draw_tools.py assets/icons
"""
import math, sys, pathlib

W = 64  # ring width (Material weight 400 is about 80 units)

def area(p):
    return sum(p[i][0]*p[(i+1)%len(p)][1]-p[(i+1)%len(p)][0]*p[i][1] for i in range(len(p)))/2

def orient(p, sign):
    return p if (area(p) > 0) == (sign > 0) else p[::-1]

def clip(poly, a, b, c):
    """Keeps the part of poly with a*x + b*y <= c."""
    out = []
    n = len(poly)
    for i in range(n):
        p, q = poly[i], poly[(i+1) % n]
        fp, fq = a*p[0]+b*p[1]-c, a*q[0]+b*q[1]-c
        if fp <= 0:
            out.append(p)
        if (fp <= 0) != (fq <= 0):
            t = fp/(fp-fq)
            out.append((p[0]+(q[0]-p[0])*t, p[1]+(q[1]-p[1])*t))
    return out

def inset(poly, d):
    """The convex polygon shrunk by d."""
    poly = orient(poly, 1)
    cx = sum(x for x, _ in poly)/len(poly); cy = sum(y for _, y in poly)/len(poly)
    res = [(-1e4, -1e4), (1e4, -1e4), (1e4, 1e4), (-1e4, 1e4)]
    n = len(poly)
    for i in range(n):
        p, q = poly[i], poly[(i+1) % n]
        ex, ey = q[0]-p[0], q[1]-p[1]
        L = math.hypot(ex, ey)
        nx, ny = ey/L, -ex/L
        # make (nx, ny) point outward (away from the centroid)
        if nx*(cx-p[0])+ny*(cy-p[1]) > 0:
            nx, ny = -nx, -ny
        res = clip(res, nx, ny, nx*p[0]+ny*p[1]-d)
        if not res:
            return []
    return res

def bar(a, b, w):
    (x1, y1), (x2, y2) = a, b
    L = math.hypot(x2-x1, y2-y1)
    nx, ny = -(y2-y1)/L*w/2, (x2-x1)/L*w/2
    dx, dy = (x2-x1)/L*w/2, (y2-y1)/L*w/2
    # rounded ends approximated by extending half a width
    return [(x1-dx+nx, y1-dy+ny), (x2+dx+nx, y2+dy+ny), (x2+dx-nx, y2+dy-ny), (x1-dx-nx, y1-dy-ny)]

def circle(c, r, n=36):
    return [(c[0]+r*math.cos(2*math.pi*k/n), c[1]+r*math.sin(2*math.pi*k/n)) for k in range(n)]

def fmt(v):
    r = round(v, 1)
    return str(int(r)) if r == int(r) else str(r)

def path(polys):
    d = []
    for p in polys:
        pts = [(x, y-960) for x, y in p]
        d.append("M" + fmt(pts[0][0]) + " " + fmt(pts[0][1]) + "".join(
            "L" + fmt(x) + " " + fmt(y) for x, y in pts[1:]) + "Z")
    return "".join(d)

def ring(poly):
    return [orient(poly, 1), orient(inset(poly, W), -1)]

def icon(rings, solids):
    outline = []
    for r in rings:
        outline += ring(r)
    outline += [orient(s, 1) for s in solids]
    filled = [orient(r, 1) for r in rings] + [orient(s, 1) for s in solids]
    return path(outline), path(filled)

ICONS = {
    "brush_pencil": ([[(150, 810), (199, 619), (709, 109), (851, 251), (341, 761)]],
                     [bar((199, 619), (341, 761), 52), bar((624, 194), (766, 336), 52)]),
    "brush_ink": ([[(480, 860), (290, 540), (370, 160), (590, 160), (670, 540)]],
                  [bar((480, 840), (480, 600), 52), circle((480, 540), 54)]),
    "brush_marker": ([[(130, 830), (160, 690), (680, 170), (830, 320), (310, 840)]],
                     [bar((540, 310), (690, 460), 56)]),
    "brush_airbrush": ([[(290, 400), (630, 400), (630, 860), (290, 860)],
                        [(380, 230), (540, 230), (540, 400), (380, 400)]],
                       [circle((730, 260), 40), circle((830, 180), 40), circle((830, 340), 40),
                        circle((730, 120), 34), circle((900, 260), 34)]),
    "brush_eraser": ([[(130, 630), (450, 310), (760, 620), (560, 820), (320, 820)]],
                     [bar((292, 470), (600, 778), 56), bar((330, 820), (830, 820), 64)]),
    "paint_bucket": ([[(200, 480), (470, 210), (750, 490), (480, 760)]],
                     [bar((330, 350), (200, 220), 60), bar((200, 220), (130, 290), 60),
                      circle((820, 730), 74),
                      [(820, 560), (752, 700), (888, 700)]]),
}

def arc(c, r, a0, a1, w, n=28):
    """A thick arc from angle a0 to a1 (degrees, clockwise on screen) as overlapping bars."""
    pts = [(c[0]+r*math.cos(math.radians(a0+(a1-a0)*k/n)), c[1]+r*math.sin(math.radians(a0+(a1-a0)*k/n)))
           for k in range(n+1)]
    return [bar(pts[k], pts[k+1], w) for k in range(n)]

ROT_C, ROT_R, ROT_A0, ROT_A1 = (480, 500), 270, -70, 200
_end = (ROT_C[0]+ROT_R*math.cos(math.radians(ROT_A1)), ROT_C[1]+ROT_R*math.sin(math.radians(ROT_A1)))
_tan = (-math.sin(math.radians(ROT_A1)), math.cos(math.radians(ROT_A1)))  # direction of travel
_nrm = (math.cos(math.radians(ROT_A1)), math.sin(math.radians(ROT_A1)))

ICONS.update({
    # The hand tool: arrows to the four sides (move the canvas).
    "nav_pan": ([], [bar((480, 250), (480, 710), 64), bar((250, 480), (710, 480), 64),
                     [(480, 100), (360, 250), (600, 250)], [(480, 860), (360, 710), (600, 710)],
                     [(100, 480), (250, 360), (250, 600)], [(860, 480), (710, 360), (710, 600)]]),
    # The zoom tool: a magnifier with a plus.
    "nav_zoom": ([circle((400, 400), 270)],
                 [bar((610, 610), (830, 830), 96), bar((290, 400), (510, 400), 60),
                  bar((400, 290), (400, 510), 60)]),
    # The rotate tool: an arc with an arrowhead.
    "nav_rotate": ([], arc(ROT_C, ROT_R, ROT_A0, ROT_A1, 64) +
                   [[(_end[0]+_nrm[0]*120, _end[1]+_nrm[1]*120),
                     (_end[0]+_tan[0]*150, _end[1]+_tan[1]*150),
                     (_end[0]-_nrm[0]*120, _end[1]-_nrm[1]*120)]]),
})

# The architecture view's kinds that Material Symbols draws otherwise (decision D4 of
# 2026-12-17): the mock's frontend, worker, database and storage icons, whose stroked 16-unit
# paths are scaled by 60 into the em box; each stroke is W wide and centred on the mock's path.
K = 60
HALF = W / 2

def grow(poly, d):
    """The convex polygon grown by d (mitred corners)."""
    return inset(poly, -d)

def ellipse(c, rx, ry, a0=0.0, a1=360.0, n=48):
    """Points of an ellipse from angle a0 to a1 (degrees; y grows downwards, so 0 to 180 is
    the lower half and 180 to 360 the upper half)."""
    return [(c[0]+rx*math.cos(math.radians(a0+(a1-a0)*k/n)),
             c[1]+ry*math.sin(math.radians(a0+(a1-a0)*k/n))) for k in range(n+1)]

def stroked_arc(c, rx, ry, a0, a1):
    """A half ellipse stroked W wide, as one polygon."""
    return ellipse(c, rx+HALF, ry+HALF, a0, a1) + ellipse(c, rx-HALF, ry-HALF, a1, a0)

def band(c, rx, ry, gap_top, gap_bottom):
    """The slice of a solid cylinder between the lower halves of two ellipses."""
    return (ellipse((c[0], gap_top), rx, ry, 180, 0) + ellipse((c[0], gap_bottom), rx, ry, 0, 180))

def rect(x0, y0, x1, y1):
    return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]

# frontend: a browser window, a frame (2.2, 3.4)-(13.8, 12.6) with a bar across at 6.2.
_win = grow(rect(2.2*K, 3.4*K, 13.8*K, 12.6*K), HALF)
_bar_y = 6.2*K
KIND_FRONTEND = (
    ring(_win) + [orient(rect(_win[0][0], _bar_y-HALF, _win[1][0], _bar_y+HALF), 1)],
    [orient(_win, 1), orient(rect(2.2*K+HALF, _bar_y+HALF, 13.8*K-HALF, 12.6*K-HALF), -1)],
)
# worker: the mock's sun, a ring of radius 2.4 and eight rays from 4.3 to 6.2 from the centre.
_sun = (8*K, 8*K)
_rays = [bar((_sun[0]+4.3*K*math.cos(math.radians(a)), _sun[1]+4.3*K*math.sin(math.radians(a))),
             (_sun[0]+6.2*K*math.cos(math.radians(a)), _sun[1]+6.2*K*math.sin(math.radians(a))), W)
         for a in range(0, 360, 45)]
KIND_WORKER = (
    ring(circle(_sun, 2.4*K+HALF, 48)) + [orient(r, 1) for r in _rays],
    [orient(circle(_sun, 2.4*K+HALF, 48), 1)] + [orient(r, 1) for r in _rays],
)
# database: a cylinder, its top an ellipse of radii 5 and 1.8 at 4.2, its sides down to 11.8,
# its bottom the lower half of that ellipse, and one band across at 8.
_db_rx, _db_ry, _db_top, _db_mid, _db_bottom = 5*K, 1.8*K, 4.2*K, 8*K, 11.8*K
_left, _right = 8*K-_db_rx, 8*K+_db_rx
GAP = 40
KIND_DATABASE = (
    [orient(ellipse((8*K, _db_top), _db_rx+HALF, _db_ry+HALF)[:-1], 1),
     orient(ellipse((8*K, _db_top), _db_rx-HALF, _db_ry-HALF)[:-1], -1),
     orient(rect(_left-HALF, _db_top, _left+HALF, _db_bottom), 1),
     orient(rect(_right-HALF, _db_top, _right+HALF, _db_bottom), 1),
     orient(stroked_arc((8*K, _db_mid), _db_rx, _db_ry, 0, 180), 1),
     orient(stroked_arc((8*K, _db_bottom), _db_rx, _db_ry, 0, 180), 1)],
    [orient(ellipse((8*K, _db_top), _db_rx+HALF, _db_ry+HALF)[:-1], 1),
     orient(band((8*K, 0), _db_rx+HALF, _db_ry+HALF, _db_top+GAP, _db_mid-GAP/2), 1),
     orient(band((8*K, 0), _db_rx+HALF, _db_ry+HALF, _db_mid+GAP/2, _db_bottom), 1)],
)
# storage: a bucket, the trapezoid (2.8, 5)-(13.2, 5)-(11.9, 13.2)-(4.1, 13.2) under its rim,
# the upper half of an ellipse of radii 5.2 and 1.8 at 5.
_bucket = grow([(2.8*K, 5*K), (13.2*K, 5*K), (11.9*K, 13.2*K), (4.1*K, 13.2*K)], HALF)
_rim = ((8*K, 5*K), 5.2*K, 1.8*K)
KIND_STORAGE = (
    ring(_bucket) + [orient(stroked_arc(_rim[0], _rim[1], _rim[2], 180, 360), 1)],
    [orient(_bucket, 1),
     orient(ellipse((_rim[0][0], _rim[0][1]-HALF-GAP), _rim[1]+HALF, _rim[2], 180, 360), 1)],
)

# lock: a padlock, its body with a keyhole under a shackle whose legs end in the body.
_body = rect(200, 400, 760, 860)
_hole = circle((480, 630), 62, 48)
_legs = [rect(480+side*170-HALF, 300, 480+side*170+HALF, 420) for side in (-1, 1)]
_shackle = [orient(stroked_arc((480, 300), 170, 170, 180, 360), 1)] + [orient(p, 1) for p in _legs]
LOCK = (
    ring(_body) + [orient(_hole, 1)] + _shackle,
    [orient(_body, 1), orient(_hole, -1)] + _shackle,
)

# worktree: a folder with its tab, and the edge of a second one behind it at the lower left.
_front = [(240, 160), (470, 160), (550, 240), (880, 240), (880, 720), (240, 720)]
_inside = [(304, 224), (444, 224), (524, 304), (816, 304), (816, 656), (304, 656)]
_behind = [(80, 300), (144, 300), (144, 816), (760, 816), (760, 880), (80, 880)]
WORKTREE = (
    [orient(_front, 1), orient(_inside, -1), orient(_behind, 1)],
    [orient(_front, 1), orient(_behind, 1)],
)

# panels: a window, a frame (2.2, 3.2)-(13.8, 12.8), with a line where the panel ends; the
# filled icon is the same window with the panel solid, the state of an open panel.
_pane_win = grow(rect(2.2*K, 3.2*K, 13.8*K, 12.8*K), HALF)
_px0, _py0, _px1, _py1 = 2.2*K-HALF, 3.2*K-HALF, 13.8*K+HALF, 12.8*K+HALF

def panel(line, section):
    frame = ring(_pane_win)
    return (frame + [orient(line, 1)], frame + [orient(section, 1)])

PANEL_LEFT = panel(rect(6.2*K-HALF, _py0, 6.2*K+HALF, _py1), rect(_px0, _py0, 6.2*K+HALF, _py1))
PANEL_RIGHT = panel(rect(9.8*K-HALF, _py0, 9.8*K+HALF, _py1), rect(9.8*K-HALF, _py0, _px1, _py1))
PANEL_BOTTOM = panel(rect(_px0, 9.2*K-HALF, _px1, 9.2*K+HALF), rect(_px0, 9.2*K-HALF, _px1, _py1))

KINDS = {
    "worktree": WORKTREE,
    "lock": LOCK,
    "panel_left": PANEL_LEFT,
    "panel_bottom": PANEL_BOTTOM,
    "panel_right": PANEL_RIGHT,
    "kind_frontend": KIND_FRONTEND,
    "kind_worker": KIND_WORKER,
    "kind_database": KIND_DATABASE,
    "kind_storage": KIND_STORAGE,
}

out = pathlib.Path(sys.argv[1])
for name, (outline, filled) in KINDS.items():
    for fn, d in ((f"{name}.svg", path(outline)), (f"{name}-fill.svg", path(filled))):
        (out / fn).write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="{d}"/></svg>\n')
    print(name, len(path(outline)), len(path(filled)))
for name, (rings, solids) in ICONS.items():
    o, f = icon(rings, solids)
    for fn, d in ((f"{name}.svg", o), (f"{name}-fill.svg", f)):
        (out / fn).write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="{d}"/></svg>\n')
    print(name, len(o), len(f))
