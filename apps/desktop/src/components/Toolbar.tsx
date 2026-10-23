import { useAppState, useStore } from '../state/context';

import { Icon } from './Icon';

import type { PullMode } from '../state/types';

const PULL_MODES: readonly (readonly [PullMode, string, string])[] = [
  ['ff', 'Fast-forward if possible', 'Falls back to a merge commit'],
  ['ffonly', 'Fast-forward only', 'Refuses if the branches diverged'],
  ['rebase', 'Rebase', 'Replays your commits on top · autostash'],
];

const PULL_TITLES: Readonly<Record<PullMode, string>> = {
  ff: 'fast-forward if possible',
  ffonly: 'fast-forward only',
  rebase: 'rebase with autostash',
};

function ToolButton({
  icon,
  label,
  title,
  onClick,
  count,
  off = false,
}: {
  icon: string;
  label: string;
  title: string;
  onClick: () => void;
  count?: string;
  off?: boolean;
}) {
  return (
    <button
      type="button"
      className={off ? 'tb-btn off' : 'tb-btn'}
      title={title}
      aria-label={label}
      onClick={onClick}
    >
      <Icon name={icon} size={18} />
      <span className="nh">{label}</span>
      {count ? <span className="tb-count">{count}</span> : null}
    </button>
  );
}

export function Toolbar() {
  const s = useAppState();
  const store = useStore();
  const L = s.lanes[s.head];
  const lastHist = s.hist[s.hist.length - 1];
  const lastFut = s.fut[s.fut.length - 1];
  return (
    <div className="bar toolbar" role="toolbar" aria-label="Repository actions">
      <ToolButton
        icon="undo"
        label="Undo"
        title={lastHist ? `Undo: ${lastHist.label} (Ctrl+Z)` : 'Nothing to undo'}
        off={!lastHist}
        onClick={store.undo}
      />
      <ToolButton
        icon="redo"
        label="Redo"
        title={lastFut ? `Redo: ${lastFut.label} (Ctrl+Shift+Z)` : 'Nothing to redo'}
        off={!lastFut}
        onClick={store.redo}
      />
      <div className="tb-sep" />
      <ToolButton
        icon="sync"
        label="Fetch"
        title="Fetch all remotes (Ctrl+Shift+F)"
        onClick={store.fetch}
      />
      <div className="split-btn">
        <ToolButton
          icon="south"
          label="Pull"
          title={`Pull · ${PULL_TITLES[s.pullMode]}`}
          count={L?.behind ? `↓${L.behind}` : ''}
          onClick={store.pull}
        />
        <button
          type="button"
          className="split-caret"
          title="Pull options"
          aria-label="Pull options"
          aria-expanded={s.pullMenu}
          onClick={(e) => {
            e.stopPropagation();
            store.set({ pullMenu: !s.pullMenu });
          }}
        >
          expand_more
        </button>
        {s.pullMenu ? (
          <div
            className="menu"
            role="menu"
            style={{ position: 'absolute', top: 36, left: 0, zIndex: 40, width: 280 }}
            onClick={(e) => {
              e.stopPropagation();
            }}
          >
            {PULL_MODES.map(([mode, label, sub]) => (
              <button
                type="button"
                role="menuitemradio"
                aria-checked={s.pullMode === mode}
                key={mode}
                className="menu-rich"
                onClick={() => {
                  store.setPullMode(mode, label);
                }}
              >
                <Icon
                  name={s.pullMode === mode ? 'check' : ''}
                  color="var(--accent)"
                  style={{ width: 16 }}
                />
                <span style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                  <span style={{ fontSize: 12.5 }}>{label}</span>
                  <span className="sub">{sub}</span>
                </span>
              </button>
            ))}
          </div>
        ) : null}
      </div>
      <ToolButton
        icon="north"
        label="Push"
        title="Push (Ctrl+Shift+P)"
        count={L?.ahead ? `↑${L.ahead}` : ''}
        onClick={store.push}
      />
      <div className="tb-sep" />
      <ToolButton
        icon="fork_right"
        label="Branch"
        title="Create branch (Ctrl+B)"
        onClick={store.newBranchHere}
      />
      <ToolButton
        icon="inventory_2"
        label="Stash"
        title="Stash all changes"
        onClick={store.stash}
      />
      <ToolButton icon="unarchive" label="Pop" title="Pop latest stash" onClick={store.popTop} />
      <div className="tb-sep" />
      <ToolButton
        icon="terminal"
        label="Terminal"
        title="Open in terminal (Ctrl+`)"
        onClick={store.openTerminal}
      />
      <div className="flex1" />
      <button
        type="button"
        className="palette-trigger"
        onClick={(e) => {
          e.stopPropagation();
          store.openPalette();
        }}
      >
        <Icon name="search" size={17} />
        <span className="nh ellipsis" style={{ flex: 1, textAlign: 'left' }}>
          Run a command, find a branch or file
        </span>
        <span className="flex1" />
        <span className="kbd">Ctrl P</span>
      </button>
    </div>
  );
}
