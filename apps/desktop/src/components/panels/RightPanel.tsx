import { useState } from 'react';

import {
  author,
  churn,
  filesFor,
  formatDate,
  hash,
  initials,
  isObjectId,
  LANE,
  PR42,
  relativeDate,
  sha,
} from '../../data/demo';
import { headOf, nodeSize, sizeClass, starBackground } from '../../model/graph';
import { useAppState, useStore } from '../../state/context';
import { WIP } from '../../state/types';
import { Avatar, Icon, PathLabel, StatusBadge } from '../Icon';

import type { Commit, FileChange, WipFile } from '../../model/types';

function CommitDetails({ c }: { c: Commit }) {
  const s = useAppState();
  const store = useStore();
  const L = s.lanes[c.lane];
  const laneColor = L?.color ?? 'var(--accent)';
  const au = author(c.author);
  const ch = churn(c);
  const files = filesFor(c);
  // Real commits carry their verified signature; demo commits use a deterministic pattern.
  const signed = c.signed ?? (!isObjectId(c.id) && hash(c.id) % 3 !== 0);
  const starPx = Math.max(12, Math.min(48, nodeSize(c, s.sizeBy, 1)));
  const fileRow = (f: FileChange, indent = false) => {
    const sel = s.selFile?.p === f.p && s.selFile.src === 'commit';
    return (
      <div
        key={f.p}
        className={sel ? 'file-row selected' : 'file-row'}
        role="button"
        tabIndex={0}
        onClick={() => {
          store.selectFile(f, 'commit');
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') store.selectFile(f, 'commit');
        }}
      >
        <StatusBadge status={f.s} />
        <span className="file-name" style={indent ? { paddingLeft: 12 } : undefined}>
          {indent ? f.p.split('/').pop() : <PathLabel path={f.p} />}
        </span>
        <button
          type="button"
          className="icon-btn"
          title="Restore this file from the commit"
          aria-label={`Restore ${f.p} from the commit`}
          onClick={(e) => {
            e.stopPropagation();
            if (s.repo)
              store.toast("Restoring a file from a commit isn't connected yet.", {
                icon: 'construction',
              });
            else store.toast(`Restored ${f.p} from ${sha(c.id)}`, { undo: true });
          }}
        >
          restore_page
        </button>
      </div>
    );
  };
  const groups = new Map<string, FileChange[]>();
  for (const f of files) {
    const dir = f.p.includes('/') ? `${f.p.slice(0, f.p.lastIndexOf('/'))}/` : './';
    groups.set(dir, [...(groups.get(dir) ?? []), f]);
  }
  return (
    <div className="rp-scroll">
      <div className="rp-block" style={{ padding: '16px 16px 14px' }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <span className="eyebrow">Commit</span>
          <button
            type="button"
            className="sha-btn"
            title="Copy full SHA"
            onClick={() => {
              store.copySha(c.id);
            }}
          >
            {sha(c.id)}
            <Icon name="content_copy" size={13} color="var(--muted)" />
          </button>
          {signed ? (
            <span
              title="Good SSH signature · ed25519"
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 3,
                fontSize: 11,
                color: 'var(--add)',
              }}
            >
              <Icon name="verified" size={14} />
              Verified
            </span>
          ) : null}
          <div className="flex1" />
          <span
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 5,
              font: '500 11px var(--mono)',
              color: 'var(--muted)',
            }}
          >
            <span style={{ width: 8, height: 8, borderRadius: '50%', background: laneColor }} />
            {L?.name}
          </span>
        </div>
        <div className="commit-title">{c.msg}</div>
        {c.body ? (
          <div
            className="muted"
            style={{ fontSize: 12.5, lineHeight: 1.55, whiteSpace: 'pre-wrap', textWrap: 'pretty' }}
          >
            {c.body}
          </div>
        ) : null}
        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <Avatar initials={initials(c.author)} color={au.color} size={30} fontSize={10} />
          <div style={{ display: 'flex', flexDirection: 'column', gap: 2, flex: 1, minWidth: 0 }}>
            <span style={{ fontSize: 12.5, fontWeight: 500 }}>{au.name}</span>
            <span className="muted" style={{ fontSize: 11.5 }}>
              authored {relativeDate(c.ts)} · {formatDate(c.ts)}
            </span>
          </div>
          {c.co.length ? (
            <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
              <span style={{ fontSize: 11, color: 'var(--faint)' }}>with</span>
              {c.co.map((a) => (
                <Avatar
                  key={a}
                  initials={initials(a)}
                  color={author(a).color}
                  title={`Co-author: ${author(a).name}`}
                  ring
                />
              ))}
            </div>
          ) : null}
        </div>
        <div
          style={{ display: 'flex', alignItems: 'center', gap: 10, font: '500 12px var(--mono)' }}
        >
          <span
            style={{
              width: starPx,
              height: starPx,
              borderRadius: '50%',
              background: starBackground(laneColor),
              boxShadow: `0 0 14px 2px ${laneColor}66`,
              flex: 'none',
            }}
          />
          <span style={{ color: 'var(--add)' }}>+{ch.add}</span>
          <span style={{ color: 'var(--del)' }}>−{ch.del}</span>
          <span className="muted" style={{ fontFamily: 'var(--sans)', fontSize: 11.5 }}>
            {sizeClass(c)}
          </span>
        </div>
        <div
          className="muted"
          style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 11.5 }}
        >
          Parents
          {c.parents.map((p) => (
            <button
              type="button"
              key={p}
              className="parent-btn"
              onClick={() => {
                store.select(p);
              }}
            >
              {sha(p)}
            </button>
          ))}
        </div>
        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
          <button
            type="button"
            className="btn"
            onClick={() => {
              store.cherryPick(c.id);
            }}
          >
            Cherry-pick
          </button>
          <button
            type="button"
            className="btn"
            onClick={() => {
              store.revert(c.id);
            }}
          >
            Revert
          </button>
          <button
            type="button"
            className="btn"
            onClick={() => {
              store.openBranchAt(c.id);
            }}
          >
            Branch here
          </button>
          <button
            type="button"
            className="btn"
            title="More actions"
            aria-label="More actions"
            style={{ width: 28, padding: 0 }}
            onClick={(e) => {
              e.stopPropagation();
              const r = e.currentTarget.getBoundingClientRect();
              store.set({ ctx: { x: r.left - 160, y: r.bottom + 4, id: c.id } });
            }}
          >
            <Icon name="more_horiz" size={17} />
          </button>
        </div>
      </div>
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          height: 36,
          padding: '0 16px',
          flex: 'none',
        }}
      >
        <span className="muted" style={{ fontSize: 12 }}>
          {files.length} {files.length === 1 ? 'changed file' : 'changed files'}
        </span>
        <div className="flex1" />
        <button
          type="button"
          className="btn ghost"
          style={{
            height: 24,
            padding: '0 8px',
            borderRadius: 6,
            fontSize: 11.5,
            borderColor: 'var(--line)',
          }}
          onClick={() => {
            store.set({ listTree: !s.listTree });
          }}
        >
          <Icon name="account_tree" size={14} />
          {s.listTree ? 'Tree' : 'List'}
        </button>
      </div>
      <div style={{ padding: '0 8px 16px' }}>
        {s.listTree
          ? [...groups.keys()].sort().map((dir) => (
              <div key={dir}>
                <div className="file-row" style={{ cursor: 'default' }}>
                  <Icon name="folder" size={15} color="var(--faint)" />
                  <span className="file-name muted">{dir}</span>
                </div>
                {(groups.get(dir) ?? []).map((f) => fileRow(f, true))}
              </div>
            ))
          : files.map((f) => fileRow(f))}
      </div>
    </div>
  );
}

