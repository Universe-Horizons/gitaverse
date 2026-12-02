"""Prototype of the averaging stabilizer (decisions 3 and 4): a zero-phase, shape-keeping
smoother over the stored points of one stroke. A pure function of the raw points, so the live
stroke and the committed stroke can use the same rule.

For each point:
  1. its window may not cross an anchor (the stroke's two ends and every cusp) nor exceed W;
  2. a pilot quadratic fit gives the local radius of curvature R, and the window's half-width
     becomes min(W, C_R * R): gentle curves get the full window, tight loops almost none;
  3. a kernel-weighted quadratic fit over that window gives the steadied position;
  4. the point never moves more than EPS from where the pen was.
Pressure is steadied the same way (quadratic fit over at most WP), ends pinned.
All lengths are view pixels.
"""
import math

import numpy as np


def arc(P):
    seg = np.hypot(*np.diff(P[:, :2], axis=0).T) if len(P) > 1 else np.zeros(0)
    return np.concatenate([[0.0], np.cumsum(seg)])


def _at(P, s, target):
    """The point of the polyline at arc length `target` (clamped)."""
    target = min(max(target, 0.0), s[-1])
    j = int(np.searchsorted(s, target))
    if j <= 0:
        return P[0, :2]
    if j >= len(s):
        return P[-1, :2]
    t = (target - s[j - 1]) / max(s[j] - s[j - 1], 1e-9)
    return P[j - 1, :2] * (1 - t) + P[j, :2] * t


def cusps(P, s, base=2.0, turn_deg=60.0):
    """Indices where the stroke turns by at least `turn_deg` between the chord arriving over
    `base` px and the chord leaving over `base` px, at the sharpest point of each such turn."""
    n = len(P)
    turn = np.zeros(n)
    for i in range(1, n - 1):
        if s[i] < base * 0.5 or s[-1] - s[i] < base * 0.5:
            continue
        a = P[i, :2] - _at(P, s, s[i] - base)
        b = _at(P, s, s[i] + base) - P[i, :2]
        la, lb = np.hypot(*a), np.hypot(*b)
        if la < 1e-6 or lb < 1e-6:
            continue
        turn[i] = abs(math.degrees(math.atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1])))
    out = []
    i = 1
    while i < n - 1:
        if turn[i] >= turn_deg:
            j = i
            while j + 1 < n - 1 and turn[j + 1] >= turn_deg and s[j + 1] - s[i] <= 2 * base:
                j += 1
            k = i + int(np.argmax(turn[i:j + 1]))
            out.append(k)
            i = j + 1
        else:
            i += 1
    return out


def _fit(t, v, h, degree=2):
    """Kernel-weighted polynomial fit of v(t) around t = 0 over |t| <= h (biweight kernel).
    Returns the coefficients (value, first and second derivative terms a, b, c of
    a + b t + c t^2), or None when the window holds too few points."""
    m = np.abs(t) <= h
    if m.sum() < degree + 2:
        return None
    u = t[m] / h
    w = (1 - u * u) ** 2 + 1e-6
    A = np.stack([np.ones(m.sum()), t[m], t[m] ** 2][:degree + 1], axis=1)
    AtW = A.T * w
    try:
        c = np.linalg.solve(AtW @ A, AtW @ v[m])
    except np.linalg.LinAlgError:
        return None
    return np.concatenate([c, np.zeros(3 - len(c))])


def steady(P, W=12.0, eps=1.2, c_r=0.7, h_min=1.0, iters=4, slope=1.0, WP=12.0, cusp_base=2.0, cusp_turn=60.0,
           return_info=False):
    """P: N x >=3 array (x, y, pressure, ...). Returns the steadied copy."""
    n = len(P)
    Q = P.copy().astype(float)
    if n < 5 or W <= 0:
        return (Q, None) if return_info else Q
    s = arc(P)
    total = s[-1]
    anchors = [0.0] + [float(s[k]) for k in cusps(P, s, cusp_base, cusp_turn)] + [float(total)]
    anchors = np.array(anchors)
    hs = np.zeros(n)
    hmax = np.zeros(n)
    for i in range(n):
        j = int(np.searchsorted(anchors, s[i], side="right"))
        lo = anchors[j - 1]
        hi = anchors[j] if j < len(anchors) else total
        h_max = min(W, s[i] - lo, hi - s[i])
        hmax[i] = h_max
        if h_max < h_min:
            continue
        t = s - s[i]
        # The window narrows to C_R times the radius of curvature, measured at the window's
        # own scale: start from the widest window (a small wobble averages out there, so it
        # keeps the full window) and re-measure as it narrows (a real loop converges on
        # C_R * R).
        h = h_max
        for _ in range(iters):
            fx, fy = _fit(t, P[:, 0], h), _fit(t, P[:, 1], h)
            if fx is None or fy is None:
                break
            d1 = math.hypot(fx[1], fy[1])
            kappa = abs(fx[1] * 2 * fy[2] - fy[1] * 2 * fx[2]) / max(d1 ** 3, 1e-9)
            nh = min(h_max, c_r / kappa) if kappa > 1e-9 else h_max
            if nh >= h * 0.97:
                break
            h = max(nh, h_min * 0.5)
        hs[i] = h
    # The half-width may change by at most `slope` px per px along the stroke: a window that
    # jumps between neighbours leaves a kink.
    for i in range(1, n):
        hs[i] = min(hs[i], hs[i - 1] + slope * (s[i] - s[i - 1]))
    for i in range(n - 2, -1, -1):
        hs[i] = min(hs[i], hs[i + 1] + slope * (s[i + 1] - s[i]))
    for i in range(n):
        h = hs[i]
        if h < h_min:
            hs[i] = 0.0
            continue
        t = s - s[i]
        gx, gy = _fit(t, P[:, 0], h), _fit(t, P[:, 1], h)
        if gx is None or gy is None:
            continue
        dx, dy = gx[0] - P[i, 0], gy[0] - P[i, 1]
        d = math.hypot(dx, dy)
        if d > eps:
            dx, dy = dx * eps / d, dy * eps / d
        Q[i, 0], Q[i, 1] = P[i, 0] + dx, P[i, 1] + dy
    # pressure: ends pinned, quadratic fit
    for i in range(n):
        h = min(WP, s[i], total - s[i])
        if h < h_min:
            continue
        f = _fit(s - s[i], P[:, 2], h)
        if f is not None:
            Q[i, 2] = min(1.0, max(0.0, f[0]))
    return (Q, dict(anchors=anchors, h=hs)) if return_info else Q
