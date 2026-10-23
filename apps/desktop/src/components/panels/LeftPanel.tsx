import { LANE } from '../../data/demo';
import { headOf } from '../../model/graph';
import { useAppState, useStore } from '../../state/context';
import { Icon } from '../Icon';

import type { AppStore } from '../../state/store';
import type { AppState } from '../../state/types';

interface RowTool {
  readonly icon: string;
  readonly title: string;
  readonly color: string;
  readonly onClick: () => void;
}

interface Row {
  readonly key: string;
  readonly indent: number;
  readonly icon: string;
  readonly fill: boolean;
  readonly iconColor: string;
  readonly label: string;
  readonly bold?: boolean;
  readonly meta: string;
  readonly metaColor?: string;
  readonly dim?: boolean;
  readonly title?: string;
  readonly folder?: boolean;
  readonly tools?: readonly RowTool[];
  readonly onClick?: () => void;
  readonly onDouble?: () => void;
  readonly onEnter?: () => void;
  readonly onLeave?: () => void;
}

interface Section {
  readonly title: string;
  readonly action: string;
  readonly actionTitle: string;
  readonly onAction: () => void;
  readonly rows: readonly Row[];
}

function branchRow(s: AppState, store: AppStore, li: number, indent: number): Row {
  const L = s.lanes[li];
  if (!L)
    return { key: `b${li}`, indent, icon: '', fill: false, iconColor: '', label: '', meta: '' };
  const isHead = li === s.head;
  const hidden = s.hidden[li] === true;
  return {
    key: `b${li}`,
    indent,
    icon: isHead ? 'check_circle' : 'fiber_manual_record',
    fill: true,
    iconColor: L.color,
    label: L.name.split('/').pop() ?? L.name,
    bold: isHead,
    meta: L.up ? (L.ahead || L.behind ? `↑${L.ahead} ↓${L.behind}` : '') : 'local',
    metaColor: L.behind ? 'var(--warn)' : 'var(--muted)',
    dim: hidden,
    title: L.name + (L.conflict ? ' — conflicts with main in 1 file' : ''),
    onClick: () => {
      const hd = headOf(s.commits, li);
      if (hd) store.select(hd.id);
    },
    onDouble: () => {
      store.checkout(li);
    },
    onEnter: () => {
      store.set({ hoverLane: li });
    },
    onLeave: () => {
      store.set({ hoverLane: null });
    },
    tools: [
      {
        icon: hidden ? 'visibility_off' : 'visibility',
        title: hidden ? 'Show in graph' : 'Hide in graph',
        color: hidden ? 'var(--warn)' : 'var(--faint)',
        onClick: () => {
          store.toggleHidden(li);
        },
      },
      {
        icon: 'my_location',
        title: s.solo === li ? 'Unsolo' : 'Solo — show only this branch',
        color: s.solo === li ? 'var(--accent)' : 'var(--faint)',
        onClick: () => {
          store.toggleSolo(li);
        },
      },
    ],
  };
}

function folder(name: string, indent: number): Row {
  return {
    key: `f-${name}`,
    indent,
    icon: 'folder',
    fill: false,
    iconColor: 'var(--faint)',
    label: name,
    meta: '',
    folder: true,
  };
}

function simple(key: string, icon: string, label: string, meta: string, o: Partial<Row> = {}): Row {
  return { key, indent: 14, icon, fill: false, iconColor: 'var(--muted)', label, meta, ...o };
}

