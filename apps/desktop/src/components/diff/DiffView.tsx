import { diffFor, sha } from '../../data/demo';
import { lineSegments, splitRows, wordHighlights } from '../../model/diff';
import { useAppState, useStore } from '../../state/context';
import { Icon, PathLabel, StatusBadge } from '../Icon';

import type { DiffLine, Hunk, Segment } from '../../model/types';

function Segs({ segs }: { segs: readonly Segment[] }) {
  return (
    <>
      {segs.map((sg, i) => (
        <span key={i} className="seg-run" style={{ color: sg.c, background: sg.bg }}>
          {sg.t}
        </span>
      ))}
    </>
  );
}

const lineBg = (l: DiffLine | undefined): string =>
  l?.[0] === '+' ? 'var(--addBg)' : l?.[0] === '-' ? 'var(--delBg)' : 'transparent';

export function DiffView() {
  const s = useAppState();
  const store = useStore();
  const f = s.selFile;
  if (!f) {
    return (
      <div className="empty-state">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6, alignItems: 'center' }}>
          <Icon name="difference" size={28} color="var(--faint)" />
          Select a file to see its changes
          <span style={{ font: '11px var(--mono)', color: 'var(--faint)' }}>
            J / K moves between lanes · H / L through time
          </span>
        </div>
      </div>
    );
  }
  const isWip = f.src === 'wip';
  const real = s.repo !== null;
  const stagedSide = f.area === 'staged';
  const staged = s.hunkStaged[f.p] ?? {};
  // Real repositories show the diff the core loaded; the demo builds its sample diff.
  const hunks: readonly Hunk[] = real ? (s.diff?.data?.hunks ?? []) : diffFor(f.p, f.s);
  const diffNote = real
    ? s.diff?.loading
      ? 'Loading…'
      : (s.diff?.error ?? s.diff?.data?.note ?? (hunks.length === 0 ? 'No changes to show' : null))
    : null;
  const lineSel = Object.keys(s.selLines).length;
  return (
    <>
      <div className="pane-head">
        <StatusBadge status={f.s} />
        <span className="ellipsis" style={{ font: '500 12.5px var(--mono)' }}>
          <PathLabel path={f.p} />
        </span>
        <span className="nh muted" style={{ fontSize: 11.5 }}>
          {isWip
            ? real
              ? stagedSide
                ? 'staged · index vs HEAD'
                : 'unstaged · working copy vs index'
              : 'working copy vs HEAD'
            : s.sel !== 'WIP'
              ? `in ${sha(s.sel)}`
              : ''}
        </span>
        <div className="flex1" />
        <div className="seg" role="group" aria-label="Diff layout">
          {(['unified', 'split'] as const).map((m) => (
            <button
              type="button"
              key={m}
              className={s.diffMode === m ? 'seg-btn on' : 'seg-btn'}
              style={{ height: 24, padding: '0 10px', fontSize: 12 }}
              aria-pressed={s.diffMode === m}
              onClick={() => {
                store.set({ diffMode: m });
              }}
            >
              {m === 'unified' ? 'Unified' : 'Split'}
            </button>
          ))}
        </div>
        <button
          type="button"
          className="chip-btn"
          title="Ignore whitespace"
          aria-pressed={s.ws}
          style={{
            padding: '0 9px',
            font: '500 11.5px var(--mono)',
            background: s.ws ? 'var(--accentSoft)' : 'transparent',
          }}
          onClick={() => {
            store.set({ ws: !s.ws });
          }}
        >
          ␣ ws
        </button>
        <button
          type="button"
          className="chip-btn"
          title="File history (Ctrl+Shift+H)"
          style={{ padding: '0 9px' }}
          onClick={() => {
            store.toast(`File history for ${f.p} — 14 commits, follows renames`);
          }}
        >
          <Icon name="history" size={15} />
          <span className="nh">History</span>
        </button>
        <button
          type="button"
          className="chip-btn"
          title="Open in external diff tool"
          style={{ padding: '0 9px' }}
          onClick={() => {
            store.toast('Opened in Meld');
          }}
        >
          <Icon name="open_in_new" size={15} />
          <span className="nh">Meld</span>
        </button>
      </div>
      <div className="code" role="region" aria-label={`Changes in ${f.p}`}>
        {diffNote ? (
          <div
            className="muted"
            style={{ padding: '18px 16px', fontFamily: 'var(--sans)', fontSize: 12.5 }}
          >
            {diffNote}
          </div>
        ) : null}
        {hunks.map((hk, hi) => {
          const hl = wordHighlights(hk.lines);
          const segs = (i: number): Segment[] => {
            const l = hk.lines[i];
            return l ? lineSegments(l, hl.get(i)) : [];
          };
          const isStaged = real ? stagedSide : staged[hi] === true;
          return (
            <div key={`${hi}:${hk.h}`}>
              <div className="hunk-head">
                <span className="muted" style={{ fontSize: 11.5, whiteSpace: 'nowrap' }}>
                  {hk.h}
                </span>
                <div className="flex1" />
                {isWip ? (
                  <>
                    {real && stagedSide ? null : (
                      <button
                        type="button"
                        className="btn sm ghost"
                        style={{ font: '12px var(--sans)', color: 'var(--muted)' }}
                        onClick={() => {
                          store.discardHunk(hi);
                        }}
                      >
                        Discard hunk
                      </button>
                    )}
                    <button
                      type="button"
                      className={isStaged ? 'btn sm' : 'btn sm primary'}
                      style={{ font: '600 12px var(--sans)' }}
                      onClick={() => {
                        store.stageHunk(hi);
                      }}
                    >
                      {isStaged ? 'Unstage hunk' : 'Stage hunk'}
                    </button>
                  </>
                ) : null}
              </div>
              {s.diffMode === 'unified'
                ? hk.lines.map((ln, i) => {
                    const key = `${hi}:${i}`;
                    const selectable = isWip && ln[0] !== ' ';
                    const cls = [
                      'dl',
                      selectable ? 'selectable' : '',
                      s.selLines[key] ? 'selected' : '',
                    ].join(' ');
                    return (
                      <div
                        key={key}
                        className={cls}
                        style={{ background: lineBg(ln) }}
                        onClick={
                          selectable
                            ? () => {
                                store.toggleLine(key);
                              }
                            : undefined
                        }
                      >
                        <span className="ln">{ln[1] ?? ''}</span>
                        <span className="ln sep">{ln[2] ?? ''}</span>
                        <span
                          className="sign"
                          style={{ color: ln[0] === '+' ? 'var(--add)' : 'var(--del)' }}
                        >
                          {ln[0] === ' ' ? '' : ln[0]}
                        </span>
                        <span className="src">
                          <Segs segs={segs(i)} />
                        </span>
                      </div>
                    );
                  })
                : splitRows(hk.lines).map((rw, i) => {
                    const left = rw.left !== null ? hk.lines[rw.left] : undefined;
                    const right = rw.right !== null ? hk.lines[rw.right] : undefined;
                    const ctx = left?.[0] === ' ';
                    return (
                      <div key={i} className="split-row">
                        <div
                          className="split-cell left"
                          style={{
                            background: ctx
                              ? 'transparent'
                              : left
                                ? 'var(--delBg)'
                                : 'var(--surface)',
                          }}
                        >
                          <span className="ln">{left?.[1] ?? ''}</span>
                          <span className="src" style={{ paddingLeft: 8 }}>
                            {rw.left !== null ? <Segs segs={segs(rw.left)} /> : null}
                          </span>
                        </div>
                        <div
                          className="split-cell"
                          style={{
                            background: ctx
                              ? 'transparent'
                              : right
                                ? 'var(--addBg)'
                                : 'var(--surface)',
                          }}
                        >
                          <span className="ln">{right?.[2] ?? ''}</span>
                          <span className="src" style={{ paddingLeft: 8 }}>
                            {rw.right !== null ? <Segs segs={segs(rw.right)} /> : null}
                          </span>
                        </div>
                      </div>
                    );
                  })}
            </div>
          );
        })}
      </div>
      {lineSel ? (
        <div className="floating-bar">
          <span className="muted" style={{ fontSize: 12 }}>
            {lineSel} lines selected
          </span>
          <button
            type="button"
            className="btn ghost"
            style={{ height: 26, borderRadius: 6 }}
            onClick={() => {
              store.set({ selLines: {} });
            }}
          >
            Clear
          </button>
          <button
            type="button"
            className="btn primary"
            style={{ height: 26, borderRadius: 6 }}
            onClick={store.stageLines}
          >
            Stage lines
          </button>
        </div>
      ) : null}
    </>
  );
}
