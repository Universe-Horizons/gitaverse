import { MERGE, sha } from '../../data/demo';
import { isConflict, mergeOutput, takeAll, unresolvedCount } from '../../model/merge';
import { useAppState, useStore } from '../../state/context';

import type { MergeConflict } from '../../model/types';

type Side = 'cur' | 'base' | 'inc';

const OURS = 'main';
const THEIRS = 'fix/crlf-diff';

/** 3-pane merge tool for the conflicted file of the scripted rebase (src/diff/eol.ts). */
export function MergeTool() {
  const s = useAppState();
  const store = useStore();
  const mc = s.mc;
  const unresolved = unresolvedCount(MERGE, mc);
  const allChosen = unresolved === 0;
  const panes: { side: Side; title: string; sub: string; color: string }[] = [
    { side: 'cur', title: 'Current', sub: `${OURS} · 41c08e2`, color: '#56B4E9' },
    ...(s.showBase
      ? [
          {
            side: 'base' as const,
            title: 'Base',
            sub: `merge-base · ${sha('c12')}`,
            color: 'var(--line2)',
          },
        ]
      : []),
    { side: 'inc', title: 'Incoming', sub: `${THEIRS} · ${sha('c26')}`, color: '#7FA7FF' },
  ];
  const toggle = (id: MergeConflict['id'], side: 'c' | 'i'): void => {
    store.set((x) => ({ mc: { ...x.mc, [id]: { ...x.mc[id], [side]: !x.mc[id][side] } } }));
  };
  const out = mergeOutput(MERGE, mc, OURS, THEIRS);
  return (
    <>
      <div className="pane-head">
        <span className="badge" style={{ background: 'var(--delBg)', color: 'var(--del)' }}>
          !
        </span>
        <span style={{ font: '500 12.5px var(--mono)' }}>
          <span className="faint">src/diff/</span>eol.ts
        </span>
        <span className="muted" style={{ fontSize: 11.5 }}>
          {unresolved ? `${unresolved} of 2 conflicts unresolved` : 'All conflicts resolved'}
        </span>
        <div className="flex1" />
        <button
          type="button"
          className="chip-btn"
          aria-pressed={s.showBase}
          style={{ background: s.showBase ? 'var(--accentSoft)' : 'transparent' }}
          onClick={() => {
            store.set({ showBase: !s.showBase });
          }}
        >
          Show base
        </button>
        <button
          type="button"
          className="chip-btn"
          onClick={() => {
            store.set({ mc: takeAll('c') });
          }}
        >
          Take {OURS}
        </button>
        <button
          type="button"
          className="chip-btn"
          onClick={() => {
            store.set({ mc: takeAll('i') });
          }}
        >
          Take {THEIRS}
        </button>
        <button
          type="button"
          className={allChosen ? 'btn primary' : 'btn disabled'}
          aria-disabled={!allChosen}
          onClick={store.markResolved}
        >
          <span className="ms" style={{ fontSize: 15 }} aria-hidden="true">
            check
          </span>
          Mark resolved
        </button>
        <button
          type="button"
          className="icon-btn"
          title="Close (Esc)"
          aria-label="Close merge tool"
          style={{ width: 28, height: 28, fontSize: 18, color: 'var(--muted)' }}
          onClick={() => {
            store.set({ bottom: 'diff' });
          }}
        >
          close
        </button>
      </div>
      <div className="merge-grid">
        <div
          className="merge-panes"
          style={{ gridTemplateColumns: `repeat(${panes.length},minmax(0,1fr))` }}
        >
          {panes.map((p) => {
            return (
              <div key={p.side} className="merge-pane">
                <div className="merge-pane-head">
                  <span style={{ width: 8, height: 8, borderRadius: '50%', background: p.color }} />
                  <span style={{ fontWeight: 600 }}>{p.title}</span>
                  <span style={{ font: '11px var(--mono)', color: 'var(--muted)' }}>{p.sub}</span>
                </div>
                <div className="merge-code">
                  {MERGE.map((b, bi) => {
                    if (!isConflict(b)) {
                      return (
                        <div key={bi}>
                          {b.ctx.map((t, i) => (
                            <div key={i} className="merge-line">
                              {t}
                            </div>
                          ))}
                        </div>
                      );
                    }
                    const conflictNo = MERGE.slice(0, bi + 1).filter(isConflict).length;
                    const key = p.side === 'cur' ? 'c' : 'i';
                    return (
                      <div
                        key={bi}
                        style={{
                          background:
                            p.side === 'base'
                              ? 'var(--surface)'
                              : p.side === 'cur'
                                ? 'var(--oursBg)'
                                : 'var(--theirsBg)',
                          borderLeft: `3px solid ${p.side === 'base' ? 'var(--line2)' : p.color}`,
                          margin: '4px 0',
                        }}
                      >
                        {p.side !== 'base' ? (
                          <label
                            className="check"
                            style={{
                              padding: '4px 10px',
                              font: '12px var(--sans)',
                              color: 'var(--muted)',
                              gap: 8,
                            }}
                          >
                            <input
                              type="checkbox"
                              checked={mc[b.id][key]}
                              onChange={() => {
                                toggle(b.id, key);
                              }}
                            />
                            {p.side === 'cur' ? `Take ${OURS}` : `Take ${THEIRS}`} · conflict{' '}
                            {conflictNo} of 2
                          </label>
                        ) : null}
                        {b[p.side].map((t, i) => (
                          <div key={i} className="merge-line">
                            {t}
                          </div>
                        ))}
                      </div>
                    );
                  })}
                </div>
              </div>
            );
          })}
        </div>
        <div style={{ minHeight: 0, display: 'flex', flexDirection: 'column' }}>
          <div className="merge-pane-head">
            <span
              className="ms"
              style={{ fontSize: 15, color: 'var(--accent)' }}
              aria-hidden="true"
            >
              edit
            </span>
            <span style={{ fontWeight: 600 }}>Output</span>
            <span className="muted">editable · ticks above choose what lands here</span>
          </div>
          <div className="merge-code" aria-label="Merge result">
            {out.map((o, i) => (
              <div
                key={i}
                style={{
                  display: 'flex',
                  background:
                    o.kind === 'taken'
                      ? 'var(--accentSoft)'
                      : o.kind === 'context'
                        ? 'transparent'
                        : 'var(--delBg)',
                }}
              >
                <span
                  style={{
                    flex: 'none',
                    width: 44,
                    textAlign: 'right',
                    paddingRight: 10,
                    color: 'var(--faint)',
                  }}
                >
                  {o.n ?? ''}
                </span>
                <span
                  style={{
                    whiteSpace: 'pre',
                    color:
                      o.kind === 'marker'
                        ? 'var(--del)'
                        : o.kind === 'conflict'
                          ? 'var(--muted)'
                          : 'var(--text)',
                  }}
                >
                  {o.t}
                </span>
              </div>
            ))}
          </div>
        </div>
      </div>
    </>
  );
}
