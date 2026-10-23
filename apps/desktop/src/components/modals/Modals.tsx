import { useRef, useState, type ReactNode } from 'react';

import { LANE, sha } from '../../data/demo';
import { headOf, laneCommits } from '../../model/graph';
import { moveItem, planRebase, REBASE_ACTIONS, type RebaseAction } from '../../model/rebase';
import { useAppState, useStore } from '../../state/context';
import { Icon } from '../Icon';

import type { CloneForm, ResetMode } from '../../state/types';

function UndoHint({ text = 'Undoable with Ctrl+Z' }: { text?: string }) {
  return (
    <div className="undo-hint">
      <Icon name="undo" size={15} />
      {text}
    </div>
  );
}

function Actions({ children }: { children: ReactNode }) {
  return <div className="modal-actions">{children}</div>;
}

function CancelButton() {
  const store = useStore();
  return (
    <button type="button" className="btn md ghost" onClick={store.closeModal}>
      Cancel
    </button>
  );
}

function CloseX({ label }: { label: string }) {
  const store = useStore();
  return (
    <button
      type="button"
      className="icon-btn"
      aria-label={`Close ${label}`}
      style={{ fontSize: 18, color: 'var(--muted)' }}
      onClick={store.closeModal}
    >
      close
    </button>
  );
}

function ConfirmDialog() {
  const s = useAppState();
  const store = useStore();
  const cf = s.confirm;
  if (!cf) return null;
  return (
    <div className="modal-body" style={{ width: 440 }}>
      <span className="modal-title" id="modal-title">
        {cf.title}
      </span>
      <span className="modal-text">{cf.body}</span>
      <UndoHint />
      <Actions>
        <CancelButton />
        <button
          type="button"
          className={cf.danger ? 'btn md danger' : 'btn md primary'}
          onClick={store.runConfirm}
        >
          {cf.label}
        </button>
      </Actions>
    </div>
  );
}

const ACTION_COLORS: Readonly<Record<RebaseAction, string>> = {
  pick: 'var(--text)',
  reword: 'var(--accent)',
  squash: 'var(--warn)',
  fixup: 'var(--warn)',
  edit: '#56B4E9',
  drop: 'var(--del)',
};

