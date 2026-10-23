import { RECENT_REPOS } from '../../data/demo';
import { useAppState, useStore } from '../../state/context';
import { Icon } from '../Icon';

/** Opening a very large repository: history streams in while the newest commits are browsable. */
export function LoadingScreen() {
  const store = useStore();
  return (
    <div className="cover" style={{ display: 'grid', placeItems: 'center', padding: 24 }}>
      <div style={{ width: 'min(520px,100%)', display: 'flex', flexDirection: 'column', gap: 16 }}>
        <span className="eyebrow">Opening ~/src/linux</span>
        <span style={{ fontSize: 22, fontWeight: 600, letterSpacing: '-.02em' }}>
          Reading a big history, progressively
        </span>
        <div
          className="progress"
          style={{ height: 6, borderRadius: 3 }}
          role="progressbar"
          aria-valuenow={34}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-label="Loading history"
        >
          <span style={{ width: '34%' }} />
        </div>
        <div
          className="muted"
          style={{ display: 'flex', justifyContent: 'space-between', font: '500 12px var(--mono)' }}
        >
          <span>412,000 of 1,268,113 commits</span>
          <span>commit-graph: present</span>
        </div>
        <div className="muted" style={{ fontSize: 13, lineHeight: 1.55, textWrap: 'pretty' }}>
          The newest 2,000 commits are already browsable — the rest keeps loading in the background.
          Nothing is blocked.
        </div>
        <div style={{ display: 'flex', gap: 8 }}>
          <button
            type="button"
            className="btn md primary"
            onClick={() => {
              store.toast('Browsing the newest 2,000 commits of linux');
            }}
          >
            Browse what&apos;s loaded
          </button>
          <button
            type="button"
            className="btn md ghost"
            onClick={() => {
              store.set({ active: 0 });
            }}
          >
            Cancel
          </button>
        </div>
      </div>
    </div>
  );
}

/** New-tab start screen: open, clone, init, recent and favourite repositories. */
export function StartScreen() {
  const s = useAppState();
  const store = useStore();
  const q = s.startQ.toLowerCase();
  const repos = RECENT_REPOS.filter((r) => !q || r.name.includes(q));
  const cards = [
    {
      icon: 'folder_open',
      title: 'Open folder',
      sub: 'Ctrl O',
      run: () => {
        store.toast('Folder picker opened — or drop a folder onto the window');
      },
    },
    {
      icon: 'download',
      title: 'Clone',
      sub: 'Ctrl Shift O',
      run: () => {
        store.openModal('clone');
      },
    },
    {
      icon: 'add_box',
      title: 'Init new',
      sub: '.gitignore · licence · README',
      run: () => {
        store.toast('Init: choose folder, .gitignore template, licence, README');
      },
    },
  ];
  return (
    <div className="cover" style={{ overflow: 'auto', padding: '56px 24px' }}>
      <div
        style={{
          maxWidth: 760,
          margin: '0 auto',
          display: 'flex',
          flexDirection: 'column',
          gap: 24,
        }}
      >
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <h1 style={{ fontSize: 28, fontWeight: 600, letterSpacing: '-.025em', margin: 0 }}>
            Open a repository
          </h1>
          <span className="muted" style={{ fontSize: 13.5 }}>
            Drop a folder anywhere on this window, or pick one below.
          </span>
        </div>
        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fit,minmax(200px,1fr))',
            gap: 10,
          }}
        >
          {cards.map((c) => (
            <button type="button" key={c.title} className="start-card" onClick={c.run}>
              <Icon name={c.icon} size={22} color="var(--accent)" />
              <span style={{ fontSize: 13.5, fontWeight: 600 }}>{c.title}</span>
              <span className="muted" style={{ font: '500 11px var(--mono)' }}>
                {c.sub}
              </span>
            </button>
          ))}
        </div>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          <div
            className="filter-box"
            style={{
              height: 36,
              borderRadius: 9,
              borderColor: 'var(--line2)',
              background: 'var(--panel)',
              padding: '0 12px',
            }}
          >
            <Icon name="search" size={18} color="var(--faint)" />
            <input
              className="bare-input"
              style={{ fontSize: 13 }}
              aria-label="Search recent and favourite repositories"
              placeholder="Search recent and favourite repositories"
              value={s.startQ}
              onChange={(e) => {
                store.set({ startQ: e.target.value });
              }}
            />
          </div>
          {repos.map((r) => (
            <button
              type="button"
              key={r.name}
              className="repo-row"
              onClick={() => {
                if (r.name === 'git-averse-demo') store.set({ active: 0 });
                else if (r.name === 'linux') store.set({ active: 1 });
                else store.toast(`Opening ${r.path}…`);
              }}
            >
              <Icon
                name={r.favourite ? 'star' : 'star_outline'}
                size={18}
                color={r.favourite ? 'var(--warn)' : 'var(--faint)'}
                fill
              />
              <span
                style={{ flex: 1, minWidth: 0, display: 'flex', flexDirection: 'column', gap: 2 }}
              >
                <span style={{ fontSize: 13.5, fontWeight: 500 }}>{r.name}</span>
                <span className="muted" style={{ font: '500 11.5px var(--mono)' }}>
                  {r.path}
                </span>
              </span>
              <span className="muted" style={{ font: '500 11.5px var(--mono)' }}>
                {r.branch}
              </span>
              <span style={{ fontSize: 12, color: 'var(--faint)', width: 90, textAlign: 'right' }}>
                {r.when}
              </span>
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
