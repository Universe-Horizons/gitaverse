import { useAppState, useStore } from '../state/context';

import { Avatar, Icon } from './Icon';

const TAB_DOT = { repo: '#2BB589', loading: 'var(--warn)', start: 'var(--faint)' } as const;

export function TitleBar() {
  const s = useAppState();
  const store = useStore();
  return (
    <div className="bar titlebar">
      <div className="brand">
        <div className="brand-mark">ga</div>
        <span className="brand-name">Git-Averse</span>
      </div>
      <div
        role="tablist"
        aria-label="Repositories"
        style={{ display: 'flex', gap: 2, minWidth: 0 }}
      >
        {s.tabs.map((t, i) => (
          <div
            key={`${t.name}-${i}`}
            role="tab"
            tabIndex={0}
            aria-selected={i === s.active}
            className={i === s.active ? 'tab active' : 'tab'}
            title={t.kind === 'repo' ? `~/code/${t.name}` : t.name}
            onClick={() => {
              store.set({ active: i });
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') store.set({ active: i });
            }}
          >
            <span className="tab-dot" style={{ background: TAB_DOT[t.kind] }} />
            <span style={{ whiteSpace: 'nowrap' }}>{t.name}</span>
            <span className="tab-key">{i < 9 ? `Ctrl ${i + 1}` : ''}</span>
            <button
              type="button"
              className="icon-btn"
              aria-label={`Close ${t.name}`}
              onClick={(e) => {
                e.stopPropagation();
                store.closeTab(i);
              }}
            >
              close
            </button>
          </div>
        ))}
      </div>
      <button
        type="button"
        className="icon-btn"
        title="New tab (Ctrl+T)"
        aria-label="New tab"
        style={{
          alignSelf: 'center',
          marginLeft: 4,
          width: 26,
          height: 26,
          fontSize: 18,
          color: 'var(--muted)',
        }}
        onClick={store.newTab}
      >
        add
      </button>
      <div className="flex1" />
      <button type="button" className="profile-btn" onClick={store.openShortcuts}>
        <Avatar initials="AR" color="#B9A6FF" size={20} fontSize={9} />
        <span>Ana · Personal</span>
        <Icon name="expand_more" color="var(--muted)" />
      </button>
    </div>
  );
}
