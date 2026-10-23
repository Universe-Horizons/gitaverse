import { useEffect, useRef } from 'react';

import { useAppState, useStore } from '../../state/context';
import { paletteResults } from '../../state/keyboard';
import { Icon } from '../Icon';

const SECTION_ICONS: Readonly<Record<string, string>> = {
  Commands: 'bolt',
  Settings: 'tune',
  Branches: 'fork_right',
  Files: 'description',
  Repositories: 'folder_open',
  Worktrees: 'account_tree',
  Profiles: 'person',
};

/** Ctrl+P: fuzzy search over commands, settings, branches, files, repositories. */
export function CommandPalette() {
  const s = useAppState();
  const store = useStore();
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    inputRef.current?.focus();
  }, []);
  const items = paletteResults(store);
  return (
    <div
      className="palette-backdrop"
      onClick={() => {
        store.set({ palette: false });
      }}
    >
      <div
        className="palette"
        role="dialog"
        aria-modal="true"
        aria-label="Command palette"
        onClick={(e) => {
          e.stopPropagation();
        }}
      >
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 10,
            padding: '0 16px',
            height: 50,
            borderBottom: '1px solid var(--line)',
          }}
        >
          <Icon name="search" size={20} color="var(--muted)" />
          <input
            ref={inputRef}
            className="bare-input"
            style={{ fontSize: 15 }}
            role="combobox"
            aria-expanded="true"
            aria-controls="palette-list"
            aria-label="Type a command, branch, file or setting"
            placeholder="Type a command, branch, file or setting"
            value={s.pq}
            onChange={(e) => {
              store.set({ pq: e.target.value, pIdx: 0 });
            }}
          />
          <span style={{ font: '500 10.5px var(--mono)', color: 'var(--faint)' }}>Esc</span>
        </div>
        <div id="palette-list" role="listbox" style={{ overflow: 'auto', padding: 6 }}>
          {items.map((it, i) => {
            const showSection = items[i - 1]?.section !== it.section;
            return (
              <div key={it.section + it.label}>
                {showSection ? <div className="palette-sec">{it.section}</div> : null}
                <div
                  role="option"
                  aria-selected={i === s.pIdx}
                  className={i === s.pIdx ? 'palette-row active' : 'palette-row'}
                  onClick={() => {
                    store.runPaletteItem(it);
                  }}
                  onMouseEnter={() => {
                    store.set({ pIdx: i });
                  }}
                >
                  <Icon name={SECTION_ICONS[it.section] ?? 'bolt'} color="var(--muted)" />
                  <span className="ellipsis" style={{ flex: 1, fontSize: 13 }}>
                    {it.label}
                  </span>
                  {it.keys ? <span className="kbd">{it.keys}</span> : null}
                </div>
              </div>
            );
          })}
          {items.length === 0 ? (
            <div className="muted" style={{ padding: 24, textAlign: 'center', fontSize: 13 }}>
              No matches
            </div>
          ) : null}
        </div>
        <div
          style={{
            display: 'flex',
            gap: 16,
            padding: '8px 16px',
            borderTop: '1px solid var(--line)',
            font: '500 10.5px var(--mono)',
            color: 'var(--faint)',
          }}
        >
          <span>↑↓ navigate</span>
          <span>↵ run</span>
          <span>Esc close</span>
        </div>
      </div>
    </div>
  );
}
