import { useAppState, useStore } from '../state/context';

import { Icon } from './Icon';

const OPERATION_NAMES = {
  merge: 'Merging',
  rebase: 'Rebasing',
  cherryPick: 'Cherry-picking',
  revert: 'Reverting',
  bisect: 'Bisecting',
} as const;

/** A real repository in the middle of a merge, rebase, cherry-pick or revert. */
function OperationBanner() {
  const s = useAppState();
  const store = useStore();
  const repo = s.repo;
  if (!repo || repo.operation.kind === 'none') return <div />;
  const op = repo.operation;
  const kind = op.kind as Exclude<typeof op.kind, 'none'>;
  const step =
    op.current !== undefined && op.total !== undefined ? ` — ${op.current} of ${op.total}` : '';
  const conflicts = repo.conflicted.length;
  const ready = conflicts === 0;
  return (
    <div>
      <div className="banner" role="status">
        <Icon name={kind === 'merge' ? 'call_merge' : 'alt_route'} size={20} color="var(--warn)" />
        <div style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0 }}>
          <span style={{ fontWeight: 600, fontSize: 13 }}>
            {OPERATION_NAMES[kind]} <span className="mono">{repo.headName}</span>
            {step}
          </span>
          <span style={{ fontSize: 12 }} className="muted">
            {ready
              ? 'No conflicts left — continue to finish'
              : `${conflicts} conflicted ${conflicts === 1 ? 'file' : 'files'}: resolve in your editor, then stage ${conflicts === 1 ? 'it' : 'them'}`}
          </span>
        </div>
        <div className="flex1" />
        {kind === 'rebase' || kind === 'cherryPick' || kind === 'revert' ? (
          <button
            type="button"
            className="btn md ghost"
            style={{ height: 30, borderRadius: 7 }}
            onClick={store.skipRebase}
          >
            Skip commit
          </button>
        ) : null}
        <button
          type="button"
          className="btn md ghost"
          style={{ height: 30, borderRadius: 7, color: 'var(--del)' }}
          onClick={store.abortRebase}
        >
          Abort
        </button>
        <button
          type="button"
          className={ready ? 'btn md primary' : 'btn md disabled'}
          style={{ height: 30, borderRadius: 7 }}
          title={ready ? 'Continue' : 'Resolve and stage every conflicted file first'}
          aria-disabled={!ready}
          onClick={() => {
            if (ready) store.continueRebase();
            else store.toast('Resolve and stage every conflicted file first');
          }}
        >
          Continue
        </button>
      </div>
    </div>
  );
}

/** In-progress banner: the demo's scripted rebase, or a real repository's operation. */
export function RebaseBanner() {
  const s = useAppState();
  const store = useStore();
  const tab = s.tabs[s.active];
  if (tab?.repoId !== undefined) return <OperationBanner />;
  if (!s.rebase || tab?.kind !== 'repo') return <div />;
  const done = s.rebase.resolved;
  return (
    <div>
      <div className="banner" role="status">
        <Icon name="alt_route" size={20} color="var(--warn)" />
        <div style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0 }}>
          <span style={{ fontWeight: 600, fontSize: 13 }}>
            Rebasing <span className="mono">fix/crlf-diff</span> onto{' '}
            <span className="mono">main</span> — 3 of 3
          </span>
          <span style={{ fontSize: 12 }} className="muted">
            {done
              ? 'All conflicts resolved — continue to finish'
              : 'Stopped at "Handle mixed line endings in one file" · 1 conflicted file: src/diff/eol.ts'}
          </span>
        </div>
        <div className="flex1" />
        <button
          type="button"
          className="btn md"
          style={{ height: 30, padding: '0 12px', borderRadius: 7, background: 'var(--raised)' }}
          onClick={() => {
            store.set({ bottom: 'merge', sel: 'WIP' });
          }}
        >
          Open merge tool
        </button>
        <button
          type="button"
          className="btn md ghost"
          style={{ height: 30, borderRadius: 7 }}
          onClick={store.skipRebase}
        >
          Skip commit
        </button>
        <button
          type="button"
          className="btn md ghost"
          style={{ height: 30, borderRadius: 7, color: 'var(--del)' }}
          onClick={store.abortRebase}
        >
          Abort
        </button>
        <button
          type="button"
          className={done ? 'btn md primary' : 'btn md disabled'}
          style={{ height: 30, borderRadius: 7 }}
          title={done ? 'Continue rebase' : 'Resolve all conflicts first'}
          aria-disabled={!done}
          onClick={store.continueRebase}
        >
          Continue
        </button>
      </div>
    </div>
  );
}