function buildSections(s: AppState, store: AppStore): Section[] {
  const lanes = s.lanes;
  const remoteBranch = (li: number): Row =>
    simple(`r${li}`, 'cloud', lanes[li]?.name ?? '', '', {
      indent: 30,
      onClick: () => {
        const id = lanes[li]?.remote;
        if (id && s.commits.some((c) => c.id === id)) store.select(id);
      },
    });
  return [
    {
      title: 'Local',
      action: 'add',
      actionTitle: 'Create branch (Ctrl+B)',
      onAction: store.newBranchHere,
      rows: [
        branchRow(s, store, LANE.develop, 14),
        branchRow(s, store, LANE.main, 14),
        folder('feature', 14),
        branchRow(s, store, LANE.minimap, 30),
        branchRow(s, store, LANE.oauth, 30),
        folder('fix', 14),
        branchRow(s, store, LANE.crlf, 30),
        folder('release', 14),
        branchRow(s, store, LANE.release, 30),
      ],
    },
    {
      title: 'Remote',
      action: 'add',
      actionTitle: 'Add remote',
      onAction: () => {
        store.toast('Add remote: paste a URL or pick a fork');
      },
      rows: [
        folder('origin', 14),
        ...[LANE.main, LANE.develop, LANE.minimap, LANE.oauth, LANE.release].map(remoteBranch),
        folder('upstream', 14),
        simple('up-main', 'cloud', 'main', '↓0', {
          indent: 30,
          onClick: () => {
            store.select('c19');
          },
        }),
      ],
    },
    {
      title: 'Pull requests',
      action: 'tune',
      actionTitle: 'Filters: Mine · All · Needs review',
      onAction: () => {
        store.toast('PR filters: Mine, All, Needs my review');
      },
      rows: [
        simple('pr42', 'call_merge', 'Add OAuth login for GitHub and GitLab', '#42', {
          iconColor: 'var(--del)',
          title: 'CI failing · 1 approval, 1 change request',
          onClick: () => {
            store.set({ rp: 'pr', rightOpen: true });
          },
        }),
        simple('pr44', 'call_merge', 'Draft: Graph minimap', '#44', {
          iconColor: 'var(--faint)',
          onClick: () => {
            store.toast('#44 is a draft by Priya Nair');
          },
        }),
      ],
    },
    {
      title: 'Tags',
      action: 'add',
      actionTitle: 'Create tag',
      onAction: () => {
        store.toast('Create tag at selected commit');
      },
      rows: ['v0.3.0-rc.1', 'v0.2.0', 'v0.1.0'].map((t) =>
        simple(`t-${t}`, 'sell', t, '', {
          onClick: () => {
            const c = s.commits.find((x) => x.tags.includes(t));
            if (c) store.select(c.id);
          },
        }),
      ),
    },
    {
      title: 'Stashes',
      action: 'inventory_2',
      actionTitle: 'Stash all changes',
      onAction: store.stash,
      rows: s.stashes.map((st, i) =>
        simple(`s${i}-${st.msg}`, 'inventory_2', st.msg, '', {
          title: `stash@{${i}}`,
          onClick: () => {
            store.select(st.base);
          },
          tools: [
            {
              icon: 'unarchive',
              title: 'Pop',
              color: 'var(--faint)',
              onClick: () => {
                store.pop(i);
              },
            },
            {
              icon: 'delete',
              title: 'Drop',
              color: 'var(--faint)',
              onClick: () => {
                store.dropStash(i);
              },
            },
          ],
        }),
      ),
    },
    {
      title: 'Worktrees',
      action: 'add',
      actionTitle: 'Create worktree',
      onAction: () => {
        store.toast('Create worktree from a branch');
      },
      rows: [
        simple('wt', 'account_tree', '../git-averse-demo-oauth', 'oauth-login', {
          onDouble: () => {
            store.toast('Opened worktree in a new tab');
          },
        }),
      ],
    },
    {
      title: 'Submodules',
      action: 'add',
      actionTitle: 'Add submodule',
      onAction: () => {
        store.toast('Add submodule');
      },
      rows: [simple('sm', 'widgets', 'vendor/git-fixtures', 'a41c2e0')],
    },
  ];
}

/** Rows of branch names grouped by their folder prefix (`feature/x` under `feature`). */
function grouped<T extends { readonly name: string }>(
  items: readonly T[],
  row: (item: T, label: string, indent: number) => Row,
  base = 14,
): Row[] {
  const out: Row[] = [];
  const folders = new Map<string, T[]>();
  for (const it of items) {
    const i = it.name.lastIndexOf('/');
    const dir = i < 0 ? '' : it.name.slice(0, i);
    folders.set(dir, [...(folders.get(dir) ?? []), it]);
  }
  for (const it of folders.get('') ?? []) out.push(row(it, it.name, base));
  for (const [dir, list] of [...folders].sort(([a], [b]) => a.localeCompare(b))) {
    if (!dir) continue;
    out.push(folder(dir, base));
    for (const it of list) out.push(row(it, it.name.slice(dir.length + 1), base + 16));
  }
  return out;
}

