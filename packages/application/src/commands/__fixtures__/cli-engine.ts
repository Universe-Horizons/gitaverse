/**
 * A small git CLI engine for the pipeline's integration tests, built on `Repo.git` of the
 * fixture environment (isolated HOME and config).
 *
 * Application tests may not import `@git-averse/git-cli-engine` (package boundaries allow only
 * kernel/domain/ports and the test packages), so this test-only engine implements exactly the
 * ports the pipeline and the sample handlers use, with plain porcelain/plumbing commands. The
 * production engine (M-14) is exercised against the pipeline end to end by the API e2e tests.
 */
import { existsSync } from 'node:fs';
import { join } from 'node:path';

import {
  parseOid,
  parseRefName,
  parseRepoRelativePath,
  unsafeRepoId,
  unsafeRepoPath,
  type Commit,
  type HeadState,
  type Oid,
  type Ref,
  type RepositoryInfo,
  type StatusCode,
  type StatusEntry,
  type TreeEntry,
} from '@git-averse/domain';
import type { Repo } from '@git-averse/git-fixtures';
import { AppError, err, ok, type ErrorCode, type Result } from '@git-averse/kernel';
import type {
  BlobPort,
  BranchPort,
  CommitLogPort,
  GitEngine,
  Pathspec,
  RefUpdatePort,
  RefsPort,
  RepositoryDiscoveryPort,
  ResetPort,
  StatusPort,
  WorkingTreePort,
} from '@git-averse/ports';

const dec = new TextDecoder();

function e(code: ErrorCode, fallback: string, stderr = ''): Result<never> {
  return err(
    AppError.create({
      code,
      message: { key: `testcli.${code}`, fallback },
      details: { stderrTail: stderr },
    }),
  );
}

function aborted(signal: AbortSignal | undefined): Result<never> | undefined {
  return signal?.aborted === true ? err(AppError.cancelled()) : undefined;
}

function paths(specs: readonly Pathspec[]): string[] {
  return specs.map((s) => s.path);
}