function InteractiveRebaseDialog() {
  const s = useAppState();
  const store = useStore();
  const dragFrom = useRef<number | null>(null);
  const lane = s.lanes[s.irLane];
  const onto = s.lanes[s.irOnto];
  const ontoHead = headOf(s.commits, s.irOnto);
  const plan = planRebase(s.ir);
  const laneColor = lane?.color ?? 'var(--accent)';
  return (
    <div style={{ width: 880, maxWidth: '100%', display: 'flex', flexDirection: 'column' }}>
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 10,
          padding: '16px 20px',
          borderBottom: '1px solid var(--line)',
        }}
      >
        <Icon name="reorder" size={20} color="var(--accent)" />
        <span id="modal-title" style={{ fontSize: 15, fontWeight: 600, flex: 1 }}>
          Interactive rebase {lane?.name} onto {onto?.name}
        </span>
        <CloseX label="interactive rebase" />
      </div>
      <div style={{ display: 'grid', gridTemplateColumns: 'minmax(0,1.25fr) minmax(0,1fr)' }}>
        <div
          style={{
            padding: '16px 20px',
            display: 'flex',
            flexDirection: 'column',
            gap: 6,
            borderRight: '1px solid var(--line)',
          }}
        >
          <span className="eyebrow" style={{ marginBottom: 4 }}>
            Oldest first · drag to reorder
          </span>
          {s.ir.map((r, i) => (
            <div
              key={r.id}
              className={i === s.irFocus ? 'ir-row focus' : 'ir-row'}
              draggable
              style={{ opacity: r.action === 'drop' ? 0.5 : 1 }}
              onDragStart={(e) => {
                e.dataTransfer.setData('text/plain', String(i));
                dragFrom.current = i;
              }}
              onDragOver={(e) => {
                e.preventDefault();
              }}
              onDrop={(e) => {
                e.preventDefault();
                const from = dragFrom.current;
                dragFrom.current = null;
                if (from === null || from === i) return;
                store.set({ ir: moveItem(s.ir, from, i), irFocus: i });
              }}
              onClick={() => {
                store.set({ irFocus: i });
              }}
            >
              <Icon name="drag_indicator" color="var(--faint)" style={{ cursor: 'grab' }} />
              <select
                className="ir-select"
                aria-label={`Action for ${sha(r.id)}`}
                value={r.action}
                style={{ color: ACTION_COLORS[r.action] }}
                onChange={(e) => {
                  const action = REBASE_ACTIONS.find((a) => a === e.target.value) ?? 'pick';
                  store.set({ ir: s.ir.map((x, k) => (k === i ? { ...x, action } : x)) });
                }}
              >
                {REBASE_ACTIONS.map((a) => (
                  <option key={a} value={a}>
                    {a}
                  </option>
                ))}
              </select>
              <span style={{ font: '500 11px var(--mono)', color: 'var(--muted)' }}>
                {sha(r.id)}
              </span>
              {r.action === 'reword' ? (
                <input
                  aria-label={`New message for ${sha(r.id)}`}
                  value={r.msg}
                  style={{
                    flex: 1,
                    minWidth: 0,
                    height: 26,
                    padding: '0 8px',
                    borderRadius: 6,
                    border: '1px solid var(--accent)',
                    background: 'var(--bg)',
                    outline: 0,
                    fontSize: 12.5,
                  }}
                  onChange={(e) => {
                    const msg = e.target.value;
                    store.set({ ir: s.ir.map((x, k) => (k === i ? { ...x, msg } : x)) });
                  }}
                />
              ) : (
                <span
                  className="ellipsis"
                  style={{
                    flex: 1,
                    fontSize: 12.5,
                    textDecoration: r.action === 'drop' ? 'line-through' : 'none',
                  }}
                >
                  {r.msg}
                </span>
              )}
            </div>
          ))}
          <div
            style={{
              display: 'flex',
              gap: 12,
              flexWrap: 'wrap',
              marginTop: 8,
              font: '500 10.5px var(--mono)',
              color: 'var(--faint)',
            }}
          >
            <span>P pick</span>
            <span>R reword</span>
            <span>S squash</span>
            <span>F fixup</span>
            <span>E edit</span>
            <span>D drop</span>
            <span>Alt ↑↓ move</span>
          </div>
        </div>
        <div
          style={{
            padding: '16px 20px',
            display: 'flex',
            flexDirection: 'column',
            gap: 10,
            background: 'var(--panel)',
          }}
        >
          <span className="eyebrow">Result preview</span>
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              overflowX: 'auto',
              padding: '14px 4px 6px',
            }}
            aria-hidden="true"
          >
            <span
              style={{
                width: 14,
                height: 14,
                borderRadius: '50%',
                background: onto?.color,
                flex: 'none',
              }}
            />
            {plan.map((x) => (
              <span key={x.id} style={{ display: 'flex', alignItems: 'center' }}>
                <span style={{ width: 30, height: 2, background: laneColor, flex: 'none' }} />
                <span
                  title={x.msg}
                  style={{
                    width: 16,
                    height: 16,
                    borderRadius: '50%',
                    border: `2px solid ${laneColor}`,
                    background: 'var(--panel)',
                    flex: 'none',
                  }}
                />
              </span>
            ))}
          </div>
          <span style={{ font: '500 11px var(--mono)', color: 'var(--muted)' }}>
            onto {onto?.name} · {ontoHead ? sha(ontoHead.id) : ''}
          </span>
          {plan.map((x) => (
            <div
              key={x.id}
              style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12.5 }}
            >
              <span style={{ width: 8, height: 8, borderRadius: '50%', background: laneColor }} />
              <span style={{ font: '500 11px var(--mono)', color: 'var(--faint)' }}>
                {sha(`${x.id}'`)}
              </span>
              <span className="ellipsis" style={{ flex: 1 }}>
                {x.msg}
              </span>
              <span style={{ font: '500 10.5px var(--mono)', color: 'var(--warn)' }}>
                {x.n ? `×${x.n}` : ''}
              </span>
            </div>
          ))}
        </div>
      </div>
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          padding: '14px 20px',
          borderTop: '1px solid var(--line)',
        }}
      >
        <span className="muted" style={{ fontSize: 12, flex: 1 }}>
          The original commits stay reachable — Undo restores the branch.
        </span>
        <CancelButton />
        <button type="button" className="btn md primary" onClick={store.runInteractiveRebase}>
          Start rebase ↵
        </button>
      </div>
    </div>
  );
}

