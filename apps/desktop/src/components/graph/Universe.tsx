// The commit graph: time flows left → right, one lane per branch, commits drawn as stars
// sized by how much they changed.
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from 'react';
import { createPortal } from 'react-dom';

import { author, churn, initials, LANE, relativeDate, sha } from '../../data/demo';
import {
  aheadBehindLabel,
  churnKnown,
  clampZoom,
  colX,
  edgePath,
  geometry,
  headOf,
  isMerge,
  kfmt,
  laneCommits,
  lineage,
  matchesSearch,
  maxCol,
  monthTicks,
  nodeSize,
  remoteMarkers,
  starBackground,
  visibleLanes,
} from '../../model/graph';
import { useAppState, useStore } from '../../state/context';
import { TOTAL_COMMITS } from '../../state/store';
import { WIP } from '../../state/types';
import { Icon } from '../Icon';

import type { Commit } from '../../model/types';
import type { SizeBy } from '../../model/graph';

const SIZE_MODES: readonly (readonly [SizeBy, string])[] = [
  ['lines', 'Lines'],
  ['files', 'Files'],
  ['uniform', 'Same'],
];

/** Where the hovered star is on screen (the tooltip floats beside it, above every panel). */
interface TipAnchor {
  readonly id: string;
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
}

const TIP_WIDTH = 280;
const TIP_HEIGHT = 118;
const TIP_DELAY_MS = 220;

/** Right of the star if it fits, else left; vertically centred on it, kept inside the window. */
export function tooltipPosition(
  a: TipAnchor,
  vw = window.innerWidth,
  vh = window.innerHeight,
): CSSProperties {
  const gap = 12;
  const left =
    a.right + gap + TIP_WIDTH <= vw - 8 ? a.right + gap : Math.max(8, a.left - gap - TIP_WIDTH);
  const mid = (a.top + a.bottom) / 2;
  const top = Math.min(Math.max(8, mid - TIP_HEIGHT / 2), vh - TIP_HEIGHT - 8);
  return { position: 'fixed', left, top, width: TIP_WIDTH, zIndex: 75 };
}

interface ZoomAnchor {
  readonly px: number;
  readonly col: number;
}