/** The engine; `calls` lists the git subcommands run. */
export function cliEngine(repo: Repo): GitEngine & { readonly calls: string[] } {
  const calls: string[] = [];
  const git = async (args: readonly string[], stdin?: string) => {
    calls.push(args[0] ?? '');
    return repo.git(['--literal-pathspecs', ...args], {
      expectFail: true,
      ...(stdin === undefined ? {} : { stdin }),
    });
  };
  const out = (r: { stdout: Uint8Array }): string => dec.decode(r.stdout);
  const oidOf = (r: { stdout: Uint8Array }): Result<Oid> => parseOid(out(r).trim());

  let info: RepositoryInfo | undefined;
  const discovery: RepositoryDiscoveryPort = {
    async discover() {
      const r = await git([
        'rev-parse',
        '--path-format=absolute',
        '--show-toplevel',
        '--git-dir',
        '--git-common-dir',
      ]);
      if (r.code !== 0) return e('NotARepository', 'not a repository', r.stderr);
      const [top, gitDir, commonDir] = out(r).trim().split('\n');
      info = {
        id: unsafeRepoId(`cli-${top ?? ''}`.replace(/\s/g, '_')),
        worktree: unsafeRepoPath(top ?? repo.path),
        gitDir: unsafeRepoPath(gitDir ?? repo.gitDir),
        commonDir: unsafeRepoPath(commonDir ?? repo.commonDir),
        isBare: false,
        isShallow: false,
        objectFormat: 'sha1',
      };
      return ok(info);
    },
    async head(_repo, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const sym = await git(['symbolic-ref', '-q', 'HEAD']);
      const rev = await git(['rev-parse', '-q', '--verify', 'HEAD']);
      const oid = rev.code === 0 ? oidOf(rev) : undefined;
      if (oid !== undefined && !oid.ok) return oid;
      if (sym.code === 0) {
        const ref = parseRefName(out(sym).trim());
        if (!ref.ok) return ref;
        const h: HeadState =
          oid === undefined
            ? { kind: 'unborn', ref: ref.value }
            : { kind: 'branch', ref: ref.value, oid: oid.value };
        return ok(h);
      }
      return oid === undefined
        ? e('GitFailed', 'no HEAD')
        : ok({ kind: 'detached', oid: oid.value });
    },
    operationState(r) {
      if (existsSync(join(r.gitDir, 'MERGE_HEAD')))
        return Promise.resolve(ok({ kind: 'merge', heads: [] }));
      if (
        existsSync(join(r.gitDir, 'rebase-merge')) ||
        existsSync(join(r.gitDir, 'rebase-apply'))
      ) {
        return Promise.resolve(ok({ kind: 'rebase', interactive: false }));
      }
      return Promise.resolve(ok({ kind: 'none' }));
    },
    init: () => Promise.resolve(e('Unsupported', 'init')),
  };

  const refs: RefsPort = {
    async list(_repo, opts, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git([
        'for-each-ref',
        '--format=%(objectname) %(objecttype) %(refname)',
        ...(opts?.patterns ?? []),
      ]);
      if (r.code !== 0) return e('GitFailed', 'for-each-ref', r.stderr);
      const list: Ref[] = [];
      for (const line of out(r).split('\n')) {
        if (line === '') continue;
        const [oid, type, name] = line.split(' ');
        if (name === undefined || name.startsWith('refs/git-averse/')) continue;
        const o2 = parseOid(oid ?? '');
        const n = parseRefName(name);
        if (!o2.ok || !n.ok) continue;
        list.push({
          name: n.value,
          oid: o2.value,
          objectType: type === 'tag' ? 'tag' : 'commit',
          isHead: false,
        });
      }
      return ok(list);
    },
    enrich: () => Promise.resolve(ok([])),
    stashes: () => Promise.resolve(ok([])),
  };

  const sig = { name: 'x', email: 'x@example.com', time: 0, offsetMinutes: 0 };
  const log: CommitLogPort = {
    async commit(_repo, oid, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(['cat-file', 'commit', oid]);
      if (r.code !== 0) return e('NotFound', 'no such commit', r.stderr);
      const text = out(r);
      const split = text.indexOf('\n\n');
      const headers = text.slice(0, split).split('\n');
      const message = text.slice(split + 2);
      const tree = headers.find((l) => l.startsWith('tree '))?.slice(5) ?? '';
      const parents = headers.filter((l) => l.startsWith('parent ')).map((l) => l.slice(7));
      const t = parseOid(tree);
      if (!t.ok) return t;
      const ps: Oid[] = [];
      for (const p of parents) {
        const po = parseOid(p);
        if (!po.ok) return po;
        ps.push(po.value);
      }
      const nl = message.indexOf('\n');
      const subject = nl < 0 ? message : message.slice(0, nl);
      const body = nl < 0 ? '' : message.slice(nl + 1).replace(/^\n/, '');
      const c: Commit = {
        oid,
        tree: t.value,
        parents: ps,
        author: sig,
        committer: sig,
        subject,
        body,
      };
      return ok(c);
    },
    commits: () => Promise.resolve(e('Unsupported', 'commits')),
    search: () => {
      throw new Error('unused');
    },
    async revParse(_repo, rev, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(['rev-parse', '--verify', '-q', `${rev}^{commit}`]);
      return r.code === 0 ? oidOf(r) : e('UnknownRevision', 'unknown revision');
    },
    mergeBase: () => Promise.resolve(e('Unsupported', 'mergeBase')),
    isAncestor: () => Promise.resolve(e('Unsupported', 'isAncestor')),
    containingRefs: () => Promise.resolve(e('Unsupported', 'containingRefs')),
  };

  const blob: BlobPort = {
    async read(_repo, rev, path, _opts, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(['cat-file', 'blob', `${rev}:${path}`]);
      if (r.code !== 0) return e('NotFound', 'no such blob', r.stderr);
      const oid = await git(['rev-parse', `${rev}:${path}`]);
      const o2 = oidOf(oid);
      if (!o2.ok) return o2;
      return ok({
        oid: o2.value,
        size: r.stdout.byteLength,
        bytes: r.stdout,
        truncated: false,
        info: { isBinary: false, size: r.stdout.byteLength },
      });
    },
    info: () => Promise.resolve(e('Unsupported', 'info')),
    async lsTree(_repo, rev, _path, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(['ls-tree', '-z', rev]);
      if (r.code !== 0) return e('UnknownRevision', 'ls-tree', r.stderr);
      const entries: TreeEntry[] = [];
      for (const rec of out(r).split('\0')) {
        if (rec === '') continue;
        const tab = rec.indexOf('\t');
        const [mode, type, oid] = rec.slice(0, tab).split(' ');
        const p = parseRepoRelativePath(rec.slice(tab + 1));
        const o2 = parseOid(oid ?? '');
        if (!p.ok || !o2.ok) return e('ParseError', 'ls-tree');
        entries.push({
          path: p.value,
          mode: mode ?? '',
          type: type === 'tree' ? 'tree' : type === 'commit' ? 'commit' : 'blob',
          oid: o2.value,
        });
      }
      return ok(entries);
    },
  };

  const status: StatusPort = {
    async status(_repo, opts, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const args = ['status', '--porcelain=v2', '-z', `--untracked-files=${opts.untracked}`];
      if (opts.ignored === true) args.push('--ignored');
      if (opts.paths !== undefined) args.push('--', ...paths(opts.paths));
      const r = await git(args);
      if (r.code !== 0) return e('GitFailed', 'status', r.stderr);
      const recs = out(r).split('\0');
      const entries: StatusEntry[] = [];
      for (let i = 0; i < recs.length; i++) {
        const rec = recs[i] ?? '';
        if (rec === '') continue;
        const kind = rec[0];
        let path: string;
        let x: StatusCode;
        let y: StatusCode;
        let modes = { head: '000000', index: '000000', worktree: '100644' };
        if (kind === '?' || kind === '!') {
          path = rec.slice(2);
          x = kind;
          y = kind;
        } else {
          const f = rec.split(' ');
          const xy = f[1] ?? '..';
          x = xy[0] as StatusCode;
          y = xy[1] as StatusCode;
          if (kind === '1') {
            modes = { head: f[3] ?? '', index: f[4] ?? '', worktree: f[5] ?? '' };
            path = f.slice(8).join(' ');
          } else if (kind === '2') {
            modes = { head: f[3] ?? '', index: f[4] ?? '', worktree: f[5] ?? '' };
            path = f.slice(9).join(' ');
            i++;
          } else {
            path = f.slice(10).join(' ');
          }
        }
        const p = parseRepoRelativePath(path);
        if (!p.ok) continue;
        entries.push({ path: p.value, index: x, worktree: y, modes, pathLossy: false });
      }
      return ok({
        head: { kind: 'unborn' },
        entries,
        operation: { kind: 'none' },
        untrackedMode: opts.untracked,
        truncated: false,
      });
    },
  };

  const refUpdate: RefUpdatePort = {
    async update(_repo, ref, newOid, expectedOld, reason) {
      const args = ['update-ref', '-m', reason, ref, newOid];
      if (expectedOld !== undefined) args.push(expectedOld ?? '0'.repeat(40));
      const r = await git(args);
      if (r.code === 0) return ok(undefined);
      return r.stderr.includes('cannot lock ref')
        ? e('PreconditionFailed', 'ref changed', r.stderr)
        : e('GitFailed', 'update-ref', r.stderr);
    },
    async delete(_repo, ref, expectedOld) {
      const r = await git([
        'update-ref',
        '-d',
        ref,
        ...(expectedOld === undefined ? [] : [expectedOld]),
      ]);
      if (r.code === 0) return ok(undefined);
      return r.stderr.includes('cannot lock ref')
        ? e('PreconditionFailed', 'ref changed', r.stderr)
        : e('GitFailed', 'update-ref -d', r.stderr);
    },
    async symbolicUpdate(_repo, ref, target) {
      const r = await git(['symbolic-ref', ref, target]);
      return r.code === 0 ? ok(undefined) : e('GitFailed', 'symbolic-ref', r.stderr);
    },
    async writeTree() {
      const r = await git(['write-tree']);
      return r.code === 0 ? oidOf(r) : e('Conflict', 'unmerged index', r.stderr);
    },
    async readTree(_repo, treeish, opts) {
      const r = await git(['read-tree', ...(opts.reset === true ? ['--reset'] : []), treeish]);
      return r.code === 0 ? ok(undefined) : e('GitFailed', 'read-tree', r.stderr);
    },
    async commitTree(_repo, tree, parents, message) {
      const r = await git(
        ['commit-tree', tree, ...parents.flatMap((p) => ['-p', p]), '-F', '-'],
        message,
      );
      return r.code === 0 ? oidOf(r) : e('GitFailed', 'commit-tree', r.stderr);
    },
    async mktree(_repo, entries) {
      const input = entries.map((x) => `${x.mode} ${x.type} ${x.oid}\t${x.path}\n`).join('');
      const r = await git(['mktree'], input);
      return r.code === 0 ? oidOf(r) : e('GitFailed', 'mktree', r.stderr);
    },
    async hashObject(_repo, data) {
      const r = await git(['hash-object', '-w', '--stdin'], dec.decode(data));
      return r.code === 0 ? oidOf(r) : e('GitFailed', 'hash-object', r.stderr);
    },
    async updateIndexRefresh() {
      await git(['update-index', '-q', '--refresh']);
      return ok(undefined);
    },
  };

  const unsupported = (name: string) => () => Promise.resolve(e('Unsupported', name));
  const workingTree: WorkingTreePort = {
    async stage(_repo, sel) {
      const r = await git(['add', '-A', ...(sel === 'all' ? [] : ['--', ...paths(sel)])]);
      return r.code === 0 ? ok(undefined) : e('GitFailed', 'add', r.stderr);
    },
    unstage: unsupported('unstage'),
    applyPatch: unsupported('applyPatch'),
    async discard(_repo, specs) {
      const r = await git(['restore', '--worktree', '--', ...paths(specs)]);
      return r.code === 0 ? ok(undefined) : e('GitFailed', 'restore', r.stderr);
    },
    clean: unsupported('clean'),
    async restore(_repo, rev, specs, sides) {
      const args = ['restore', `--source=${rev}`];
      if (sides.staged) args.push('--staged');
      if (sides.worktree) args.push('--worktree');
      const r = await git([...args, '--', ...paths(specs)]);
      return r.code === 0 ? ok(undefined) : e('GitFailed', 'restore', r.stderr);
    },
    removeFromIndex: unsupported('removeFromIndex'),
  };

  const reset: ResetPort = {
    async reset(_repo, opts) {
      const r = await git(['reset', `--${opts.mode}`, opts.target]);
      return r.code === 0 ? ok(undefined) : e('GitFailed', 'reset', r.stderr);
    },
  };

  const branch: BranchPort = {
    create: unsupported('branch.create'),
    delete: unsupported('branch.delete'),
    rename: unsupported('branch.rename'),
    setUpstream: unsupported('branch.setUpstream'),
    async checkout(_repo, opts) {
      const r = await git(['checkout', ...(opts.detach === true ? ['--detach'] : []), opts.target]);
      if (r.code !== 0)
        return e(
          r.stderr.includes('would be overwritten') ? 'WouldOverwrite' : 'GitFailed',
          'checkout',
          r.stderr,
        );
      const h = await discovery.head(info ?? (await mustInfo()));
      return h;
    },
  };

  const mustInfo = async (): Promise<RepositoryInfo> => {
    const r = await discovery.discover(repo.path);
    if (!r.ok) throw new Error('discover failed');
    return r.value;
  };

  // Ports the pipeline never calls: every method answers Unsupported.
  const notUsed = (name: string): never =>
    new Proxy({}, { get: () => () => Promise.resolve(e('Unsupported', name)) }) as never;

  return {
    calls,
    capabilities: {
      version: { major: 2, minor: 43, patch: 0, raw: '2.43.0' },
      aheadBehindFormat: true,
      reftable: false,
      fsmonitorBuiltin: false,
      sparseCone: true,
      executable: repo.gitExecutable,
    },
    discovery,
    graph: notUsed('graph'),
    log,
    refs,
    status,
    diff: notUsed('diff'),
    blob,
    history: notUsed('history'),
    config: notUsed('config'),
    refUpdate,
    workingTree,
    reset,
    branch,
    dispose: () => Promise.resolve(),
  };
}