function ForcePushDialog() {
  const s = useAppState();
  const store = useStore();
  const L = s.lanes[s.head];
  return (
    <div className="modal-body" style={{ width: 480 }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <Icon name="warning" size={20} color="var(--warn)" />
        <span className="modal-title" id="modal-title">
          Force push {L?.name} with lease?
        </span>
      </div>
      <span className="modal-text">
        This replaces{' '}
        <span className="mono" style={{ color: 'var(--text)' }}>
          origin/{L?.name}
        </span>{' '}
        with your local branch. The 1 remote commit you don&apos;t have will no longer be on the
        branch.
      </span>
      <div
        className="muted"
        style={{
          padding: '10px 12px',
          borderRadius: 8,
          background: 'var(--surface)',
          fontSize: 12.5,
          lineHeight: 1.55,
        }}
      >
        <b style={{ color: 'var(--text)', fontWeight: 600 }}>With lease</b> means the push only goes
        through if origin still points at{' '}
        <span className="mono" style={{ color: 'var(--text)' }}>
          {L?.remote ? sha(L.remote) : ''}
        </span>{' '}
        — the commit you last fetched. If a teammate pushed since, nothing is overwritten.
      </div>
      <Actions>
        <CancelButton />
        <button type="button" className="btn md warn" onClick={store.forcePush}>
          Force push with lease
        </button>
      </Actions>
    </div>
  );
}

/** git asks for a user name, password, passphrase or host-key confirmation. */
function CredentialDialog() {
  const s = useAppState();
  const store = useStore();
  const p = s.credential;
  const [username, setUsername] = useState(p?.username ?? '');
  const [secret, setSecret] = useState('');
  const [remember, setRemember] = useState(false);
  if (!p) return null;
  const hostKey = p.kind === 'hostKey';
  const askUser = p.kind === 'username' || (p.kind === 'password' && !p.username);
  const askSecret = p.kind === 'password' || p.kind === 'passphrase' || p.kind === 'other';
  const submit = (): void => {
    if (hostKey) {
      void store.respondCredential({ accept: true });
      return;
    }
    void store.respondCredential({
      ...(askUser || username ? { username } : {}),
      ...(askSecret ? { password: secret } : {}),
      remember: remember ? 'session' : 'never',
    });
  };
  return (
    <form
      className="modal-body"
      style={{ width: 460 }}
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <Icon name={hostKey ? 'fingerprint' : 'key'} size={20} color="var(--accent)" />
        <span className="modal-title" id="modal-title">
          {hostKey ? 'Trust this host?' : `Sign in${p.host ? ` to ${p.host}` : ''}`}
        </span>
      </div>
      <span className="modal-text">{p.prompt}</span>
      {askUser ? (
        <input
          className="field"
          aria-label="User name"
          placeholder="User name"
          autoComplete="username"
          // Focus the first field as soon as the prompt opens.
          autoFocus
          value={username}
          onChange={(e) => {
            setUsername(e.target.value);
          }}
        />
      ) : null}
      {askSecret ? (
        <input
          className="field"
          type="password"
          aria-label={p.kind === 'passphrase' ? 'Passphrase' : 'Password or token'}
          placeholder={p.kind === 'passphrase' ? 'Passphrase' : 'Password or token'}
          autoComplete="current-password"
          autoFocus={!askUser}
          value={secret}
          onChange={(e) => {
            setSecret(e.target.value);
          }}
        />
      ) : null}
      {hostKey ? null : (
        <label className="check muted" style={{ fontSize: 12.5 }}>
          <input
            type="checkbox"
            checked={remember}
            onChange={() => {
              setRemember(!remember);
            }}
          />
          Remember until Git-Averse closes
        </label>
      )}
      <Actions>
        <button
          type="button"
          className="btn md ghost"
          onClick={() => {
            void store.respondCredential(hostKey ? { accept: false } : null);
          }}
        >
          {hostKey ? 'Reject' : 'Cancel'}
        </button>
        <button type="submit" className="btn md primary">
          {hostKey ? 'Trust and continue' : 'Continue'}
        </button>
      </Actions>
    </form>
  );
}

function PushUpstreamDialog() {
  const s = useAppState();
  const store = useStore();
  return (
    <div className="modal-body" style={{ width: 440 }}>
      <span className="modal-title" id="modal-title">
        Push to a new remote branch
      </span>
      <span className="muted" style={{ fontSize: 13 }}>
        This branch has no upstream yet.
      </span>
      <div style={{ display: 'grid', gridTemplateColumns: '120px 1fr', gap: 8 }}>
        <select
          className="field"
          aria-label="Remote"
          style={{ padding: '0 8px' }}
          value={s.repo ? s.pushRemote : 'origin'}
          onChange={(e) => {
            store.set({ pushRemote: e.target.value });
          }}
        >
          {(s.repo ? s.repo.remotes.map((r) => r.remote) : ['origin', 'upstream']).map((r) => (
            <option key={r} value={r}>
              {r}
            </option>
          ))}
        </select>
        <input
          className="field mono"
          aria-label="Remote branch name"
          value={s.newBranch}
          style={{ fontWeight: 500 }}
          onChange={(e) => {
            store.set({ newBranch: e.target.value });
          }}
        />
      </div>
      <Actions>
        <CancelButton />
        <button type="button" className="btn md primary" onClick={store.pushUpstream}>
          Push and set upstream
        </button>
      </Actions>
    </div>
  );
}

function ResetDialog() {
  const s = useAppState();
  const store = useStore();
  const target = s.commits.find((c) => c.id === s.resetTarget);
  const lost = store.resetLost(target);
  const modes: readonly (readonly [ResetMode, string, string])[] = [
    ['soft', 'Soft', 'Moves the branch. Changes from removed commits stay staged.'],
    ['mixed', 'Mixed', 'Moves the branch. Changes stay in your working copy, unstaged.'],
    [
      'hard',
      'Hard',
      `Moves the branch and discards ${s.wip.length + lost.length} sets of changes (${lost.length} commits, ${s.wip.length} working files).`,
    ],
  ];
  const label = s.resetMode.charAt(0).toUpperCase() + s.resetMode.slice(1);
  return (
    <div className="modal-body" style={{ width: 500, gap: 12 }}>
      <span className="modal-title" id="modal-title">
        Reset {s.lanes[s.head]?.name} to
      </span>
      <span style={{ font: '500 12px var(--mono)', color: 'var(--muted)' }}>
        {target ? `${sha(target.id)} · ${target.msg}` : ''}
      </span>
      <div
        role="radiogroup"
        aria-label="Reset mode"
        style={{ display: 'flex', flexDirection: 'column', gap: 12 }}
      >
        {modes.map(([mode, name, sub]) => {
          const on = s.resetMode === mode;
          return (
            <button
              type="button"
              role="radio"
              aria-checked={on}
              key={mode}
              className={['choice', on ? 'on' : '', on && mode === 'hard' ? 'danger' : ''].join(
                ' ',
              )}
              onClick={() => {
                store.set({ resetMode: mode });
              }}
            >
              <Icon
                name={on ? 'radio_button_checked' : 'radio_button_unchecked'}
                size={18}
                color="var(--accent)"
              />
              <span style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                <span style={{ fontSize: 13, fontWeight: 600 }}>{name}</span>
                <span
                  className="muted"
                  style={{ fontSize: 12, lineHeight: 1.45, whiteSpace: 'normal' }}
                >
                  {sub}
                </span>
              </span>
            </button>
          );
        })}
      </div>
      {lost.length ? (
        <div
          style={{
            display: 'flex',
            flexDirection: 'column',
            gap: 4,
            padding: '10px 12px',
            borderRadius: 8,
            background: 'var(--surface)',
          }}
        >
          <span className="eyebrow">Commits leaving the branch</span>
          {lost.map((c) => (
            <span key={c.id} style={{ fontSize: 12 }}>
              <span className="mono faint">{sha(c.id)}</span> {c.msg}
            </span>
          ))}
        </div>
      ) : null}
      <UndoHint text="Every mode is undoable with Ctrl+Z" />
      <Actions>
        <CancelButton />
        <button
          type="button"
          className={s.resetMode === 'hard' ? 'btn md danger' : 'btn md primary'}
          onClick={store.doReset}
        >
          {label} reset
        </button>
      </Actions>
    </div>
  );
}

function CheckoutDialog() {
  const s = useAppState();
  const store = useStore();
  const name = s.coTarget !== null ? s.lanes[s.coTarget]?.name : '';
  return (
    <div className="modal-body" style={{ width: 440 }}>
      <span className="modal-title" id="modal-title">
        Checkout {name}
      </span>
      <span className="modal-text">
        You have {s.wip.length} changed files. What should happen to them?
      </span>
      <Actions>
        <CancelButton />
        <button
          type="button"
          className="btn md"
          onClick={() => {
            store.doCheckout('stash');
          }}
        >
          Stash them
        </button>
        <button
          type="button"
          className="btn md primary"
          onClick={() => {
            store.doCheckout('bring');
          }}
        >
          Bring them along
        </button>
      </Actions>
    </div>
  );
}

function BranchDialog() {
  const s = useAppState();
  const store = useStore();
  return (
    <div className="modal-body" style={{ width: 420, gap: 12 }}>
      <span className="modal-title" id="modal-title">
        Create branch at <span className="mono">{s.branchAt ? sha(s.branchAt) : ''}</span>
      </span>
      <input
        className="field mono"
        aria-label="Branch name"
        // Focus the name field as soon as the dialog opens.
        autoFocus
        value={s.newBranch}
        placeholder="feature/my-branch"
        style={{ height: 36, borderColor: 'var(--accent)', fontSize: 13, fontWeight: 500 }}
        onChange={(e) => {
          store.set({ newBranch: e.target.value });
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') store.createBranch();
        }}
      />
      <Actions>
        <CancelButton />
        <button type="button" className="btn md primary" onClick={store.createBranch}>
          Create
        </button>
      </Actions>
    </div>
  );
}

const KEY_GROUPS: readonly (readonly [string, readonly (readonly [string, string])[]])[] = [
  [
    'Navigate',
    [
      ['H / L', 'Back / forward in time'],
      ['J / K', 'Lane below / above'],
      ['Ctrl F', 'Search commits'],
      ['Ctrl P', 'Command palette'],
      ['Ctrl 1–9', 'Switch tab'],
    ],
  ],
  [
    'Stage & commit',
    [
      ['S / U', 'Stage / unstage file'],
      ['Ctrl Enter', 'Commit'],
      ['Ctrl Shift Enter', 'Stage all and commit'],
      ['Ctrl Z', 'Undo last action'],
      ['Ctrl Shift Z', 'Redo'],
    ],
  ],
  [
    'Branches',
    [
      ['Ctrl B', 'Create branch'],
      ['Dbl-click lane', 'Checkout'],
      ['Drag lane → lane', 'Merge / rebase / PR'],
      ['Right-click', 'Commit & branch menu'],
    ],
  ],
  [
    'Interactive rebase',
    [
      ['P R S F E D', 'Pick, reword, squash, fixup, edit, drop'],
      ['Alt ↑ / ↓', 'Move commit'],
      ['Enter', 'Start rebase'],
    ],
  ],
  [
    'Layout',
    [
      ['Ctrl J', 'Toggle left panel'],
      ['Ctrl K', 'Toggle right panel'],
      ['Ctrl /', 'This sheet'],
    ],
  ],
];

function ShortcutsDialog() {
  return (
    <div className="modal-body" style={{ width: 760, padding: '20px 22px', gap: 16 }}>
      <div style={{ display: 'flex', alignItems: 'center' }}>
        <span className="modal-title" id="modal-title" style={{ flex: 1 }}>
          Keyboard shortcuts
        </span>
        <CloseX label="keyboard shortcuts" />
      </div>
      <div
        style={{
          display: 'grid',
          gridTemplateColumns: 'repeat(auto-fit,minmax(220px,1fr))',
          gap: '18px 24px',
        }}
      >
        {KEY_GROUPS.map(([title, rows]) => (
          <div key={title} style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <span className="eyebrow">{title}</span>
            {rows.map(([k, d]) => (
              <div
                key={k}
                style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 12.5 }}
              >
                <span style={{ flex: 1 }}>{d}</span>
                <span className="kbd" style={{ padding: '2px 6px' }}>
                  {k}
                </span>
              </div>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}

const CLONE_OPTIONS: readonly (readonly [
  keyof Pick<CloneForm, 'depth' | 'single' | 'blobless' | 'sparse'>,
  string,
  string,
])[] = [
  ['depth', 'Shallow clone', 'Only the last 50 commits'],
  ['single', 'Single branch', 'Only the default branch'],
  ['blobless', 'Blobless (partial clone)', 'Fetch file contents on demand'],
  ['sparse', 'Sparse checkout', 'Only selected folders'],
];

function CloneDialog() {
  const s = useAppState();
  const store = useStore();
  const c = s.clone;
  const setClone = (patch: Partial<CloneForm>): void => {
    store.set((x) => ({ clone: { ...x.clone, ...patch } }));
  };
  const pct = c.pct ?? 0;
  return (
    <div className="modal-body" style={{ width: 540 }}>
      <span className="modal-title" id="modal-title">
        Clone a repository
      </span>
      <div style={{ display: 'flex', gap: 6 }}>
        {[
          ['GitHub', '3 accounts'],
          ['GitLab', 'gitlab.com'],
          ['Gitea', 'git.home.lan'],
        ].map(([name, sub]) => (
          <button
            type="button"
            key={name}
            className="btn"
            style={{
              flex: 1,
              flexDirection: 'column',
              alignItems: 'flex-start',
              gap: 2,
              height: 'auto',
              padding: '8px 10px',
              borderRadius: 8,
              fontSize: 12.5,
              fontWeight: 500,
            }}
            onClick={() => {
              store.toast(`Pick a repository from ${name ?? ''}`);
            }}
          >
            {name}
            <span className="muted" style={{ fontSize: 11, fontWeight: 400 }}>
              {sub}
            </span>
          </button>
        ))}
      </div>
      <label
        className="muted"
        style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12 }}
      >
        URL
        <input
          className="field mono"
          value={c.url}
          onChange={(e) => {
            setClone({ url: e.target.value });
          }}
        />
      </label>
      <label
        className="muted"
        style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12 }}
      >
        Into
        <input
          className="field mono"
          value={c.dest}
          onChange={(e) => {
            setClone({ dest: e.target.value });
          }}
        />
      </label>
      <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
        {CLONE_OPTIONS.map(([key, label, sub]) => (
          <label
            key={key}
            className="check"
            style={{
              alignItems: 'flex-start',
              gap: 8,
              padding: '8px 10px',
              borderRadius: 8,
              border: '1px solid var(--line)',
            }}
          >
            <input
              type="checkbox"
              checked={c[key]}
              style={{ marginTop: 2 }}
              onChange={() => {
                setClone({ [key]: !c[key] });
              }}
            />
            <span style={{ display: 'flex', flexDirection: 'column', gap: 1 }}>
              <span style={{ fontSize: 12.5 }}>{label}</span>
              <span className="muted" style={{ fontSize: 11 }}>
                {sub}
              </span>
            </span>
          </label>
        ))}
      </div>
      {c.pct !== null ? (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }} role="status">
          <div className="progress" style={{ height: 5, borderRadius: 3 }}>
            <span style={{ width: `${pct}%` }} />
          </div>
          <span className="muted" style={{ font: '500 11.5px var(--mono)' }}>
            Receiving objects {pct}% · {Math.round(pct * 182.4).toLocaleString('en-US')} objects
          </span>
        </div>
      ) : null}
      <Actions>
        <CancelButton />
        {c.pct === null ? (
          <button type="button" className="btn md primary" onClick={store.startClone}>
            Clone
          </button>
        ) : null}
      </Actions>
    </div>
  );
}

