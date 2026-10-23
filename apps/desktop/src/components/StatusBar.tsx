import { useAppState, useStore } from '../state/context';

import { Icon } from './Icon';

const THEME_LABEL = { dark: 'Dark', light: 'Light', hc: 'High contrast' } as const;
const OPERATION = {
  merge: 'Merge in progress',
  rebase: 'Rebase in progress',
  cherryPick: 'Cherry-pick in progress',
  revert: 'Revert in progress',
  bisect: 'Bisect in progress',
} as const;

export function StatusBar() {
  const s = useAppState();
  const store = useStore();
  const L = s.lanes[s.head];
  const real = s.repo;
  const opKind = real?.operation.kind ?? 'none';
  const busy = real ? opKind !== 'none' : s.rebase !== null;
  const opText = real
    ? opKind === 'none'
      ? 'No operation in progress'
      : OPERATION[opKind]
    : s.rebase
      ? 'Rebase in progress'
      : 'No operation in progress';
  const indeterminate = s.op !== null && s.op.pct < 0;
  return (
    <div className="statusbar" role="contentinfo">
      <span style={{ display: 'flex', alignItems: 'center', gap: 5, color: 'var(--text)' }}>
        <Icon name="fork_right" size={14} />
        {real ? real.headName : L?.name}
        {L?.up || !real ? (
          <span className="mono muted">
            ↑{L?.ahead ?? 0} ↓{L?.behind ?? 0}
          </span>
        ) : null}
      </span>
      <span style={{ color: busy ? 'var(--warn)' : 'var(--muted)' }}>{opText}</span>
      {s.op ? (
        <span
          role="status"
          style={{ display: 'flex', alignItems: 'center', gap: 8, color: 'var(--text)' }}
        >
          {s.op.label}
          <span
            className={indeterminate ? 'progress indeterminate' : 'progress'}
            style={{ width: 120 }}
          >
            <span style={{ width: indeterminate ? '35%' : `${s.op.pct}%` }} />
          </span>
          {indeterminate ? null : <span className="mono">{s.op.pct}%</span>}
          {real ? null : (
            <button
              type="button"
              className="btn ghost"
              style={{ height: 18, padding: '0 6px', borderRadius: 4, fontSize: 11 }}
              onClick={store.cancelOp}
            >
              Cancel
            </button>
          )}
        </span>
      ) : null}
      <div className="flex1" />
      {real ? (
        <span className="ellipsis" title={real.path}>
          {real.path}
        </span>
      ) : (
        <>
          <span>Auto-fetch every 5 min · last {s.lastFetch}</span>
          <span>LFS · 3 objects</span>
        </>
      )}
      {real ? <span>Last fetch · {s.lastFetch}</span> : null}
      <button type="button" className="link-btn" title="Cycle theme" onClick={store.cycleTheme}>
        <Icon name="contrast" size={14} />
        {THEME_LABEL[s.theme]}
      </button>
      <button
        type="button"
        className="link-btn"
        style={{ font: '500 11px var(--mono)' }}
        onClick={store.openShortcuts}
      >
        Ctrl / shortcuts
      </button>
    </div>
  );
}