/** The sections of a real repository: its branches, remotes, tags and stashes. */
function buildRealSections(s: AppState, store: AppStore): Section[] {
  const repo = s.repo;
  if (!repo) return [];
  const known = new Set(s.commits.map((c) => c.id));
  const selectAt = (at: string): void => {
    if (known.has(at)) store.select(at);
    else
      store.toast('That commit is older than the loaded history — use "Load older".', {
        icon: 'history',
      });
  };
  const local = grouped(repo.branches, (b, label, indent) => {
    const lane = b.lane === null ? undefined : s.lanes[b.lane];
    const li = b.lane;
    const hidden = li !== null && s.hidden[li] === true;
    return {
      key: `b:${b.name}`,
      indent,
      icon: b.current ? 'check_circle' : 'fiber_manual_record',
      fill: true,
      iconColor: lane?.color ?? 'var(--faint)',
      label,
      bold: b.current,
      meta: b.upstream ? (b.ahead || b.behind ? `↑${b.ahead} ↓${b.behind}` : '') : 'local',
      metaColor: b.behind ? 'var(--warn)' : 'var(--muted)',
      dim: hidden,
      title: b.upstream ? `${b.name} → ${b.upstream}` : `${b.name} (no upstream)`,
      onClick: () => {
        selectAt(b.at);
      },
      onDouble: () => {
        if (!b.current) store.checkoutBranch(b.name);
      },
      ...(li === null
        ? {}
        : {
            onEnter: () => {
              store.set({ hoverLane: li });
            },
            onLeave: () => {
              store.set({ hoverLane: null });
            },
            tools: [
              {
                icon: hidden ? 'visibility_off' : 'visibility',
                title: hidden ? 'Show in graph' : 'Hide in graph',
                color: hidden ? 'var(--warn)' : 'var(--faint)',
                onClick: () => {
                  store.toggleHidden(li);
                },
              },
              {
                icon: 'my_location',
                title: s.solo === li ? 'Unsolo' : 'Solo — show only this branch',
                color: s.solo === li ? 'var(--accent)' : 'var(--faint)',
                onClick: () => {
                  store.toggleSolo(li);
                },
              },
            ],
          }),
    };
  });
  const remotes: Row[] = [];
  for (const r of repo.remotes) {
    remotes.push(folder(r.remote, 14));
    const branches = r.branches.map((b) => ({ ...b, name: b.name.slice(r.remote.length + 1) }));
    remotes.push(
      ...grouped(
        branches,
        (b, label, indent) =>
          simple(`r:${r.remote}/${b.name}`, 'cloud', label, '', {
            indent,
            title: `${r.remote}/${b.name} · double-click to check out`,
            onClick: () => {
              selectAt(b.at);
            },
            onDouble: () => {
              store.checkoutBranch(b.name);
            },
          }),
        30,
      ),
    );
  }
  return [
    {
      title: 'Local',
      action: 'add',
      actionTitle: 'Create branch (Ctrl+B)',
      onAction: store.newBranchHere,
      rows: local,
    },
    {
      title: 'Remote',
      action: 'sync',
      actionTitle: 'Fetch all remotes',
      onAction: store.fetch,
      rows: remotes,
    },
    {
      title: 'Pull requests',
      action: 'link',
      actionTitle: 'Connect a hosting account',
      onAction: () => {
        store.toast(
          "Pull requests need a GitHub, GitLab or Bitbucket account; connecting one isn't available yet.",
          {
            icon: 'construction',
          },
        );
      },
      rows: [],
    },
    {
      title: 'Tags',
      action: 'sell',
      actionTitle: 'Tags',
      onAction: () => {
        store.toast('Create a tag from a commit’s right-click menu.', { icon: 'info' });
      },
      rows: [...repo.tags]
        .sort((a, b) => b.name.localeCompare(a.name, undefined, { numeric: true }))
        .map((tg) =>
          simple(`t:${tg.name}`, 'sell', tg.name, '', {
            onClick: () => {
              selectAt(tg.at);
            },
          }),
        ),
    },
    {
      title: 'Stashes',
      action: 'inventory_2',
      actionTitle: 'Stash all changes',
      onAction: store.stash,
      rows: s.stashes.map((st, i) =>
        simple(`s${i}-${st.msg}`, 'inventory_2', st.msg, '', {
          title: `stash@{${i}}`,
          onClick: () => {
            selectAt(st.base);
          },
          tools: [
            {
              icon: 'unarchive',
              title: 'Pop',
              color: 'var(--faint)',
              onClick: () => {
                store.pop(i);
              },
            },
            {
              icon: 'delete',
              title: 'Drop',
              color: 'var(--faint)',
              onClick: () => {
                store.dropStash(i);
              },
            },
          ],
        }),
      ),
    },
  ];
}