function WipRow({ f, staged }: { f: WipFile; staged: boolean }) {
  const area = staged ? 'staged' : 'unstaged';
  const s = useAppState();
  const store = useStore();
  const sel =
    s.selFile?.p === f.p && s.selFile.src === 'wip' && (s.selFile.area ?? 'unstaged') === area;
  return (
    <div
      className={sel ? 'file-row selected' : 'file-row'}
      role="button"
      tabIndex={0}
      onClick={() => {
        store.selectFile(f, 'wip', area);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter') store.selectFile(f, 'wip', area);
      }}
    >
      <StatusBadge status={f.s} />
      <span className="file-name" style={{ whiteSpace: 'nowrap' }}>
        <PathLabel path={f.p} />
      </span>
      {f.st === 'partial' ? (
        <span
          title="Partially staged"
          style={{ font: '500 10px var(--mono)', color: 'var(--accent)' }}
        >
          partial
        </span>
      ) : null}
      {staged ? (
        <button
          type="button"
          className="icon-btn"
          title="Unstage (U)"
          aria-label={`Unstage ${f.p}`}
          onClick={(e) => {
            e.stopPropagation();
            store.setStage(f.p, 'u');
          }}
        >
          remove
        </button>
      ) : (
        <>
          <button
            type="button"
            className="icon-btn discard"
            title="Discard changes"
            aria-label={`Discard changes to ${f.p}`}
            onClick={(e) => {
              e.stopPropagation();
              store.discard(f.p);
            }}
          >
            undo
          </button>
          <button
            type="button"
            className="icon-btn stage"
            title="Stage (S)"
            aria-label={`Stage ${f.p}`}
            onClick={(e) => {
              e.stopPropagation();
              store.setStage(f.p, 's');
            }}
          >
            add
          </button>
        </>
      )}
    </div>
  );
}

