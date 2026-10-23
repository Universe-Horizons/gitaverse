import { sha } from '../../data/demo';
import { LANE } from '../../data/demo';
import { laneCommits } from '../../model/graph';
import { useAppState, useStore } from '../../state/context';
import { Icon } from '../Icon';

import type { AppStore } from '../../state/store';
import type { AppState } from '../../state/types';

/** A context-menu entry, or null for a separator. */
type MenuEntry = readonly [label: string, keys: string, run: () => void] | null;

function commitMenu(s: AppState, store: AppStore, id: string): MenuEntry[] {
  const c = s.commits.find((x) => x.id === id);
  if (!c) return [];
  const head = s.lanes[s.head]?.name ?? '';
  return [
    [
      'Checkout this commit',
      '',
      () => {
        store.toast(`Checked out ${sha(id)} (detached HEAD)`, { undo: true });
      },
    ],
    [
      'Create branch here',
      'Ctrl B',
      () => {
        store.openBranchAt(id);
      },
    ],
    [
      'Create tag here',
      '',
      () => {
        store.toast('Tag dialog: lightweight or annotated');
      },
    ],
    null,
    [
      `Cherry-pick onto ${head}`,
      '',
      () => {
        store.cherryPick(id);
      },
    ],
    [
      'Revert commit',
      '',
      () => {
        store.revert(id);
      },
    ],
    [
      `Reset ${head} to here…`,
      '',
      () => {
        store.openReset(id);
      },
    ],
    null,
    [
      'Reword message',
      'R',
      () => {
        store.toast(`Inline reword opened for "${c.msg}"`);
      },
    ],
    [
      'Interactive rebase from here',
      '',
      () => {
        store.openInteractiveRebase(c.lane, c.lane === LANE.develop ? LANE.main : LANE.develop);
      },
    ],
    [
      'Drop commit',
      '',
      () => {
        store.dropCommit(id);
      },
    ],
    null,
    [
      'Copy SHA',
      'Ctrl Shift C',
      () => {
        store.copySha(id);
      },
    ],
    [
      'Create patch',
      '',
      () => {
        store.toast(`Saved ${sha(id)}.patch`);
      },
    ],
  ];
}

/** Commit menu of a real repository: only what the core does today. */
function realCommitMenu(s: AppState, store: AppStore, id: string): MenuEntry[] {
  const head = s.repo?.headName ?? '';
  return [
    [
      'Checkout this commit',
      '',
      () => {
        store.checkoutCommit(id);
      },
    ],
    [
      'Create branch here',
      'Ctrl B',
      () => {
        store.openBranchAt(id);
      },
    ],
    null,
    [
      `Cherry-pick onto ${head}`,
      '',
      () => {
        store.cherryPick(id);
      },
    ],
    [
      'Revert commit',
      '',
      () => {
        store.revert(id);
      },
    ],
    [
      `Reset ${head} to here…`,
      '',
      () => {
        store.openReset(id);
      },
    ],
    null,
    [
      'Copy SHA',
      'Ctrl Shift C',
      () => {
        store.copySha(id);
      },
    ],
  ];
}

/** Branch menu of a real repository. */
function realBranchMenu(s: AppState, store: AppStore, li: number): MenuEntry[] {
  const L = s.lanes[li];
  if (!L) return [];
  const head = s.repo?.headName ?? '';
  const isHead = li === s.head;
  const branch = L.kind === 'local' ? L.name : null;
  const entries: MenuEntry[] = [];
  if (!isHead && L.kind !== 'merged')
    entries.push([
      `Checkout ${L.name}`,
      '',
      () => {
        store.checkout(li);
      },
    ]);
  if (!isHead && L.kind !== 'merged') {
    entries.push([
      `Merge ${L.name} into ${head}`,
      '',
      () => {
        store.merge(li, s.head);
      },
    ]);
    entries.push([
      `Rebase ${head} onto ${L.name}`,
      '',
      () => {
        store.rebaseOnto(s.head, li);
      },
    ]);
  }
  if (isHead) {
    entries.push(null, ['Push', '', store.push], ['Pull', '', store.pull]);
  }
  entries.push(
    null,
    [
      s.hidden[li] ? 'Show' : 'Hide',
      '',
      () => {
        store.toggleHidden(li);
      },
    ],
    [
      'Solo',
      '',
      () => {
        store.set({ solo: li });
      },
    ],
    [
      'Copy branch name',
      '',
      () => {
        store.copyText(L.name, L.name);
      },
    ],
  );
  if (branch !== null && !isHead) {
    entries.push(null, [
      'Delete branch…',
      '',
      () => {
        store.deleteBranch(branch);
      },
    ]);
  }
  return entries;
}

function branchMenu(s: AppState, store: AppStore, li: number): MenuEntry[] {
  const L = s.lanes[li];
  if (!L) return [];
  const head = s.lanes[s.head]?.name ?? '';
  return [
    [
      `Checkout ${L.name}`,
      '',
      () => {
        store.checkout(li);
      },
    ],
    [
      `Merge into ${head}`,
      '',
      () => {
        store.merge(li, s.head);
      },
    ],
    [
      `Rebase ${L.name} onto main`,
      '',
      () => {
        store.rebaseOnto(li, LANE.main);
      },
    ],
    [
      'Interactive rebase onto develop…',
      '',
      () => {
        store.openInteractiveRebase(li, LANE.develop);
      },
    ],
    null,
    ['Push', '', store.push],
    ['Pull', '', store.pull],
    [
      'Set upstream…',
      '',
      () => {
        store.toast('Set upstream: pick remote branch');
      },
    ],
    null,
    [
      'Create pull request…',
      '',
      () => {
        store.openPullRequestForm(li);
      },
    ],
    [
      s.hidden[li] ? 'Show' : 'Hide',
      '',
      () => {
        store.toggleHidden(li);
      },
    ],
    [
      'Solo',
      '',
      () => {
        store.set({ solo: li });
      },
    ],
    [
      'Copy branch name',
      '',
      () => {
        store.toast(`Copied ${L.name}`, { icon: 'content_copy' });
      },
    ],
    null,
    [
      'Rename…',
      '',
      () => {
        store.toast('Inline rename at the lane label');
      },
    ],
    [
      'Delete branch…',
      '',
      () => {
        store.confirm({
          title: `Delete ${L.name}?`,
          body: 'Choose where to delete it. Its commits stay reachable through Undo (Ctrl+Z) for this session.',
          label: 'Delete local and remote',
          danger: true,
          run: () => {
            store.toast(`Deleted ${L.name} (local + origin)`, { undo: true });
          },
        });
      },
    ],
  ];
}