function PullRequestDialog() {
  const s = useAppState();
  const store = useStore();
  const [body, setBody] = useState('## What\n## Why\n## How to test');
  const f = s.prForm;
  const src = s.lanes[f.src];
  const dst = s.lanes[f.dst];
  const defaultTitle = (src?.name.split('/').pop() ?? '')
    .replace(/-/g, ' ')
    .replace(/^\w/, (c) => c.toUpperCase());
  return (
    <div className="modal-body" style={{ width: 560 }}>
      <span className="modal-title" id="modal-title">
        Create pull request
      </span>
      <div
        style={{ display: 'flex', alignItems: 'center', gap: 8, font: '500 12.5px var(--mono)' }}
      >
        <span style={{ padding: '4px 8px', borderRadius: 6, background: 'var(--surface)' }}>
          {src?.name}
        </span>
        <button
          type="button"
          className="icon-btn"
          title="Swap"
          aria-label="Swap source and target"
          style={{ fontSize: 18, color: 'var(--muted)' }}
          onClick={() => {
            store.set({ prForm: { ...f, src: f.dst, dst: f.src } });
          }}
        >
          arrow_forward
        </button>
        <span style={{ padding: '4px 8px', borderRadius: 6, background: 'var(--surface)' }}>
          {dst?.name}
        </span>
        <span className="muted" style={{ fontFamily: 'var(--sans)', fontSize: 12 }}>
          {laneCommits(s.commits, f.src).length} commits
        </span>
      </div>
      <div
        style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}
        role="radiogroup"
        aria-label="Target branch"
      >
        {s.lanes.map((l, i) =>
          i === f.src || i === LANE.release ? null : (
            <button
              type="button"
              role="radio"
              aria-checked={i === f.dst}
              key={l.name}
              style={{
                height: 24,
                padding: '0 8px',
                borderRadius: 12,
                border: `1px solid ${i === f.dst ? 'var(--accent)' : 'var(--line)'}`,
                background: i === f.dst ? 'var(--accentSoft)' : 'transparent',
                color: 'var(--text)',
                cursor: 'pointer',
                font: '500 11px var(--mono)',
              }}
              onClick={() => {
                store.set({ prForm: { ...f, dst: i } });
              }}
            >
              {l.name}
            </button>
          ),
        )}
      </div>
      {f.src === LANE.crlf ? (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 6,
            padding: '8px 10px',
            borderRadius: 8,
            background: 'var(--warnBg)',
            color: 'var(--warn)',
            fontSize: 12,
          }}
        >
          <Icon name="warning" size={15} />
          Conflicts with main in src/diff/eol.ts
        </div>
      ) : null}
      <input
        className="field"
        aria-label="Title"
        value={f.title || defaultTitle}
        style={{ height: 36, fontSize: 13.5, fontWeight: 500 }}
        onChange={(e) => {
          store.set({ prForm: { ...f, title: e.target.value } });
        }}
      />
      <textarea
        className="field"
        aria-label="Description"
        value={body}
        style={{ height: 110, resize: 'vertical', padding: 10, lineHeight: 1.5 }}
        onChange={(e) => {
          setBody(e.target.value);
        }}
      />
      <div className="muted" style={{ display: 'flex', gap: 8, flexWrap: 'wrap', fontSize: 12 }}>
        <span className="dashed">+ Reviewers</span>
        <span className="dashed">+ Assignees</span>
        <span className="dashed">+ Labels</span>
      </div>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
        <label className="check" style={{ fontSize: 12.5, flex: 1 }}>
          <input
            type="checkbox"
            checked={f.draft}
            onChange={() => {
              store.set({ prForm: { ...f, draft: !f.draft } });
            }}
          />
          Open as draft
        </label>
        <CancelButton />
        <button type="button" className="btn md primary" onClick={store.createPullRequest}>
          Create pull request
        </button>
      </div>
    </div>
  );
}

/** The modal layer: one dialog at a time; the confirm dialog takes precedence. */
export function Modals() {
  const s = useAppState();
  const store = useStore();
  if (!s.modal && !s.confirm) return null;
  let content: ReactNode = null;
  if (s.confirm) content = <ConfirmDialog />;
  else if (s.modal === 'ir') content = <InteractiveRebaseDialog />;
  else if (s.modal === 'force') content = <ForcePushDialog />;
  else if (s.modal === 'pushUp') content = <PushUpstreamDialog />;
  else if (s.modal === 'reset') content = <ResetDialog />;
  else if (s.modal === 'checkout') content = <CheckoutDialog />;
  else if (s.modal === 'branch') content = <BranchDialog />;
  else if (s.modal === 'keys') content = <ShortcutsDialog />;
  else if (s.modal === 'clone') content = <CloneDialog />;
  else if (s.modal === 'pr') content = <PullRequestDialog />;
  else if (s.modal === 'credential') content = <CredentialDialog />;
  return (
    <div className="modal-backdrop" onClick={store.closeModal}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="modal-title"
        onClick={(e) => {
          e.stopPropagation();
        }}
      >
        {content}
      </div>
    </div>
  );
}