const HOOK_LOG = `✖ eslint --fix
src/palette/rank.ts
  14:58  error  'limit' is assigned a value but never used  no-unused-vars
✖ 1 problem (1 error, 0 warnings)`;

function WorkingChanges() {
  const s = useAppState();
  const store = useStore();
  const L = s.lanes[s.head];
  const unstaged = s.wip.filter((f) => f.st !== 's');
  const staged = s.wip.filter((f) => f.st !== 'u');
  const sl = s.summary.length;
  const sumColor = sl > 72 ? 'var(--del)' : sl > 50 ? 'var(--warn)' : 'var(--faint)';
  const guideColor = sl > 72 ? 'var(--del)' : sl > 50 ? 'var(--warn)' : 'var(--accent)';
  const hd = headOf(s.commits, s.head);
  const remote = L?.remote ? s.commits.find((c) => c.id === L.remote) : undefined;
  const published = remote !== undefined && hd !== null && remote.col >= hd.col;
  return (
    <div style={{ flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column' }}>
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          padding: '14px 16px 10px',
          flex: 'none',
          whiteSpace: 'nowrap',
          overflow: 'hidden',
        }}
      >
        <span className="eyebrow">Working changes</span>
        <span style={{ font: '500 11px var(--mono)', color: 'var(--faint)' }}>on {L?.name}</span>
      </div>
      <div
        style={{
          flex: 1,
          minHeight: 0,
          minWidth: 0,
          overflowY: 'auto',
          overflowX: 'hidden',
          padding: '0 8px',
        }}
      >
        {s.wip.length === 0 ? (
          <div
            className="muted"
            style={{
              margin: '24px 8px',
              padding: 20,
              border: '1px dashed var(--line2)',
              borderRadius: 10,
              textAlign: 'center',
              fontSize: 12.5,
              lineHeight: 1.5,
            }}
          >
            Working copy is clean.
            <br />
            Edit a file or pop a stash to see changes here.
          </div>
        ) : null}
        <div className="group-head">
          <span style={{ fontSize: 12, fontWeight: 600 }}>Unstaged</span>
          <span style={{ font: '11px var(--mono)', color: 'var(--faint)' }}>{unstaged.length}</span>
          <div className="flex1" />
          <button type="button" className="btn sm ghost" onClick={store.stageAll}>
            Stage all
          </button>
        </div>
        {unstaged.map((f) => (
          <WipRow key={f.p} f={f} staged={false} />
        ))}
        <div className="group-head" style={{ marginTop: 10 }}>
          <span style={{ fontSize: 12, fontWeight: 600 }}>Staged</span>
          <span style={{ font: '11px var(--mono)', color: 'var(--faint)' }}>{staged.length}</span>
          <div className="flex1" />
          <button type="button" className="btn sm ghost" onClick={store.unstageAll}>
            Unstage all
          </button>
        </div>
        {staged.map((f) => (
          <WipRow key={f.p} f={f} staged />
        ))}
      </div>
      <div className="commit-form">
        {s.hook?.running ? (
          <div className="notice" role="status">
            <Icon name="hourglass_top" color="var(--accent)" />
            Running pre-commit hook · lint-staged
          </div>
        ) : null}
        {s.hook?.failed ? (
          <div className="hook-fail" role="alert">
            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 6,
                fontSize: 12.5,
                fontWeight: 600,
                color: 'var(--del)',
              }}
            >
              <Icon name="error" />
              pre-commit hook failed (exit 1)
              <div className="flex1" />
              <button
                type="button"
                className="icon-btn"
                aria-label="Dismiss"
                style={{ fontSize: 16, color: 'var(--muted)' }}
                onClick={() => {
                  store.set({ hook: null });
                }}
              >
                close
              </button>
            </div>
            <pre className="hook-log">{HOOK_LOG}</pre>
            <div style={{ display: 'flex', gap: 6 }}>
              <button
                type="button"
                className="btn primary"
                style={{ height: 26, borderRadius: 6 }}
                onClick={store.retryHook}
              >
                Retry
              </button>
              <button
                type="button"
                className="btn ghost"
                style={{ height: 26, borderRadius: 6 }}
                onClick={store.commitWithoutHooks}
              >
                Commit with --no-verify
              </button>
            </div>
          </div>
        ) : null}
        <div className="message-box">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '0 10px' }}>
            <input
              className="bare-input"
              aria-label="Commit summary"
              style={{ height: 34, fontSize: 13, fontWeight: 500 }}
              value={s.summary}
              placeholder="Summary"
              onChange={(e) => {
                store.set({ summary: e.target.value });
              }}
            />
            <span style={{ font: '500 10.5px var(--mono)', color: sumColor }}>{sl} / 72</span>
          </div>
          <div style={{ height: 2, background: 'var(--line)' }}>
            <div
              style={{
                height: 2,
                width: `${Math.min(100, (sl / 72) * 100)}%`,
                background: guideColor,
              }}
            />
          </div>
          <textarea
            aria-label="Commit description"
            value={s.desc}
            placeholder="Description — wrap at 72 · Co-authored-by: trailers welcome"
            style={{
              height: 64,
              resize: 'none',
              border: 0,
              outline: 0,
              background: 'transparent',
              padding: '8px 10px',
              fontSize: 12.5,
              lineHeight: 1.5,
            }}
            onChange={(e) => {
              store.set({ desc: e.target.value });
            }}
          />
        </div>
        <div
          className="muted"
          style={{ display: 'flex', flexWrap: 'wrap', gap: '6px 14px', fontSize: 12 }}
        >
          <label className="check">
            <input type="checkbox" checked={s.amend} onChange={store.toggleAmend} />
            Amend last commit
          </label>
          <label className="check">
            <input
              type="checkbox"
              checked={s.skipHooks}
              onChange={() => {
                store.set({ skipHooks: !s.skipHooks });
              }}
            />
            Skip hooks (--no-verify)
          </label>
          {s.repo ? null : (
            <span
              title="Signing with SSH key ~/.ssh/id_ed25519"
              style={{ display: 'flex', alignItems: 'center', gap: 4, whiteSpace: 'nowrap' }}
            >
              <Icon name="key" size={14} color="var(--add)" />
              Signed · ed25519
            </span>
          )}
        </div>
        {s.amend ? (
          <div
            style={{
              fontSize: 11.5,
              padding: '6px 9px',
              borderRadius: 6,
              background: published ? 'var(--warnBg)' : 'var(--addBg)',
              color: published ? 'var(--warn)' : 'var(--add)',
            }}
          >
            {published
              ? 'HEAD is pushed — amending will need a force push (with lease)'
              : 'HEAD is not pushed yet — safe to amend'}
          </div>
        ) : null}
        <div className="commit-split">
          <button
            type="button"
            className="commit-main"
            onClick={() => {
              store.commit(false);
            }}
          >
            {s.amend
              ? 'Amend commit'
              : `Commit ${staged.length}${staged.length === 1 ? ' file' : ' files'}`}
            <span style={{ font: '500 10.5px var(--mono)', opacity: 0.7 }}>Ctrl ↵</span>
          </button>
          <button
            type="button"
            className="commit-push"
            title="Commit and push"
            onClick={() => {
              store.commit(true);
            }}
          >
            <Icon name="north" />& push
          </button>
        </div>
      </div>
    </div>
  );
}

