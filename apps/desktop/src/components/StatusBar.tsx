import { useAppState, useStore } from '../state/context';

import { Icon } from './Icon';

const THEME_LABEL = { dark: 'Dark', light: 'Light', hc: 'High contrast' } as const;

export function StatusBar() {
  const s = useAppState();
  const store = useStore();
  const L = s.lanes[s.head];
  return (
    <div className="statusbar" role="contentinfo">
      <span style={{ display: 'flex', alignItems: 'center', gap: 5, color: 'var(--text)' }}>
        <Icon name="fork_right" size={14} />
        {L?.name}
        <span className="mono muted">
          ↑{L?.ahead ?? 0} ↓{L?.behind ?? 0}
        </span>
      </span>
      <span style={{ color: s.rebase ? 'var(--warn)' : 'var(--muted)' }}>
        {s.rebase ? 'Rebase in progress' : 'No operation in progress'}
      </span>
      {s.op ? (
        <span
          role="status"
          style={{ display: 'flex', alignItems: 'center', gap: 8, color: 'var(--text)' }}
        >
          {s.op.label}
          <span className="progress" style={{ width: 120 }}>
            <span style={{ width: `${s.op.pct}%` }} />
          </span>
          <span className="mono">{s.op.pct}%</span>
          <button
            type="button"
            className="btn ghost"
            style={{ height: 18, padding: '0 6px', borderRadius: 4, fontSize: 11 }}
            onClick={store.cancelOp}
          >
            Cancel
          </button>
        </span>
      ) : null}
      <div className="flex1" />
      <span>Auto-fetch every 5 min · last {s.lastFetch}</span>
      <span>LFS · 3 objects</span>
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