/** Right-click menu on a commit or a branch lane. */
export function ContextMenu() {
  const s = useAppState();
  const store = useStore();
  const ctx = s.ctx;
  if (!ctx) return null;
  const real = s.repo !== null;
  const entries =
    ctx.id !== undefined
      ? (real ? realCommitMenu : commitMenu)(s, store, ctx.id)
      : ctx.lane !== undefined
        ? (real ? realBranchMenu : branchMenu)(s, store, ctx.lane)
        : [];
  const commit = ctx.id !== undefined ? s.commits.find((c) => c.id === ctx.id) : undefined;
  const title = commit
    ? `${sha(commit.id)} · ${commit.msg}`
    : ctx.lane !== undefined
      ? (s.lanes[ctx.lane]?.name ?? '')
      : '';
  const x = Math.min(ctx.x, window.innerWidth - 260);
  const y = Math.min(ctx.y, window.innerHeight - 420);
  return (
    <div
      className="menu"
      role="menu"
      aria-label={title}
      style={{ position: 'fixed', left: Math.max(0, x), top: Math.max(0, y), width: 250 }}
      onClick={(e) => {
        e.stopPropagation();
      }}
    >
      <div className="menu-title ellipsis">{title}</div>
      {entries.map((m, i) =>
        m === null ? (
          <div key={`sep${i}`} className="menu-sep" role="separator" />
        ) : (
          <button
            type="button"
            role="menuitem"
            key={m[0]}
            className={/Drop|Delete|Reset/.test(m[0]) ? 'menu-item danger' : 'menu-item'}
            onClick={(e) => {
              e.stopPropagation();
              store.set({ ctx: null });
              m[2]();
            }}
          >
            <span className="flex1">{m[0]}</span>
            <span style={{ font: '500 10.5px var(--mono)', color: 'var(--faint)' }}>{m[1]}</span>
          </button>
        ),
      )}
    </div>
  );
}

/** Shown after dropping one branch lane onto another. */
export function DropMenu() {
  const s = useAppState();
  const store = useStore();
  const d = s.drop;
  if (!d) return null;
  const a = s.lanes[d.src];
  const b = s.lanes[d.dst];
  if (!a || !b) return null;
  const close = (fn: () => void) => () => {
    store.set({ drop: null });
    fn();
  };
  const rows = [
    {
      icon: 'fast_forward',
      label: `Fast-forward ${b.name} to ${a.name}`,
      sub: 'Not possible — branches have diverged',
      disabled: true,
      run: () => undefined,
    },
    {
      icon: 'call_merge',
      label: `Merge ${a.name} into ${b.name}`,
      sub: `Creates a merge commit on ${b.name}`,
      run: close(() => {
        store.merge(d.src, d.dst);
      }),
    },
    {
      icon: 'alt_route',
      label: `Rebase ${a.name} onto ${b.name}`,
      sub:
        d.src === LANE.crlf && d.dst === LANE.main
          ? 'Conflicts expected in 1 file'
          : `Replays ${laneCommits(s.commits, d.src).length} commits`,
      run: close(() => {
        store.rebaseOnto(d.src, d.dst);
      }),
    },
    {
      icon: 'reorder',
      label: `Interactive rebase ${a.name} onto ${b.name}`,
      sub: 'Pick, squash, reword, reorder',
      run: close(() => {
        store.openInteractiveRebase(d.src, d.dst);
      }),
    },
    {
      icon: 'call_merge',
      label: `Create pull request ${a.name} → ${b.name}`,
      sub: 'Opens on origin',
      run: close(() => {
        store.openPullRequestForm(d.src, d.dst);
      }),
    },
  ];
  return (
    <div
      className="menu"
      role="menu"
      aria-label={`${a.name} → ${b.name}`}
      style={{
        position: 'fixed',
        left: Math.min(d.x, window.innerWidth - 340),
        top: Math.min(d.y, window.innerHeight - 320),
        width: 330,
        borderRadius: 12,
      }}
      onClick={(e) => {
        e.stopPropagation();
      }}
    >
      <div className="menu-title" style={{ fontSize: 11.5 }}>
        {a.name} → {b.name}
      </div>
      {rows.map((r) => (
        <button
          type="button"
          role="menuitem"
          key={r.label}
          className={r.disabled ? 'menu-rich disabled' : 'menu-rich'}
          aria-disabled={r.disabled === true}
          onClick={(e) => {
            e.stopPropagation();
            r.run();
          }}
        >
          <Icon name={r.icon} size={17} color="var(--accent)" />
          <span style={{ display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0 }}>
            <span style={{ fontSize: 12.5 }}>{r.label}</span>
            <span className="sub">{r.sub}</span>
          </span>
        </button>
      ))}
    </div>
  );
}