function ConflictPanel() {
  const s = useAppState();
  const store = useStore();
  const resolved = s.rebase?.resolved === true;
  return (
    <div
      style={{
        flex: 1,
        minHeight: 0,
        overflow: 'auto',
        padding: 16,
        display: 'flex',
        flexDirection: 'column',
        gap: 14,
      }}
    >
      <span className="eyebrow">Conflicted files</span>
      <div className="card">
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <StatusBadge status="!" />
          <span style={{ font: '500 12.5px var(--mono)', flex: 1 }}>
            <span className="faint">src/diff/</span>eol.ts
          </span>
          {resolved ? (
            <span
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 3,
                fontSize: 11.5,
                color: 'var(--add)',
              }}
            >
              <Icon name="check_circle" size={14} />
              Resolved
            </span>
          ) : (
            <span style={{ fontSize: 11.5, color: 'var(--del)' }}>2 conflicts</span>
          )}
        </div>
        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 6 }}>
          <button
            type="button"
            className="btn"
            style={{ height: 30, background: 'var(--raised)' }}
            onClick={() => {
              store.set({
                mc: { h1: { c: true, i: false }, h2: { c: true, i: false } },
                bottom: 'merge',
              });
            }}
          >
            Take&nbsp;<b>main</b>
          </button>
          <button
            type="button"
            className="btn"
            style={{ height: 30, background: 'var(--raised)' }}
            onClick={() => {
              store.set({
                mc: { h1: { c: false, i: true }, h2: { c: false, i: true } },
                bottom: 'merge',
              });
            }}
          >
            Take&nbsp;<b>fix/crlf-diff</b>
          </button>
        </div>
        <button
          type="button"
          className="btn primary"
          style={{ height: 30 }}
          onClick={() => {
            store.set({ bottom: 'merge', sel: WIP });
          }}
        >
          Open 3-pane merge tool
        </button>
        <button
          type="button"
          className="btn ghost"
          style={{ color: 'var(--muted)', borderColor: 'var(--line)' }}
          onClick={() => {
            store.toast('Opened in Meld');
          }}
        >
          Open in Meld
        </button>
      </div>
      <div className="muted" style={{ fontSize: 12, lineHeight: 1.55, textWrap: 'pretty' }}>
        Continue stays disabled until every conflicted file is marked resolved. Abort puts{' '}
        <span className="mono" style={{ color: 'var(--text)' }}>
          fix/crlf-diff
        </span>{' '}
        back exactly where it was.
      </div>
    </div>
  );
}