function TreeRow({ r }: { r: Row }) {
  return (
    <div
      className="tree-row"
      role="treeitem"
      tabIndex={r.folder ? -1 : 0}
      title={r.title ?? r.label}
      style={{ paddingLeft: r.indent, opacity: r.dim ? 0.45 : 1 }}
      onClick={r.onClick}
      onDoubleClick={r.onDouble}
      onMouseEnter={r.onEnter}
      onMouseLeave={r.onLeave}
      onKeyDown={(e) => {
        if (e.key === 'Enter') r.onClick?.();
      }}
    >
      <Icon name={r.icon} size={15} color={r.iconColor} fill={r.fill} />
      <span
        className="ellipsis"
        style={{ flex: 1, fontSize: 12.5, fontWeight: r.bold ? 600 : 400 }}
      >
        {r.label}
      </span>
      <span
        style={{
          font: '500 10.5px var(--mono)',
          color: r.metaColor ?? 'var(--muted)',
          whiteSpace: 'nowrap',
        }}
      >
        {r.meta}
      </span>
      {r.tools?.map((t) => (
        <button
          type="button"
          key={t.icon + t.title}
          className="icon-btn"
          title={t.title}
          aria-label={`${t.title}: ${r.label}`}
          style={{ color: t.color }}
          onClick={(e) => {
            e.stopPropagation();
            t.onClick();
          }}
        >
          {t.icon}
        </button>
      ))}
    </div>
  );
}

export function LeftPanel() {
  const s = useAppState();
  const store = useStore();
  const fl = s.filter.toLowerCase();
  const sections = s.repo ? buildRealSections(s, store) : buildSections(s, store);
  return (
    <aside className="side left" aria-label="Branches and references">
      <div style={{ padding: '10px 10px 6px' }}>
        <div className="filter-box">
          <Icon name="filter_list" color="var(--faint)" />
          <input
            className="bare-input"
            aria-label="Filter branches, tags and stashes"
            value={s.filter}
            placeholder="Filter  (Ctrl+Alt+F)"
            onChange={(e) => {
              store.set({ filter: e.target.value });
            }}
          />
        </div>
      </div>
      <div role="tree" style={{ flex: 1, minHeight: 0, overflow: 'auto', padding: '0 6px 12px' }}>
        {sections.map((sec) => {
          const open = !s.collapsed[sec.title];
          const rows = fl ? sec.rows.filter((r) => r.label.toLowerCase().includes(fl)) : sec.rows;
          return (
            <div key={sec.title} style={{ marginTop: 6 }}>
              <div
                className="sec-head"
                role="button"
                tabIndex={0}
                aria-expanded={open}
                onClick={() => {
                  store.set({ collapsed: { ...s.collapsed, [sec.title]: open } });
                }}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ')
                    store.set({ collapsed: { ...s.collapsed, [sec.title]: open } });
                }}
              >
                <Icon name={open ? 'expand_more' : 'chevron_right'} />
                <span className="sec-title">{sec.title}</span>
                <span style={{ font: '11px var(--mono)', color: 'var(--faint)' }}>
                  {sec.rows.filter((r) => !r.folder).length}
                </span>
                <div className="flex1" />
                <button
                  type="button"
                  className="icon-btn"
                  style={{ fontSize: 16 }}
                  title={sec.actionTitle}
                  aria-label={sec.actionTitle}
                  onClick={(e) => {
                    e.stopPropagation();
                    sec.onAction();
                  }}
                >
                  {sec.action}
                </button>
              </div>
              {open ? rows.map((r) => <TreeRow key={r.key} r={r} />) : null}
            </div>
          );
        })}
      </div>
    </aside>
  );
}
