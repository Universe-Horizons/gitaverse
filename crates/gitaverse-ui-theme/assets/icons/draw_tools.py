"""Draws Imagination's tool icons (the Rust addition's pencil, ink pen, marker, airbrush, eraser,
paint bucket and the hand, zoom and rotate navigation tools, which Material Symbols has no
glyphs for) as one filled path each in the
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

out = pathlib.Path(sys.argv[1])
for name, (rings, solids) in ICONS.items():
    o, f = icon(rings, solids)
    for fn, d in ((f"{name}.svg", o), (f"{name}-fill.svg", f)):
        (out / fn).write_text(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 -960 960 960"><path d="{d}"/></svg>\n')
    print(name, len(o), len(f))