function PullRequestPanel() {
  const s = useAppState();
  const store = useStore();
  const [reply, setReply] = useState('');
  const pr = PR42;
  const src = s.lanes[pr.lane];
  const dst = s.lanes[LANE.develop];
  return (
    <div className="rp-scroll">
      <div className="rp-block">
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <span
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 4,
              height: 22,
              padding: '0 8px',
              borderRadius: 11,
              background: 'var(--addBg)',
              color: 'var(--add)',
              fontSize: 11.5,
              fontWeight: 600,
            }}
          >
            <Icon name="call_merge" size={14} />
            {pr.state}
          </span>
          <span style={{ font: '500 12px var(--mono)', color: 'var(--muted)' }}>#{pr.n}</span>
          <div className="flex1" />
          <button
            type="button"
            className="icon-btn"
            aria-label="Close pull request"
            style={{ fontSize: 18, color: 'var(--muted)' }}
            onClick={() => {
              store.set({ rp: 'auto' });
            }}
          >
            close
          </button>
        </div>
        <div className="commit-title">{pr.title}</div>
        <div
          className="muted"
          style={{
            display: 'flex',
            alignItems: 'center',
            gap: 6,
            font: '500 11.5px var(--mono)',
            flexWrap: 'wrap',
          }}
        >
          <span style={{ color: src?.color }}>{src?.name}</span>→
          <span style={{ color: dst?.color }}>{pr.target}</span>
          <span style={{ fontFamily: 'var(--sans)' }}>
            · {pr.files} files · <span style={{ color: 'var(--add)' }}>+{pr.adds}</span>{' '}
            <span style={{ color: 'var(--del)' }}>−{pr.dels}</span>
          </span>
        </div>
        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
          <button
            type="button"
            className="btn"
            onClick={() => {
              store.checkout(LANE.oauth);
            }}
          >
            Checkout
          </button>
          <button
            type="button"
            className="btn"
            onClick={() => {
              store.toast('Created worktree ../git-averse-demo-pr-42 and opened it in a new tab');
            }}
          >
            Checkout in worktree
          </button>
          <button type="button" className="btn primary" onClick={store.mergePullRequest}>
            Squash and merge
          </button>
        </div>
      </div>
      <div className="rp-block" style={{ padding: '14px 16px', gap: 8 }}>
        <span className="eyebrow">Checks</span>
        {pr.checks.map((c) => (
          <div key={c.n} style={{ display: 'flex', alignItems: 'flex-start', gap: 8 }}>
            <Icon
              name={c.ok ? 'check_circle' : 'cancel'}
              color={c.ok ? 'var(--add)' : 'var(--del)'}
              fill
            />
            <div style={{ display: 'flex', flexDirection: 'column', gap: 1, minWidth: 0 }}>
              <span style={{ fontSize: 12.5 }}>{c.n}</span>
              <span className="muted" style={{ fontSize: 11.5 }}>
                {c.d}
              </span>
            </div>
          </div>
        ))}
      </div>
      <div className="rp-block" style={{ padding: '14px 16px', gap: 8 }}>
        <span className="eyebrow">Reviewers</span>
        {pr.reviewers.map((r) => (
          <div key={r.a} style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Avatar initials={r.a} color={author(r.a).color} />
            <span style={{ fontSize: 12.5, flex: 1 }}>{author(r.a).name}</span>
            <span style={{ fontSize: 11.5, color: r.c }}>{r.s}</span>
          </div>
        ))}
      </div>
      <div style={{ padding: '14px 16px', display: 'flex', flexDirection: 'column', gap: 12 }}>
        <span className="eyebrow">Conversation · {pr.comments.length}</span>
        {pr.comments.map((c, i) => (
          <div key={i} style={{ display: 'flex', gap: 9 }}>
            <Avatar initials={c.a} color={author(c.a).color} size={24} fontSize={8.5} />
            <div style={{ display: 'flex', flexDirection: 'column', gap: 3, minWidth: 0 }}>
              <span style={{ fontSize: 12 }}>
                <b style={{ fontWeight: 600 }}>{author(c.a).name}</b>{' '}
                <span className="faint">{c.t}</span>
              </span>
              <span
                className="muted"
                style={{ fontSize: 12.5, lineHeight: 1.5, textWrap: 'pretty' }}
              >
                {c.b}
              </span>
            </div>
          </div>
        ))}
        <div style={{ display: 'flex', gap: 6 }}>
          <input
            className="field"
            aria-label="Reply"
            style={{ flex: 1, minWidth: 0, height: 32, borderRadius: 7 }}
            placeholder="Reply…"
            value={reply}
            onChange={(e) => {
              setReply(e.target.value);
            }}
          />
          <button
            type="button"
            className="btn primary"
            style={{ height: 32, padding: '0 12px' }}
            onClick={() => {
              setReply('');
              store.toast('Comment posted to #42');
            }}
          >
            Comment
          </button>
        </div>
      </div>
    </div>
  );
}

export function RightPanel() {
  const s = useAppState();
  const selected = s.sel !== WIP ? s.commits.find((c) => c.id === s.sel) : undefined;
  const mode =
    s.rp === 'pr' ? 'pr' : s.rebase && s.sel === WIP ? 'conflict' : selected ? 'commit' : 'wip';
  return (
    <aside className="side right" aria-label="Details">
      {mode === 'pr' ? <PullRequestPanel /> : null}
      {mode === 'conflict' ? <ConflictPanel /> : null}
      {mode === 'commit' && selected ? <CommitDetails c={selected} /> : null}
      {mode === 'wip' ? <WorkingChanges /> : null}
    </aside>
  );
}