export function Universe() {
  const s = useAppState();
  const store = useStore();
  const scRef = useRef<HTMLDivElement>(null);
  const areaRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const anchorRef = useRef<ZoomAnchor | null>(null);
  const suppressClick = useRef(false);
  const dragSrc = useRef<number | null>(null);
  const [tipAt, setTipAt] = useState<TipAnchor | null>(null);
  const tipTimer = useRef<number | null>(null);

  const hideTip = useCallback(() => {
    if (tipTimer.current !== null) window.clearTimeout(tipTimer.current);
    tipTimer.current = null;
    setTipAt(null);
  }, []);

  /** Shows the tooltip after a short pause, so sweeping across stars does not flicker. */
  const showTip = (id: string, r: DOMRect): void => {
    if (tipTimer.current !== null) window.clearTimeout(tipTimer.current);
    if (scRef.current?.classList.contains('dragging')) return;
    const anchor = { id, left: r.left, right: r.right, top: r.top, bottom: r.bottom };
    tipTimer.current = window.setTimeout(() => {
      tipTimer.current = null;
      setTipAt(anchor);
    }, TIP_DELAY_MS);
  };

  const zoom = s.zoom;
  const g = useMemo(() => geometry(zoom), [zoom]);

  // Keyboard and actions scroll the graph and focus the search box through these hooks.
  useEffect(
    () =>
      store.registerView({
        scrollTo: (col, lane) => {
          // Wait a frame so a just-added commit has widened the canvas before scrolling to it.
          window.requestAnimationFrame(() => {
            const el = scRef.current;
            const area = areaRef.current;
            if (!el || !area) return;
            const st = store.getState();
            const geo = geometry(st.zoom);
            el.scrollTo({ left: colX(geo, col) - el.clientWidth / 2, behavior: 'smooth' });
            const k = visibleLanes(st.lanes.length, st).indexOf(lane);
            if (k < 0) return;
            const y = geo.axis + k * geo.lh + geo.lh / 2;
            area.scrollTo({ top: y - area.clientHeight / 2, behavior: 'smooth' });
          });
        },
        focusSearch: () => searchRef.current?.focus(),
      }),
    [store],
  );

  // Start scrolled to the newest commits.
  useEffect(() => {
    const el = scRef.current;
    if (el) el.scrollLeft = el.scrollWidth;
  }, []);

  /** Zooms keeping the column under `clientX` (or the centre) in place. */
  const zoomBy = useCallback(
    (f: number, clientX?: number) => {
      const el = scRef.current;
      const z0 = store.getState().zoom;
      const z = clampZoom(z0 * f);
      if (Math.abs(z - z0) < 0.001) return;
      if (el) {
        const r = el.getBoundingClientRect();
        const px = clientX !== undefined ? clientX - r.left : el.clientWidth / 2;
        anchorRef.current = { px, col: (el.scrollLeft + px - g.padLeft) / (96 * z0) };
      }
      store.set({ zoom: z });
    },
    [store, g.padLeft],
  );

  useLayoutEffect(() => {
    const el = scRef.current;
    const a = anchorRef.current;
    if (!el || !a) return;
    anchorRef.current = null;
    el.scrollLeft = g.padLeft + a.col * 96 * zoom - a.px;
  }, [zoom, g.padLeft]);

  // Wheel: Ctrl/⌘ zooms, vertical wheel scrolls through time. Drag pans.
  useEffect(() => {
    const el = scRef.current;
    if (!el) return undefined;
    const onWheel = (e: WheelEvent): void => {
      // The tooltip is pinned to where the star was; moving the view hides it.
      hideTip();
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        zoomBy(e.deltaY < 0 ? 1.1 : 1 / 1.1, e.clientX);
      } else if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
        e.preventDefault();
        el.scrollLeft += e.deltaY;
      }
    };
    let drag: { x: number; sl: number; moved: boolean } | null = null;
    const onDown = (e: MouseEvent): void => {
      if (e.button === 0) drag = { x: e.clientX, sl: el.scrollLeft, moved: false };
    };
    const onMove = (e: MouseEvent): void => {
      if (!drag) return;
      const dx = e.clientX - drag.x;
      if (Math.abs(dx) > 4) {
        drag.moved = true;
        el.classList.add('dragging');
      }
      if (drag.moved) {
        hideTip();
        el.scrollLeft = drag.sl - dx;
      }
    };
    const onUp = (): void => {
      if (drag?.moved) {
        suppressClick.current = true;
        window.setTimeout(() => {
          suppressClick.current = false;
        }, 0);
      }
      drag = null;
      el.classList.remove('dragging');
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    el.addEventListener('mousedown', onDown);
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
    return () => {
      el.removeEventListener('wheel', onWheel);
      el.removeEventListener('mousedown', onDown);
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };
  }, [zoomBy, hideTip]);

  const { lanes, commits } = s;
  const byId = useMemo(() => new Map(commits.map((c) => [c.id, c])), [commits]);
  const wipLane = s.rebase ? LANE.crlf : s.head;
  const vis = visibleLanes(lanes.length, {
    hidden: s.hidden,
    solo: s.solo,
    smart: s.smart,
    head: s.head,
  });
  const ly = new Map<number, number>();
  vis.forEach((li, k) => ly.set(li, g.axis + k * g.lh + g.lh / 2));
  const mc = maxCol(commits);
  const wipCol = mc + 1;
  const X = (col: number): number => colX(g, col);
  const gw = X(wipCol) + 220;
  const gh = g.axis + vis.length * g.lh + 12;

  const q = s.search.trim().toLowerCase();
  const match = (c: Commit): boolean =>
    matchesSearch(
      c,
      q,
      (id) => sha(id),
      (a) => author(a).name,
    );
  const hl = s.hoverLane;
  const related = useMemo(
    () => (s.hoverNode !== null ? lineage(commits, s.hoverNode) : null),
    [commits, s.hoverNode],
  );
  const inFocus = (c: Commit): boolean =>
    (!related || related.has(c.id)) && (hl === null || c.lane === hl) && (!q || match(c));
  const size = (c: Commit): number => nodeSize(c, s.sizeBy, zoom);

  // ---------------------------------------------------------------- edges (SVG)
  const nebulae: ReactNode[] = [];
  for (const li of vis) {
    const lc = laneCommits(commits, li);
    const first = lc[0];
    const last = lc[lc.length - 1];
    const y = ly.get(li);
    if (!first || !last || y === undefined) continue;
    nebulae.push(
      <line
        key={`nb${li}`}
        x1={X(first.col) - 24}
        x2={(li === wipLane ? X(wipCol) : X(last.col)) + 24}
        y1={y}
        y2={y}
        stroke={lanes[li]?.color}
        strokeWidth={g.lh * 0.42}
        strokeLinecap="round"
        opacity={hl === li ? 0.2 : 0.08}
        filter="url(#gaNeb)"
      />,
    );
  }
  const glow: ReactNode[] = [];
  const lines: ReactNode[] = [];
  for (const c of commits) {
    const y2 = ly.get(c.lane);
    if (y2 === undefined) continue;
    c.parents.forEach((pid, k) => {
      const p = byId.get(pid);
      const y1 = p ? ly.get(p.lane) : undefined;
      if (!p || y1 === undefined) return;
      const d = edgePath(g, { x: X(p.col), y: y1 }, { x: X(c.col), y: y2 }, k === 0);
      const col = y1 === y2 || k === 0 ? lanes[c.lane]?.color : lanes[p.lane]?.color;
      const dim =
        (related !== null && !(related.has(c.id) && related.has(p.id))) ||
        (hl !== null && c.lane !== hl && p.lane !== hl) ||
        (q !== '' && !(match(c) && match(p)));
      glow.push(
        <path
          key={`gl${c.id}${pid}`}
          d={d}
          stroke={col}
          strokeWidth={5}
          fill="none"
          opacity={dim ? 0 : related ? 0.6 : 0.26}
          filter="url(#gaGlow)"
        />,
      );
      lines.push(
        <path
          key={`e${c.id}${pid}`}
          d={d}
          stroke={col}
          strokeWidth={related && !dim ? 2 : 1.4}
          fill="none"
          strokeLinecap="round"
          opacity={dim ? 0.1 : 0.85}
        />,
      );
    });
  }
  const wh = headOf(commits, wipLane);
  const wipY = ly.get(wipLane);
  if (wipY !== undefined && wh) {
    lines.push(
      <path
        key="wip"
        d={`M${X(wh.col)} ${wipY}L${X(wipCol) - 13} ${wipY}`}
        stroke={lanes[wipLane]?.color}
        strokeWidth={1.5}
        strokeDasharray="2 5"
        strokeLinecap="round"
        fill="none"
      />,
    );
  }
  const stashNodes: ReactNode[] = [];
  s.stashes.forEach((st, i) => {
    const b = byId.get(st.base);
    const by = b ? ly.get(b.lane) : undefined;
    if (!b || by === undefined) return;
    const x = X(b.col) + 16 * zoom + 6;
    const y = by - 18 * zoom - 6;
    lines.push(
      <path
        key={`st${i}`}
        d={`M${X(b.col)} ${by}L${x + 5} ${y + 5}`}
        stroke="var(--muted)"
        strokeWidth={1}
        strokeDasharray="1 3"
        fill="none"
      />,
    );
    stashNodes.push(
      <button
        type="button"
        key={`sn${i}`}
        className="stash-node"
        title={`stash@{${i}}: ${st.msg}`}
        aria-label={`stash@{${i}}: ${st.msg}`}
        style={{ left: x, top: y, opacity: hl !== null && b.lane !== hl ? 0.2 : 1 }}
        onClick={(e) => {
          e.stopPropagation();
          store.toast(`stash@{${i}}: ${st.msg}`, {
            actions: [
              {
                label: 'Apply',
                run: () => {
                  store.pop(i);
                },
              },
            ],
          });
        }}
      />,
    );
  });

  // ---------------------------------------------------------------- stars
  const remoteAt = remoteMarkers(lanes);
  const ticks = monthTicks(g, commits);
  const stars: ReactNode[] = [];
  for (const c of commits) {
    const y = ly.get(c.lane);
    if (y === undefined) continue;
    const L = lanes[c.lane];
    const col = L?.color ?? 'var(--muted)';
    const sz = size(c);
    const sel = s.sel === c.id;
    const isHov = s.hoverNode === c.id;
    const op = inFocus(c) ? 1 : 0.18;
    const ch = churn(c);
    const merge = isMerge(c);
    const cx = X(c.col);
    const pills = [
      ...c.tags.map((t) => ({
        t,
        icon: 'sell',
        bg: 'var(--raised)',
        fg: 'var(--text)',
        bd: 'var(--line2)',
      })),
      ...(remoteAt.get(c.id) ?? []).map((t) => ({
        t,
        icon: 'cloud',
        bg: 'transparent',
        fg: 'var(--muted)',
        bd: 'var(--line)',
      })),
      ...s.refs
        .filter((r) => r.at === c.id)
        .map((r) => ({
          t: r.name,
          icon: 'fork_right',
          bg: 'var(--accentSoft)',
          fg: 'var(--text)',
          bd: 'var(--accent)',
        })),
    ];
    // Glow stays modest whatever the star size, so big commits do not flood the lane.
    const glowPx = Math.round(Math.min(14, sz * 0.5));
    const shadow = sel
      ? `0 0 ${glowPx + 6}px 2px ${col}99`
      : isHov
        ? `0 0 ${glowPx + 4}px 1px ${col}88`
        : `0 0 ${glowPx}px 0 ${col}55`;
    // One short line under each star (lines added and removed); the details panel and the
    // tooltip carry the rest. Labels hide when zoomed out too far for them to fit.
    const showLabel = sel || isHov || g.cw >= 64;
    stars.push(
      <div key={c.id}>
        {showLabel ? (
          <div
            className="star-label"
            style={{ left: cx, top: y + sz / 2 + 6, width: g.cw - 8, opacity: op }}
          >
            <span className="star-stat">
              {merge ? (
                'merge'
              ) : churnKnown(c) ? (
                <>
                  <span style={{ color: 'var(--add)' }}>+{kfmt(ch.add)}</span>{' '}
                  <span style={{ color: 'var(--del)' }}>−{kfmt(ch.del)}</span>
                </>
              ) : (
                ''
              )}
            </span>
          </div>
        ) : null}
        {pills.length ? (
          <div className="ref-pills" style={{ left: cx, top: y - sz / 2 - 19, opacity: op }}>
            {pills.map((p) => (
              <span
                key={p.icon + p.t}
                className="ref-pill"
                style={{ background: p.bg, color: p.fg, borderColor: p.bd }}
              >
                <Icon name={p.icon} size={11} />
                {p.t}
              </span>
            ))}
          </div>
        ) : null}
        <button
          type="button"
          className="star"
          aria-label={`${sha(c.id)} ${c.msg}`}
          aria-pressed={sel}
          tabIndex={-1}
          style={{
            left: cx - sz / 2,
            top: y - sz / 2,
            width: sz,
            height: sz,
            background: starBackground(col),
            opacity: op,
            boxShadow: shadow,
            transform: `scale(${isHov ? 1.15 : sel ? 1.06 : 1})`,
          }}
          onClick={(e) => {
            e.stopPropagation();
            if (suppressClick.current) return;
            hideTip();
            store.select(c.id);
          }}
          onMouseEnter={(e) => {
            store.set({ hoverNode: c.id });
            showTip(c.id, e.currentTarget.getBoundingClientRect());
          }}
          onMouseLeave={() => {
            store.set({ hoverNode: null });
            hideTip();
          }}
          onContextMenu={(e) => {
            e.preventDefault();
            e.stopPropagation();
            hideTip();
            store.set({ ctx: { x: e.clientX, y: e.clientY, id: c.id }, hoverNode: null });
          }}
        />
      </div>,
    );
  }

  const selected = s.sel !== WIP ? byId.get(s.sel) : undefined;
  const selY = selected ? ly.get(selected.lane) : undefined;
  const halo =
    selected && selY !== undefined ? (
      <div
        key={`halo${selected.id}${zoom}`}
        style={{
          position: 'absolute',
          left: X(selected.col),
          top: selY,
          width: size(selected) + 12,
          height: size(selected) + 12,
          borderRadius: '50%',
          border: `1px solid ${lanes[selected.lane]?.color ?? 'var(--accent)'}`,
          animation: 'gaHalo 2.2s ease-out infinite',
          pointerEvents: 'none',
        }}
      />
    ) : null;

  // ---------------------------------------------------------------- tooltip
  let tip: ReactNode = null;
  const tipCommit = tipAt ? byId.get(tipAt.id) : undefined;
  if (tipAt && tipCommit) {
    const hovered = tipCommit;
    const ch = churn(hovered);
    const tot = Math.max(1, ch.add + ch.del);
    const au = author(hovered.author);
    tip = (
      <div className="tooltip" role="tooltip" style={tooltipPosition(tipAt)}>
        <span style={{ fontSize: 12.5, fontWeight: 600, lineHeight: 1.35, textWrap: 'pretty' }}>
          {hovered.msg}
        </span>
        <div
          className="muted"
          style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 11.5 }}
        >
          <span
            className="avatar"
            style={{ width: 16, height: 16, background: au.color, fontSize: 7.5 }}
          >
            {initials(hovered.author)}
          </span>
          {au.name} · {relativeDate(hovered.ts)}
        </div>
        <div
          style={{ display: 'flex', alignItems: 'center', gap: 8, font: '500 11px var(--mono)' }}
        >
          {isMerge(hovered) || !churnKnown(hovered) ? (
            <span className="muted">{isMerge(hovered) ? 'merge commit' : 'counting changes…'}</span>
          ) : (
            <>
              <span style={{ color: 'var(--add)' }}>+{ch.add.toLocaleString('en-US')}</span>
              <span style={{ color: 'var(--del)' }}>−{ch.del.toLocaleString('en-US')}</span>
              <div className="churn-bar">
                <div style={{ width: `${(ch.add / tot) * 100}%`, background: 'var(--add)' }} />
                <div style={{ width: `${(ch.del / tot) * 100}%`, background: 'var(--del)' }} />
              </div>
              <span className="muted">{`${ch.files} ${ch.files === 1 ? 'file' : 'files'}`}</span>
            </>
          )}
        </div>
        <span style={{ font: '11px var(--mono)', color: 'var(--faint)' }}>
          {sha(hovered.id)} · {lanes[hovered.lane]?.name}
        </span>
      </div>
    );
  }

  // ---------------------------------------------------------------- working-changes node
  const wipCount = s.rebase ? 1 : s.wip.length;
  const wipLaneColor = lanes[wipLane]?.color ?? 'var(--accent)';
  const wipSelected = s.sel === WIP;
  const wipNode =
    wipY !== undefined ? (
      <>
        <button
          type="button"
          className="wip-node"
          title="Working changes"
          aria-label="Working changes"
          style={{
            left: X(wipCol) - 13,
            top: wipY - 13,
            borderColor: s.rebase ? 'var(--del)' : wipLaneColor,
            background: wipSelected ? 'var(--accentSoft)' : 'var(--bg)',
            boxShadow: wipSelected ? '0 0 0 3px var(--bg), 0 0 0 5px var(--accent)' : 'none',
          }}
          onClick={(e) => {
            e.stopPropagation();
            store.selectWip();
          }}
        >
          <Icon
            name={s.rebase ? 'priority_high' : 'edit'}
            size={14}
            color={s.rebase ? 'var(--del)' : wipLaneColor}
          />
        </button>
        <button
          type="button"
          className="wip-label"
          tabIndex={-1}
          style={{ left: X(wipCol) + 20, top: wipY - 15 }}
          onClick={(e) => {
            e.stopPropagation();
            store.selectWip();
          }}
        >
          <span
            style={{
              fontSize: 12,
              fontWeight: 600,
              color: s.rebase ? 'var(--del)' : 'var(--text)',
            }}
          >
            {s.rebase ? 'Conflict' : wipCount ? 'Working changes' : 'Clean'}
          </span>
          <span style={{ font: '10.5px var(--mono)', color: 'var(--muted)' }}>
            {s.rebase
              ? 'src/diff/eol.ts'
              : `${wipCount} files · ${s.wip.filter((f) => f.st !== 'u').length} staged`}
          </span>
        </button>
      </>
    ) : null;

  const searchCount = q ? `${commits.filter(match).length} found` : '';

  return (
    <>
      <div className="pane-head">
        <span className="eyebrow">Universe</span>
        <span className="nh" style={{ fontSize: 12, color: 'var(--faint)' }}>
          time flows → · drag to pan · Ctrl+wheel to zoom
        </span>
        <div className={q ? 'search-box active' : 'search-box'}>
          <Icon name="search" color="var(--faint)" />
          <input
            ref={searchRef}
            className="bare-input"
            style={{ fontSize: 12 }}
            aria-label="Search commits"
            value={s.search}
            placeholder="Message, SHA or author  (Ctrl+F)"
            onChange={(e) => {
              store.set({ search: e.target.value });
            }}
          />
          <span style={{ font: '10.5px var(--mono)', color: 'var(--warn)' }}>{searchCount}</span>
        </div>
        <button
          type="button"
          className={s.smart ? 'chip-btn on' : 'chip-btn'}
          aria-pressed={s.smart}
          title="Smart branch visibility: HEAD, its target and upstream"
          onClick={() => {
            store.set({ smart: !s.smart, solo: null });
          }}
        >
          <Icon name="filter_center_focus" />
          <span className="nh">Focus HEAD</span>
        </button>
        <div className="seg" title="Star size" role="group" aria-label="Star size">
          <span className="nh" style={{ fontSize: 11, color: 'var(--faint)', padding: '0 6px' }}>
            Size by
          </span>
          {SIZE_MODES.map(([mode, label]) => (
            <button
              type="button"
              key={mode}
              className={s.sizeBy === mode ? 'seg-btn on' : 'seg-btn'}
              aria-pressed={s.sizeBy === mode}
              onClick={() => {
                store.set({ sizeBy: mode });
              }}
            >
              {label}
            </button>
          ))}
        </div>
        <div className="seg" role="group" aria-label="Zoom">
          <button
            type="button"
            className="zoom-btn"
            title="Zoom out (Ctrl+wheel)"
            aria-label="Zoom out"
            onClick={() => {
              zoomBy(1 / 1.2);
            }}
          >
            remove
          </button>
          <button
            type="button"
            className="seg-btn"
            title="Reset zoom"
            style={{ minWidth: 44, padding: '0 4px', font: '500 11px var(--mono)' }}
            onClick={() => {
              zoomBy(1 / zoom);
            }}
          >
            {Math.round(zoom * 100)}%
          </button>
          <button
            type="button"
            className="zoom-btn"
            title="Zoom in (Ctrl+wheel)"
            aria-label="Zoom in"
            onClick={() => {
              zoomBy(1.2);
            }}
          >
            add
          </button>
        </div>
        <div className="flex1" />
        <span className="nh muted ellipsis" style={{ fontSize: 12 }}>
          Loaded{' '}
          <span className="mono" style={{ color: 'var(--text)' }}>
            {s.loaded.toLocaleString('en-US')}
          </span>{' '}
          {s.repo
            ? s.repo.complete
              ? 'commits · all'
              : 'commits · more available'
            : `of ${TOTAL_COMMITS.toLocaleString('en-US')}`}
        </span>
        <button
          type="button"
          className="btn ghost"
          style={{ height: 26, borderRadius: 6, borderColor: 'var(--line)' }}
          onClick={store.loadMore}
        >
          Load older
        </button>
      </div>

      <div ref={areaRef} className="graph-area">
        <div className="lane-col" style={{ height: gh }}>
          <div className="axis-head">
            <span className="nh">Branch lanes · drag onto another to merge or rebase</span>
          </div>
          {vis.map((li, k) => {
            const L = lanes[li];
            if (!L) return null;
            const parts = L.name.split('/');
            const short = parts.pop() ?? L.name;
            const isHead = s.rebase ? li === LANE.crlf : li === s.head;
            const cls = [
              'lane-row',
              s.dragOver === li ? 'drop-target' : hl === li ? 'hover' : '',
            ].join(' ');
            return (
              <div
                key={L.name}
                className={cls}
                draggable
                title="Double-click to checkout · drag to merge/rebase"
                style={{ top: g.axis + k * g.lh, height: g.lh }}
                onDragStart={(e) => {
                  e.dataTransfer.setData('text/plain', String(li));
                  e.dataTransfer.effectAllowed = 'move';
                  dragSrc.current = li;
                }}
                onDragOver={(e) => {
                  if (dragSrc.current !== null && dragSrc.current !== li) {
                    e.preventDefault();
                    if (s.dragOver !== li) store.set({ dragOver: li });
                  }
                }}
                onDragLeave={() => {
                  store.set({ dragOver: null });
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  const src = dragSrc.current;
                  dragSrc.current = null;
                  if (src === null) return;
                  store.set({
                    dragOver: null,
                    drop: { src, dst: li, x: e.clientX || 0, y: e.clientY || 0 },
                  });
                }}
                onMouseEnter={() => {
                  store.set({ hoverLane: li });
                }}
                onMouseLeave={() => {
                  store.set({ hoverLane: null });
                }}
                onClick={(e) => {
                  e.stopPropagation();
                  const hd = headOf(commits, li);
                  if (hd) store.select(hd.id);
                }}
                onDoubleClick={() => {
                  store.checkout(li);
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  store.set({ ctx: { x: e.clientX, y: e.clientY, lane: li } });
                }}
              >
                <div className="lane-bar" style={{ background: L.color }} />
                <div
                  style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 3 }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', gap: 6, minWidth: 0 }}>
                    {isHead ? (
                      <span className="head-pill" style={{ background: L.color }}>
                        HEAD
                      </span>
                    ) : null}
                    <span className="ellipsis" style={{ fontSize: 12.5, fontWeight: 600 }}>
                      <span style={{ color: 'var(--faint)', fontWeight: 400 }}>
                        {parts.length ? `${parts.join('/')}/` : ''}
                      </span>
                      {short}
                    </span>
                  </div>
                  <div className="lane-meta">
                    <span>{aheadBehindLabel(L)}</span>
                    {L.pr ? (
                      <button
                        type="button"
                        className="pr-pill"
                        style={{ background: 'transparent', font: 'inherit' }}
                        title={`Pull request #${L.pr}`}
                        onClick={(e) => {
                          e.stopPropagation();
                          store.set({ rp: 'pr', rightOpen: true });
                        }}
                      >
                        <Icon name="call_merge" size={12} />#{L.pr}
                        <span
                          style={{
                            width: 6,
                            height: 6,
                            borderRadius: '50%',
                            background: L.pr === 42 ? 'var(--del)' : 'var(--add)',
                          }}
                        />
                      </button>
                    ) : null}
                  </div>
                </div>
                {L.conflict && !s.rebase ? (
                  <button
                    type="button"
                    className="conflict-pill"
                    title="Conflicts with main in 1 file — rebase now"
                    onClick={(e) => {
                      e.stopPropagation();
                      store.startConflictRebase();
                    }}
                  >
                    <Icon name="warning" size={13} />1 conflict
                  </button>
                ) : null}
              </div>
            );
          })}
        </div>
        <div
          ref={scRef}
          className="canvas-scroll"
          style={{ height: gh + 12 }}
          data-testid="graph-canvas"
        >
          <div style={{ position: 'relative', width: gw, height: gh }}>
            <div
              className="abs"
              style={{
                left: 0,
                right: 0,
                top: 0,
                height: 34,
                borderBottom: '1px solid var(--line)',
                background: 'var(--panel)',
              }}
            />
            {ticks.map((tk, i) => (
              // Rebased commits keep their dates, so a month label can appear twice.
              <div key={`${i}-${tk.label}`}>
                <div className="tick-line" style={{ left: tk.x, height: gh }} />
                <div className="tick-label" style={{ left: tk.x }}>
                  {tk.label}
                </div>
              </div>
            ))}
            <button
              type="button"
              className="load-older"
              title="Load older commits"
              aria-label="Load older commits"
              onClick={store.loadMore}
            >
              <Icon name="chevron_left" size={18} />
            </button>
            <svg
              width={gw}
              height={gh}
              style={{
                position: 'absolute',
                left: 0,
                top: 0,
                pointerEvents: 'none',
                overflow: 'visible',
              }}
              aria-hidden="true"
            >
              <defs>
                <filter id="gaGlow" x="-50%" y="-50%" width="200%" height="200%">
                  <feGaussianBlur stdDeviation={3.5} />
                </filter>
                <filter id="gaNeb" x="-10%" y="-400%" width="120%" height="900%">
                  <feGaussianBlur stdDeviation={12} />
                </filter>
              </defs>
              {nebulae}
              {glow}
              {lines}
            </svg>
            {stashNodes}
            {stars}
            {halo}
            {wipNode}
            {tip ? createPortal(tip, document.body) : null}
          </div>
        </div>
      </div>
    </>
  );
}
