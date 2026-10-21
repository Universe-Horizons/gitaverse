/**
 * A copy of the application package's test-only git CLI engine (its `local/__fixtures__`), kept
 * here because packages may not deep-import another package's fixtures and this package may not
 * import the production engine (package-graph.json). Built on the fixture
 * environment's git (isolated HOME and config).
 *
 * The application package may not import `@git-averse/git-cli-engine` (package-graph.json), so
 * this test-only engine implements every port the local handlers use with plain porcelain and
 * plumbing commands, following the port contracts (error codes included). Every call runs in
 * the worktree (or git dir) of the `RepositoryInfo` it is given, so one engine serves the main
 * worktree, linked worktrees and new repositories alike. The production engine (M-14) runs the
 * same commands end to end through the API e2e tests (M-24).
 */
import { existsSync } from 'node:fs';
import { readdir, rename as fsRename, rm, stat, chmod } from 'node:fs/promises';
import { isAbsolute, join, resolve } from 'node:path';

import {
  parseOid,
  parseRefName,
  parseRepoRelativePath,
  unsafeRepoId,
  unsafeRepoPath,
  type Commit,
  type ConfigEntry,
  type DiffLine,
  type FileDiff,
  type HeadState,
  type Hunk,
  type Oid,
  type Ref,
  type RepoRelativePath,
  type RepositoryInfo,
  type Signature,
  type StashRef,
  type StatusCode,
  type StatusEntry,
  type Submodule,
  type TreeEntry,
  type Worktree,
} from '@git-averse/domain';
import type { GitCallResult } from '@git-averse/git-fixtures';
import {
  AppError,
  createResultStream,
  err,
  ok,
  type ErrorCode,
  type Result,
} from '@git-averse/kernel';
import type {
  BlobPort,
  BranchPort,
  CommitLogPort,
  CommitPort,
  ConfigPort,
  DiffPort,
  DiffSpec,
  GitEngine,
  HookInfo,
  HooksPort,
  Pathspec,
  RefsPort,
  RefUpdatePort,
  RepositoryDiscoveryPort,
  ResetPort,
  RevertPort,
  StashPort,
  StatusPort,
  SubmodulePort,
  TagPort,
  WorkingTreePort,
  WorktreePort,
} from '@git-averse/ports';

/** Runs git with the fixture environment (never throws on a non-zero exit). */
export type GitRunner = (
  args: readonly string[],
  o: { readonly cwd: string; readonly stdin?: string },
) => Promise<GitCallResult>;

const dec = new TextDecoder();

function fail(
  code: ErrorCode,
  fallback: string,
  stderr = '',
  extra: Record<string, unknown> = {},
): Result<never> {
  return err(
    AppError.create({
      code,
      message: { key: `testcli.${code}`, fallback },
      details: { stderrTail: stderr, ...extra },
    }),
  );
}

function aborted(signal: AbortSignal | undefined): Result<never> | undefined {
  return signal?.aborted === true ? err(AppError.cancelled()) : undefined;
}

const out = (r: { stdout: Uint8Array }): string => dec.decode(r.stdout);
const paths = (specs: readonly Pathspec[]): string[] => specs.map((s) => s.path);
const short = (ref: string, prefix: string): string =>
  ref.startsWith(prefix) ? ref.slice(prefix.length) : ref;

function oidOf(text: string): Result<Oid> {
  return parseOid(text.trim());
}

function parseSignature(line: string): Signature {
  const m = /^(.*) <(.*)> (\d+) ([+-])(\d\d)(\d\d)$/.exec(line);
  if (m === null) return { name: line, email: '', time: 0, offsetMinutes: 0 };
  const sign = m[4] === '-' ? -1 : 1;
  return {
    name: m[1] ?? '',
    email: m[2] ?? '',
    time: Number(m[3]),
    offsetMinutes: sign * (Number(m[5]) * 60 + Number(m[6])),
  };
}

/** Parses `git diff` output of one file into a `FileDiff` (`DiffLine.text` keeps a CR). */
export function parseFileDiff(text: string, path: RepoRelativePath): FileDiff {
  const lines = text.split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  let status: FileDiff['status'] = 'M';
  let binary = false;
  let modeOld: string | undefined;
  let modeNew: string | undefined;
  const hunks: Hunk[] = [];
  let current: { header: Hunk['header']; lines: DiffLine[] } | undefined;
  let oldNo = 0;
  let newNo = 0;
  const noNl = { old: false, new: false };
  for (const line of lines) {
    if (current === undefined || line.startsWith('@@') || line.startsWith('diff --git')) {
      const h = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/.exec(line);
      if (h !== null) {
        if (current !== undefined) hunks.push({ header: current.header, lines: current.lines });
        const header = {
          oldStart: Number(h[1]),
          oldLines: h[2] === undefined ? 1 : Number(h[2]),
          newStart: Number(h[3]),
          newLines: h[4] === undefined ? 1 : Number(h[4]),
          ...(h[5] === undefined || h[5] === '' ? {} : { section: h[5] }),
        };
        current = { header, lines: [] };
        oldNo = header.oldStart;
        newNo = header.newStart;
        continue;
      }
      if (line.startsWith('new file mode ')) {
        status = 'A';
        modeNew = line.slice(14);
      } else if (line.startsWith('deleted file mode ')) {
        status = 'D';
        modeOld = line.slice(18);
      } else if (line.startsWith('old mode ')) modeOld = line.slice(9);
      else if (line.startsWith('new mode ')) modeNew = line.slice(9);
      else if (line.startsWith('index ')) {
        const m = / (\d{6})$/.exec(line);
        if (m !== null) {
          modeOld ??= m[1];
          modeNew ??= m[1];
        }
      } else if (line.startsWith('Binary files')) binary = true;
      continue;
    }
    const kind = line[0];
    const body = line.slice(1);
    if (kind === '\\') {
      const last = current.lines[current.lines.length - 1];
      if (last !== undefined) {
        current.lines[current.lines.length - 1] = { ...last, noNewline: true };
        if (last.kind !== 'add') noNl.old = true;
        if (last.kind !== 'del') noNl.new = true;
      }
      continue;
    }
    if (kind === '+') current.lines.push({ kind: 'add', text: body, newNo: newNo++ });
    else if (kind === '-') current.lines.push({ kind: 'del', text: body, oldNo: oldNo++ });
    else current.lines.push({ kind: 'context', text: body, oldNo: oldNo++, newNo: newNo++ });
  }
  if (current !== undefined) hunks.push({ header: current.header, lines: current.lines });
  const all = hunks.flatMap((h) => h.lines);
  const crlf = all.filter((l) => l.text.endsWith('\r')).length;
  return {
    path,
    status,
    binary,
    ...(modeOld === undefined ? {} : { modeOld }),
    ...(modeNew === undefined ? {} : { modeNew }),
    hunks,
    eol: crlf === 0 ? 'lf' : crlf === all.length ? 'crlf' : 'mixed',
    truncated: false,
    noNewlineAtEof: noNl,
  };
}

/** The engine (every port), plus the list of git subcommands it ran. */
export function cliEngine(run: GitRunner): GitEngine & { readonly calls: string[] } {
  const calls: string[] = [];
  const cwdOf = (repo: RepositoryInfo): string => repo.worktree ?? repo.gitDir;
  const git = (repo: RepositoryInfo | string, args: readonly string[], stdin?: string) => {
    calls.push(args[0] ?? '');
    const cwd = typeof repo === 'string' ? repo : cwdOf(repo);
    // `git stash` uses magic pathspecs (`:/`) internally, which literal pathspecs would break.
    const literal = args[0] === 'stash' ? [] : ['--literal-pathspecs'];
    return run([...literal, '-c', 'core.quotePath=false', ...args], {
      cwd,
      ...(stdin === undefined ? {} : { stdin }),
    });
  };
  const errorText = (r: GitCallResult): string => `${r.stderr}${out(r)}`;

  const discovery: RepositoryDiscoveryPort = {
    async discover(path) {
      const bare = await git(path, ['rev-parse', '--is-bare-repository']);
      if (bare.code !== 0) return fail('NotARepository', 'not a repository', bare.stderr);
      const isBare = out(bare).trim() === 'true';
      const r = await git(path, [
        'rev-parse',
        '--path-format=absolute',
        '--git-dir',
        '--git-common-dir',
        ...(isBare ? [] : ['--show-toplevel']),
      ]);
      if (r.code !== 0) return fail('NotARepository', 'not a repository', r.stderr);
      const [gitDir = '', commonDir = '', top] = out(r).trim().split('\n');
      const format = await git(path, ['rev-parse', '--show-object-format']);
      return ok({
        id: unsafeRepoId(`cli:${commonDir}:${top ?? gitDir}`.replace(/\s/g, '_')),
        worktree: top === undefined ? null : unsafeRepoPath(top),
        gitDir: unsafeRepoPath(gitDir),
        commonDir: unsafeRepoPath(commonDir),
        isBare,
        isShallow: existsSync(join(commonDir, 'shallow')),
        objectFormat: out(format).trim() === 'sha256' ? 'sha256' : 'sha1',
      });
    },
    async head(repo, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const sym = await git(repo, ['symbolic-ref', '-q', 'HEAD']);
      const rev = await git(repo, ['rev-parse', '-q', '--verify', 'HEAD']);
      const oid = rev.code === 0 ? oidOf(out(rev)) : undefined;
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
        ? fail('GitFailed', 'no HEAD')
        : ok({ kind: 'detached', oid: oid.value });
    },
    operationState(repo) {
      const at = (f: string) => existsSync(join(repo.gitDir, f));
      if (at('rebase-merge') || at('rebase-apply'))
        return Promise.resolve(ok({ kind: 'rebase', interactive: false }));
      if (at('MERGE_HEAD')) return Promise.resolve(ok({ kind: 'merge', heads: [] }));
      if (at('CHERRY_PICK_HEAD'))
        return Promise.resolve(ok({ kind: 'cherryPick', head: '0'.repeat(40) as Oid }));
      if (at('REVERT_HEAD'))
        return Promise.resolve(ok({ kind: 'revert', head: '0'.repeat(40) as Oid }));
      if (at('BISECT_LOG')) return Promise.resolve(ok({ kind: 'bisect' }));
      return Promise.resolve(ok({ kind: 'none' }));
    },
    async init(path, opts) {
      const r = await git(resolve(path, '..'), [
        'init',
        '-q',
        ...(opts.bare === true ? ['--bare'] : []),
        ...(opts.initialBranch === undefined ? [] : ['-b', opts.initialBranch]),
        ...(opts.objectFormat === undefined ? [] : [`--object-format=${opts.objectFormat}`]),
        path,
      ]);
      if (r.code !== 0) return fail('GitFailed', 'init', r.stderr);
      return discovery.discover(path);
    },
  };

  const refFormat = '%(objectname)%00%(objecttype)%00%(refname)%00%(upstream)%00%(*objectname)';
  const refs: RefsPort = {
    async list(repo, opts, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(repo, [
        'for-each-ref',
        `--format=${refFormat}`,
        ...(opts?.patterns ?? []),
      ]);
      if (r.code !== 0) return fail('GitFailed', 'for-each-ref', r.stderr);
      const sym = await git(repo, ['symbolic-ref', '-q', 'HEAD']);
      const headRef = sym.code === 0 ? out(sym).trim() : '';
      const list: Ref[] = [];
      for (const line of out(r).split('\n')) {
        if (line === '') continue;
        const [oid = '', type = '', name = '', upstream = '', peeled = ''] = line.split('\0');
        if (name.startsWith('refs/git-averse/')) continue;
        const o2 = parseOid(oid);
        const n = parseRefName(name);
        if (!o2.ok || !n.ok) continue;
        const up = upstream === '' ? undefined : parseRefName(upstream);
        const pe = peeled === '' ? undefined : parseOid(peeled);
        list.push({
          name: n.value,
          oid: o2.value,
          objectType:
            type === 'tag' ? 'tag' : type === 'tree' ? 'tree' : type === 'blob' ? 'blob' : 'commit',
          isHead: name === headRef,
          ...(up?.ok === true ? { upstream: up.value } : {}),
          ...(pe?.ok === true ? { peeled: pe.value } : {}),
        });
      }
      return ok(list);
    },
    async enrich(repo, names, fields) {
      const listed = await refs.list(repo, { patterns: [...names] });
      if (!listed.ok) return listed;
      if (!fields.includes('annotation')) return listed;
      const outRefs: Ref[] = [];
      for (const ref of listed.value) {
        if (!names.includes(ref.name) || ref.objectType !== 'tag') {
          outRefs.push(ref);
          continue;
        }
        const r = await git(repo, [
          'for-each-ref',
          '--format=%(contents:subject)%00%(contents:body)',
          ref.name,
        ]);
        const [subject = '', body = ''] = out(r).replace(/\n$/, '').split('\0');
        outRefs.push({ ...ref, annotation: { subject, body } });
      }
      return ok(outRefs);
    },
    async stashes(repo, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(repo, ['stash', 'list', '--format=%gd%x00%H%x00%P%x00%ct%x00%gs']);
      if (r.code !== 0) return ok([]);
      const list: StashRef[] = [];
      for (const line of out(r).split('\n')) {
        if (line === '') continue;
        const [gd = '', oid = '', parents = '', ct = '0', gs = ''] = line.split('\0');
        const index = Number(/\{(\d+)\}/.exec(gd)?.[1] ?? '-1');
        const [base = '', idx = '', untracked] = parents.split(' ');
        list.push({
          index,
          oid: oid as Oid,
          baseOid: base as Oid,
          indexOid: idx as Oid,
          ...(untracked === undefined ? {} : { untrackedOid: untracked as Oid }),
          message: gs,
          time: Number(ct),
        });
      }
      return ok(list);
    },
  };

  const log: CommitLogPort = {
    async commit(repo, oid, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(repo, ['cat-file', 'commit', oid]);
      if (r.code !== 0) return fail('NotFound', 'no such commit', r.stderr);
      const text = out(r);
      const split = text.indexOf('\n\n');
      const headers = text.slice(0, split).split('\n');
      const message = text.slice(split + 2);
      const tree = oidOf(headers.find((l) => l.startsWith('tree '))?.slice(5) ?? '');
      if (!tree.ok) return tree;
      const parents: Oid[] = [];
      for (const p of headers.filter((l) => l.startsWith('parent '))) {
        const po = oidOf(p.slice(7));
        if (!po.ok) return po;
        parents.push(po.value);
      }
      const nl = message.indexOf('\n');
      const c: Commit = {
        oid,
        tree: tree.value,
        parents,
        author: parseSignature(headers.find((l) => l.startsWith('author '))?.slice(7) ?? ''),
        committer: parseSignature(headers.find((l) => l.startsWith('committer '))?.slice(10) ?? ''),
        subject: nl < 0 ? message : message.slice(0, nl),
        body: nl < 0 ? '' : message.slice(nl + 1).replace(/^\n/, ''),
      };
      return ok(c);
    },
    commits: () => Promise.resolve(fail('Unsupported', 'commits')),
    // Only `refs` and `limit` (what the reset precondition uses), like `git log --date-order`.
    search: (repo, q, o) =>
      createResultStream(
        async (push) => {
          const revs = q.refs === undefined || q.refs === 'all' ? ['HEAD'] : [...q.refs];
          const limit = q.limit === undefined ? [] : [`--max-count=${String(q.limit)}`];
          const r = await git(repo, ['log', '--date-order', '--format=%H %P', ...limit, ...revs]);
          if (r.code !== 0) return fail('UnknownRevision', 'log', r.stderr);
          let count = 0;
          for (const line of out(r).split('\n')) {
            if (line === '') continue;
            const [oid = '', ...parents] = line.split(' ');
            await push({
              oid: oid as Oid,
              parents: parents.filter((x) => x !== '') as Oid[],
              author: parseSignature(''),
              subject: '',
            });
            count++;
          }
          return ok({ count, partial: false });
        },
        o?.signal === undefined ? {} : { signal: o.signal },
      ),
    async revParse(repo, rev, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const r = await git(repo, [
        'rev-parse',
        '--verify',
        '-q',
        '--end-of-options',
        `${rev}^{commit}`,
      ]);
      return r.code === 0 ? oidOf(out(r)) : fail('UnknownRevision', 'unknown revision', r.stderr);
    },
    async mergeBase(repo, a, b) {
      const r = await git(repo, ['merge-base', a, b]);
      if (r.code === 1) return ok(null);
      return r.code === 0 ? oidOf(out(r)) : fail('GitFailed', 'merge-base', r.stderr);
    },
    async isAncestor(repo, a, b) {
      const r = await git(repo, ['merge-base', '--is-ancestor', a, b]);
      if (r.code === 0) return ok(true);
      if (r.code === 1) return ok(false);
      return fail('UnknownRevision', 'is-ancestor', r.stderr);
    },
    async containingRefs(repo, oid, kind) {
      const prefix =
        kind === 'remote' ? 'refs/remotes' : kind === 'tag' ? 'refs/tags' : 'refs/heads';
      const r = await git(repo, ['for-each-ref', '--format=%(refname)', '--contains', oid, prefix]);
      if (r.code !== 0) return fail('GitFailed', 'contains', r.stderr);
      const names = [];
      for (const n of out(r).split('\n')) {
        if (n === '') continue;
        const ref = parseRefName(n);
        if (ref.ok) names.push(ref.value);
      }
      return ok(names);
    },
  };

  const diffArgs = (spec: DiffSpec): string[] | undefined => {
    switch (spec.kind) {
      case 'worktree':
        return ['diff'];
      case 'index':
        return ['diff', '--cached'];
      case 'head':
        return ['diff', 'HEAD'];
      case 'commit':
        return ['diff-tree', '-p', '--root', '-r', spec.oid];
      case 'range':
        return ['diff', spec.from, spec.to];
      case 'stash':
        return ['diff', `stash@{${String(spec.index)}}^1`, `stash@{${String(spec.index)}}`];
      case 'commitVsWorktree':
        return ['diff', spec.oid];
    }
  };
  const diff: DiffPort = {
    async summary(repo, spec, _opts, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const base = diffArgs(spec) ?? ['diff'];
      const args =
        base[0] === 'diff-tree'
          ? ['diff-tree', '--root', '-r', '--name-status', '--no-renames', base[4] ?? '']
          : [...base, '--name-status', '--no-renames'];
      const r = await git(repo, args);
      if (r.code !== 0) return fail('GitFailed', 'diff', r.stderr);
      const files = [];
      for (const line of out(r).split('\n')) {
        const m = /^([AMDT])\t(.*)$/.exec(line);
        if (m === null) continue;
        const p = parseRepoRelativePath(m[2] ?? '');
        if (!p.ok) continue;
        files.push({ path: p.value, status: (m[1] ?? 'M') as 'M', binary: false });
      }
      return ok({ files, truncated: false });
    },
    async file(repo, spec, path, opts, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const base = diffArgs(spec) ?? ['diff'];
      const r = await git(repo, [
        ...base,
        `-U${String(opts.context ?? 3)}`,
        '--no-color',
        '--no-ext-diff',
        '--',
        path,
      ]);
      if (r.code !== 0) return fail('GitFailed', 'diff', r.stderr);
      return ok(parseFileDiff(out(r), path));
    },
    patch: () => {
      throw new Error('patch is not used by the local services');
    },
    combinedSummary: () => Promise.resolve(fail('Unsupported', 'combinedSummary')),
  };

  const blob: BlobPort = {
    async read(repo, rev, path) {
      const r = await git(repo, ['cat-file', 'blob', `${rev}:${path}`]);
      if (r.code !== 0) return fail('NotFound', 'no such blob', r.stderr);
      const id = await git(repo, ['rev-parse', `${rev}:${path}`]);
      const oid = oidOf(out(id));
      if (!oid.ok) return oid;
      return ok({
        oid: oid.value,
        size: r.stdout.byteLength,
        bytes: r.stdout,
        truncated: false,
        info: { isBinary: false, size: r.stdout.byteLength },
      });
    },
    info: () => Promise.resolve(fail('Unsupported', 'info')),
    async lsTree(repo, rev) {
      const r = await git(repo, ['ls-tree', '-z', rev]);
      if (r.code !== 0) return fail('UnknownRevision', 'ls-tree', r.stderr);
      const entries: TreeEntry[] = [];
      for (const rec of out(r).split('\0')) {
        if (rec === '') continue;
        const tab = rec.indexOf('\t');
        const [mode = '', type = '', oid = ''] = rec.slice(0, tab).split(' ');
        const p = parseRepoRelativePath(rec.slice(tab + 1));
        const o2 = parseOid(oid);
        if (!p.ok || !o2.ok) return fail('ParseError', 'ls-tree');
        entries.push({
          path: p.value,
          mode,
          type: type === 'tree' ? 'tree' : type === 'commit' ? 'commit' : 'blob',
          oid: o2.value,
        });
      }
      return ok(entries);
    },
  };

  const status: StatusPort = {
    async status(repo, opts, o) {
      const bad = aborted(o?.signal);
      if (bad) return bad;
      const args = ['status', '--porcelain=v2', '-z', `--untracked-files=${opts.untracked}`];
      if (opts.ignored === true) args.push('--ignored=matching');
      if (opts.paths !== undefined) args.push('--', ...paths(opts.paths));
      const r = await git(repo, args);
      if (r.code !== 0) return fail('GitFailed', 'status', r.stderr);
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
        let conflict = false;
        if (kind === '?' || kind === '!') {
          path = rec.slice(2);
          x = kind;
          y = kind;
        } else {
          const f = rec.split(' ');
          const xy = f[1] ?? '..';
          // Porcelain v2 status letters are exactly `StatusCode` values.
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
            conflict = true;
            path = f.slice(10).join(' ');
          }
        }
        const p = parseRepoRelativePath(path.replace(/\/$/, ''));
        if (!p.ok) continue;
        entries.push({
          path: p.value,
          index: x,
          worktree: y,
          modes,
          pathLossy: false,
          ...(conflict ? { conflict: 'bothModified' as const } : {}),
        });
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

  const config: ConfigPort = {
    async list(repo) {
      const r = await git(repo ?? '.', ['config', '--list', '--show-scope', '-z']);
      if (r.code !== 0) return fail('GitFailed', 'config', r.stderr);
      const parts = out(r).split('\0');
      const entries: ConfigEntry[] = [];
      for (let i = 0; i + 1 < parts.length; i += 2) {
        const scope = parts[i] ?? '';
        const kv = parts[i + 1] ?? '';
        const nl = kv.indexOf('\n');
        entries.push({
          key: nl < 0 ? kv : kv.slice(0, nl),
          value: nl < 0 ? '' : kv.slice(nl + 1),
          scope: (['system', 'global', 'local', 'worktree', 'command'].includes(scope)
            ? scope
            : 'local') as ConfigEntry['scope'],
          origin: '',
        });
      }
      return ok(entries);
    },
    async get(repo, key) {
      const r = await git(repo, ['config', '--get', key]);
      if (r.code === 1) return ok(null);
      return r.code === 0 ? ok(out(r).replace(/\n$/, '')) : fail('GitFailed', 'config', r.stderr);
    },
    async set(repo, key, value, scope) {
      const r = await git(repo, ['config', `--${scope}`, key, value]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'config', r.stderr);
    },
    async unset(repo, key, scope) {
      const r = await git(repo, ['config', `--${scope}`, '--unset-all', key]);
      return r.code === 0 || r.code === 5 ? ok(undefined) : fail('GitFailed', 'config', r.stderr);
    },
  };

  const refUpdate: RefUpdatePort = {
    async update(repo, ref, newOid, expectedOld, reason) {
      const args = ['update-ref', '-m', reason, ref, newOid];
      if (expectedOld !== undefined) args.push(expectedOld ?? '0'.repeat(40));
      const r = await git(repo, args);
      if (r.code === 0) return ok(undefined);
      return r.stderr.includes('cannot lock ref')
        ? fail('PreconditionFailed', 'ref changed', r.stderr)
        : fail('GitFailed', 'update-ref', r.stderr);
    },
    async delete(repo, ref, expectedOld) {
      const r = await git(repo, [
        'update-ref',
        '-d',
        ref,
        ...(expectedOld === undefined ? [] : [expectedOld]),
      ]);
      if (r.code === 0) return ok(undefined);
      return r.stderr.includes('cannot lock ref')
        ? fail('PreconditionFailed', 'ref changed', r.stderr)
        : fail('GitFailed', 'update-ref -d', r.stderr);
    },
    async symbolicUpdate(repo, ref, target) {
      const r = await git(repo, ['symbolic-ref', ref, target]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'symbolic-ref', r.stderr);
    },
    async writeTree(repo) {
      const r = await git(repo, ['write-tree']);
      return r.code === 0 ? oidOf(out(r)) : fail('Conflict', 'unmerged index', r.stderr);
    },
    async readTree(repo, treeish, opts) {
      const r = await git(repo, [
        'read-tree',
        ...(opts.reset === true ? ['--reset'] : []),
        treeish,
      ]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'read-tree', r.stderr);
    },
    async commitTree(repo, tree, parents, message) {
      const r = await git(
        repo,
        ['commit-tree', tree, ...parents.flatMap((p) => ['-p', p]), '-F', '-'],
        message,
      );
      return r.code === 0 ? oidOf(out(r)) : fail('GitFailed', 'commit-tree', r.stderr);
    },
    async mktree(repo, entries) {
      const input = entries.map((x) => `${x.mode} ${x.type} ${x.oid}\t${x.path}\n`).join('');
      const r = await git(repo, ['mktree'], input);
      return r.code === 0 ? oidOf(out(r)) : fail('GitFailed', 'mktree', r.stderr);
    },
    async hashObject(repo, data) {
      const r = await git(repo, ['hash-object', '-w', '--stdin'], dec.decode(data));
      return r.code === 0 ? oidOf(out(r)) : fail('GitFailed', 'hash-object', r.stderr);
    },
    async updateIndexRefresh(repo) {
      await git(repo, ['update-index', '-q', '--refresh']);
      return ok(undefined);
    },
  };

  const headBorn = async (repo: RepositoryInfo): Promise<boolean> =>
    (await git(repo, ['rev-parse', '-q', '--verify', 'HEAD'])).code === 0;

  const workingTree: WorkingTreePort = {
    async stage(repo, sel) {
      const r = await git(repo, ['add', '-A', ...(sel === 'all' ? [] : ['--', ...paths(sel)])]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'add', r.stderr);
    },
    async unstage(repo, sel) {
      const targets = sel === 'all' ? ['.'] : paths(sel);
      const r = (await headBorn(repo))
        ? await git(repo, ['reset', '-q', '--', ...targets])
        : await git(repo, ['rm', '--cached', '-r', '-q', '--ignore-unmatch', '--', ...targets]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'unstage', r.stderr);
    },
    async applyPatch(repo, patch, opts) {
      const args = ['apply', '--whitespace=nowarn'];
      if (opts.index && opts.worktree) args.push('--index');
      else if (opts.index) args.push('--cached');
      if (opts.reverse) args.push('-R');
      if (opts.check === true) args.push('--check');
      args.push('-');
      const r = await git(repo, args, patch);
      return r.code === 0 ? ok(undefined) : fail('Conflict', 'patch does not apply', r.stderr);
    },
    async discard(repo, specs, sides) {
      const args = ['restore'];
      if (sides.staged) args.push('--staged', '--source=HEAD');
      if (sides.worktree) args.push('--worktree');
      const r = await git(repo, [...args, '--', ...paths(specs)]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'restore', r.stderr);
    },
    async clean(repo, specs, opts) {
      const args = ['clean', opts.dryRun === true ? '-n' : '-f'];
      if (opts.directories) args.push('-d');
      if (opts.ignored) args.push('-x');
      if (specs !== undefined) args.push('--', ...paths(specs));
      const r = await git(repo, args);
      if (r.code !== 0) return fail('GitFailed', 'clean', r.stderr);
      const removed: RepoRelativePath[] = [];
      for (const line of out(r).split('\n')) {
        const m = /^(?:Removing|Would remove) (.*)$/.exec(line);
        const p = m === null ? undefined : parseRepoRelativePath((m[1] ?? '').replace(/\/$/, ''));
        if (p?.ok === true) removed.push(p.value);
      }
      return ok(removed);
    },
    async restore(repo, rev, specs, sides) {
      const args = ['restore', `--source=${rev}`];
      if (sides.staged) args.push('--staged');
      if (sides.worktree) args.push('--worktree');
      const r = await git(repo, [...args, '--', ...paths(specs)]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'restore', r.stderr);
    },
    async removeFromIndex(repo, specs) {
      const r = await git(repo, ['rm', '--cached', '-r', '-q', '--', ...paths(specs)]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'rm', r.stderr);
    },
  };

  const hooksDir = async (repo: RepositoryInfo): Promise<string> => {
    const r = await git(repo, ['rev-parse', '--git-path', 'hooks']);
    const p = out(r).trim();
    return isAbsolute(p) ? p : resolve(cwdOf(repo), p);
  };

  const hooks: HooksPort = {
    async list(repo) {
      const dir = await hooksDir(repo);
      let names: string[];
      try {
        names = await readdir(dir);
      } catch {
        return ok([]);
      }
      const byName = new Map<string, HookInfo>();
      for (const n of names.sort()) {
        if (n.endsWith('.sample')) {
          const base = n.slice(0, -7);
          if (!byName.has(base))
            byName.set(base, { name: base, path: join(dir, n), enabled: false });
          continue;
        }
        const s = await stat(join(dir, n));
        byName.set(n, { name: n, path: join(dir, n), enabled: (s.mode & 0o111) !== 0 });
      }
      return ok([...byName.values()]);
    },
    hooksPath: async (repo) => ok(await hooksDir(repo)),
    async setEnabled(repo, name, enabled) {
      if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name)) return fail('InvalidArgument', 'hook name');
      const dir = await hooksDir(repo);
      const active = join(dir, name);
      const sample = `${active}.sample`;
      if (enabled) {
        if (existsSync(active)) {
          await chmod(active, 0o755);
          return ok(undefined);
        }
        if (!existsSync(sample)) return fail('NotFound', 'no such hook');
        await fsRename(sample, active);
        await chmod(active, 0o755);
        return ok(undefined);
      }
      if (!existsSync(active))
        return existsSync(sample) ? ok(undefined) : fail('NotFound', 'no such hook');
      await fsRename(active, sample);
      return ok(undefined);
    },
  };

  const commitHooks = new Set(['pre-commit', 'commit-msg', 'prepare-commit-msg']);
  const commit: CommitPort = {
    async commit(repo, opts) {
      const args = ['commit', '-q', '-F', '-', '--cleanup=strip'];
      if (opts.amend === true) args.push('--amend');
      if (opts.noVerify === true) args.push('--no-verify');
      if (opts.sign === true) args.push('-S');
      else if (opts.sign === false) args.push('--no-gpg-sign');
      if (opts.allowEmpty === true) args.push('--allow-empty');
      const r = await git(repo, args, opts.message);
      if (r.code !== 0) {
        const text = errorText(r);
        if (/nothing to commit|no changes added to commit|nothing added to commit/.test(text)) {
          return fail('NothingToCommit', 'nothing to commit', r.stderr);
        }
        const listed = await hooks.list(repo);
        const active = listed.ok
          ? listed.value.filter((h) => h.enabled && commitHooks.has(h.name))
          : [];
        if (active.length > 0) {
          return fail('HookRejected', 'hook rejected', r.stderr, {
            hookOutput: text,
            hooks: active.map((h) => h.name),
          });
        }
        return fail('GitFailed', 'commit', r.stderr);
      }
      const head = await git(repo, ['rev-parse', 'HEAD']);
      return oidOf(out(head));
    },
    verify: () => Promise.resolve(fail('Unsupported', 'verify')),
  };

  const refOf = async (repo: RepositoryInfo, name: string): Promise<Result<Ref>> => {
    const listed = await refs.list(repo, { patterns: [name] });
    if (!listed.ok) return listed;
    const found = listed.value.find((r) => r.name === name);
    return found === undefined ? fail('NotFound', 'ref missing') : ok(found);
  };

  const branch: BranchPort = {
    async create(repo, opts) {
      const r = await git(repo, [
        'branch',
        ...(opts.force === true ? ['-f'] : []),
        ...(opts.track === true ? ['--track'] : ['--no-track']),
        short(opts.name, 'refs/heads/'),
        ...(opts.startPoint === undefined ? [] : [opts.startPoint]),
      ]);
      if (r.code !== 0) {
        return r.stderr.includes('already exists') || r.stderr.includes('used by worktree')
          ? fail('PreconditionFailed', 'exists', r.stderr)
          : fail('GitFailed', 'branch', r.stderr);
      }
      return refOf(repo, opts.name);
    },
    async delete(repo, opts) {
      const r = await git(repo, [
        'branch',
        opts.force === true ? '-D' : '-d',
        short(opts.name, 'refs/heads/'),
      ]);
      if (r.code === 0) return ok(undefined);
      if (r.stderr.includes('not found')) return fail('NotFound', 'no branch', r.stderr);
      return fail('PreconditionFailed', 'cannot delete', r.stderr);
    },
    async rename(repo, opts) {
      const r = await git(repo, [
        'branch',
        opts.force === true ? '-M' : '-m',
        short(opts.from, 'refs/heads/'),
        short(opts.to, 'refs/heads/'),
      ]);
      if (r.code !== 0) {
        return r.stderr.includes('already exists')
          ? fail('PreconditionFailed', 'exists', r.stderr)
          : fail('GitFailed', 'rename', r.stderr);
      }
      return refOf(repo, opts.to);
    },
    async checkout(repo, opts) {
      const args = ['checkout', '-q'];
      if (opts.force === true) args.push('-f');
      if (opts.merge === true) args.push('-m');
      if (opts.detach === true) args.push('--detach');
      if (opts.createBranch !== undefined) args.push('-b', short(opts.createBranch, 'refs/heads/'));
      const target =
        opts.target.startsWith('refs/heads/') &&
        opts.createBranch === undefined &&
        opts.detach !== true
          ? short(opts.target, 'refs/heads/')
          : opts.target;
      const r = await git(repo, [...args, target, '--']);
      if (r.code !== 0) {
        return fail(
          /would be overwritten|overwritten by checkout/.test(r.stderr)
            ? 'WouldOverwrite'
            : 'GitFailed',
          'checkout',
          r.stderr,
        );
      }
      return discovery.head(repo);
    },
    async setUpstream(repo, opts) {
      const b = short(opts.branch, 'refs/heads/');
      const r =
        opts.upstream === null
          ? await git(repo, ['branch', '--unset-upstream', b])
          : await git(repo, [
              'branch',
              `--set-upstream-to=${short(short(opts.upstream, 'refs/remotes/'), 'refs/heads/')}`,
              b,
            ]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'upstream', r.stderr);
    },
  };

  const tag: TagPort = {
    async create(repo, opts) {
      const args = ['tag'];
      if (opts.force === true) args.push('-f');
      if (opts.message !== undefined) args.push('-a', '-F', '-');
      if (opts.sign === true) args.push('-s');
      args.push(short(opts.name, 'refs/tags/'));
      if (opts.target !== undefined) args.push(opts.target);
      const r = await git(repo, args, opts.message);
      if (r.code !== 0)
        return r.stderr.includes('already exists')
          ? fail('PreconditionFailed', 'exists', r.stderr)
          : fail('GitFailed', 'tag', r.stderr);
      return refOf(repo, opts.name);
    },
    async delete(repo, name) {
      const r = await git(repo, ['tag', '-d', short(name, 'refs/tags/')]);
      return r.code === 0 ? ok(undefined) : fail('NotFound', 'no tag', r.stderr);
    },
  };

  const stashEntry = async (repo: RepositoryInfo, index: number): Promise<Result<StashRef>> => {
    const listed = await refs.stashes(repo);
    if (!listed.ok) return listed;
    const e = listed.value.find((s) => s.index === index);
    return e === undefined ? fail('NotFound', 'no stash') : ok(e);
  };
  const stashFailure = (r: GitCallResult): Result<never> => {
    const text = errorText(r);
    if (/is not a valid reference|only has \d+ entr/.test(text))
      return fail('NotFound', 'no stash', r.stderr);
    if (/CONFLICT|conflict|could not restore|would be overwritten|already exists/i.test(text))
      return fail('Conflict', 'stash conflict', r.stderr);
    return fail('GitFailed', 'stash', r.stderr);
  };
  const stash: StashPort = {
    async push(repo, opts) {
      const before = await refs.stashes(repo);
      const args = ['stash', 'push', '-q'];
      if (opts.message !== undefined) args.push('-m', opts.message);
      if (opts.includeUntracked === true) args.push('-u');
      if (opts.keepIndex === true) args.push('--keep-index');
      if (opts.staged === true) args.push('--staged');
      if (opts.paths !== undefined) args.push('--', ...paths(opts.paths));
      const r = await git(repo, args);
      if (r.code !== 0) return fail('GitFailed', 'stash push', r.stderr);
      const after = await refs.stashes(repo);
      if (!after.ok) return after;
      const top = after.value.find((s) => s.index === 0);
      if (top === undefined || (before.ok && before.value[0]?.oid === top.oid)) return ok(null);
      return ok(top);
    },
    async apply(repo, index, opts) {
      const r = await git(repo, [
        'stash',
        'apply',
        '-q',
        ...(opts.reinstateIndex === true ? ['--index'] : []),
        `stash@{${String(index)}}`,
      ]);
      return r.code === 0 ? ok(undefined) : stashFailure(r);
    },
    async pop(repo, index, opts) {
      const r = await git(repo, [
        'stash',
        'pop',
        '-q',
        ...(opts.reinstateIndex === true ? ['--index'] : []),
        `stash@{${String(index)}}`,
      ]);
      return r.code === 0 ? ok(undefined) : stashFailure(r);
    },
    async drop(repo, index) {
      const r = await git(repo, ['stash', 'drop', '-q', `stash@{${String(index)}}`]);
      return r.code === 0 ? ok(undefined) : stashFailure(r);
    },
    async applyPaths(repo, index, specs, opts) {
      const e = await stashEntry(repo, index);
      if (!e.ok) return e;
      const r = await git(repo, [
        'restore',
        `--source=${e.value.oid}`,
        ...(opts.staged === true ? ['--staged'] : []),
        '--worktree',
        '--',
        ...paths(specs),
      ]);
      return r.code === 0 ? ok(undefined) : stashFailure(r);
    },
    async rename(repo, index, message) {
      const listed = await refs.stashes(repo);
      if (!listed.ok) return listed;
      const entries = [...listed.value].sort((a, b) => a.index - b.index);
      const target = entries[index];
      if (target === undefined) return fail('NotFound', 'no stash');
      const c = await log.commit(repo, target.oid);
      if (!c.ok) return c;
      const created = await refUpdate.commitTree(
        repo,
        c.value.tree,
        c.value.parents,
        `${message}\n`,
      );
      if (!created.ok) return created;
      for (let i = 0; i <= index; i++) {
        const d = await git(repo, ['stash', 'drop', '-q', 'stash@{0}']);
        if (d.code !== 0) return stashFailure(d);
      }
      for (let i = index; i >= 0; i--) {
        const e = entries[i];
        if (e === undefined) continue;
        const oid = i === index ? created.value : e.oid;
        const msg = i === index ? message : e.message;
        const s = await git(repo, ['stash', 'store', '-q', '-m', msg, oid]);
        if (s.code !== 0) return stashFailure(s);
      }
      return stashEntry(repo, index);
    },
    async create(repo, specs) {
      const r = await git(repo, [
        'stash',
        'create',
        ...(specs === undefined ? [] : ['--', ...paths(specs)]),
      ]);
      if (r.code !== 0) return fail('GitFailed', 'stash create', r.stderr);
      const t = out(r).trim();
      return t === '' ? ok(null) : oidOf(t);
    },
    async store(repo, oid, message) {
      const r = await git(repo, ['stash', 'store', '-q', '-m', message, oid]);
      return r.code === 0 ? ok(undefined) : stashFailure(r);
    },
  };

  const reset: ResetPort = {
    async reset(repo, opts) {
      const r = await git(repo, ['reset', '-q', `--${opts.mode}`, opts.target, '--']);
      if (r.code === 0) return ok(undefined);
      return fail(opts.mode === 'keep' ? 'WouldOverwrite' : 'GitFailed', 'reset', r.stderr);
    },
  };

  const revert: RevertPort = {
    async revert(repo, opts) {
      const args = ['revert', '--no-edit'];
      if (opts.noCommit === true) args.push('-n');
      if (opts.mainline !== undefined) args.push('-m', String(opts.mainline));
      const r = await git(repo, [...args, ...opts.oids]);
      if (r.code === 0) return ok(undefined);
      const text = errorText(r);
      if (text.includes('is a merge but no -m option'))
        return fail('InvalidArgument', 'merge needs mainline', r.stderr);
      if (/CONFLICT|could not revert/.test(text))
        return fail('Conflict', 'revert conflict', r.stderr);
      return fail('GitFailed', 'revert', r.stderr);
    },
  };

  const worktree: WorktreePort = {
    async list(repo) {
      const r = await git(repo, ['worktree', 'list', '--porcelain', '-z']);
      if (r.code !== 0) return fail('GitFailed', 'worktree list', r.stderr);
      const list: Worktree[] = [];
      for (const block of out(r).split('\0\0')) {
        if (block === '') continue;
        const fields = block.split('\0');
        const get = (k: string) => fields.find((f) => f === k || f.startsWith(`${k} `));
        const path = get('worktree')?.slice(9) ?? '';
        const head = get('HEAD')?.slice(5);
        const branchName = get('branch')?.slice(7);
        const locked = get('locked');
        const prunable = get('prunable');
        const b = branchName === undefined ? undefined : parseRefName(branchName);
        list.push({
          path: unsafeRepoPath(path),
          ...(head === undefined ? {} : { head: head as Oid }),
          ...(b?.ok === true ? { branch: b.value } : {}),
          isBare: get('bare') !== undefined,
          isDetached: get('detached') !== undefined,
          ...(locked === undefined
            ? {}
            : { locked: locked.length > 7 ? { reason: locked.slice(7) } : {} }),
          ...(prunable === undefined
            ? {}
            : { prunable: prunable.length > 9 ? { reason: prunable.slice(9) } : {} }),
          isMain: list.length === 0,
        });
      }
      return ok(list);
    },
    async add(repo, opts) {
      const args = ['worktree', 'add', '-q'];
      if (opts.force === true) args.push('-f');
      if (opts.detach === true) args.push('--detach');
      if (opts.newBranch !== undefined) args.push('-b', short(opts.newBranch, 'refs/heads/'));
      args.push(opts.path);
      if (opts.branch !== undefined) args.push(short(opts.branch, 'refs/heads/'));
      else if (opts.commitish !== undefined) args.push(opts.commitish);
      const r = await git(repo, args);
      if (r.code !== 0) {
        return /already checked out|is already used by worktree|already exists/.test(r.stderr)
          ? fail('PreconditionFailed', 'worktree add', r.stderr)
          : fail('GitFailed', 'worktree add', r.stderr);
      }
      const listed = await worktree.list(repo);
      if (!listed.ok) return listed;
      const found =
        listed.value.find((w) => resolve(w.path) === resolve(opts.path)) ??
        listed.value[listed.value.length - 1];
      return found === undefined ? fail('GitFailed', 'worktree add') : ok(found);
    },
    async remove(repo, path, opts) {
      const r = await git(repo, ['worktree', 'remove', ...(opts.force ? ['--force'] : []), path]);
      if (r.code === 0) return ok(undefined);
      if (r.stderr.includes('contains modified or untracked files'))
        return fail('UnstagedChanges', 'dirty worktree', r.stderr);
      if (r.stderr.includes('is not a working tree'))
        return fail('NotFound', 'no worktree', r.stderr);
      return fail('GitFailed', 'worktree remove', r.stderr);
    },
    async lock(repo, path, reason) {
      const r = await git(repo, [
        'worktree',
        'lock',
        ...(reason === undefined ? [] : ['--reason', reason]),
        path,
      ]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'worktree lock', r.stderr);
    },
    async unlock(repo, path) {
      const r = await git(repo, ['worktree', 'unlock', path]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'worktree unlock', r.stderr);
    },
    async prune(repo) {
      const r = await git(repo, ['worktree', 'prune']);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'worktree prune', r.stderr);
    },
  };

  const submodule: SubmodulePort = {
    async list(repo) {
      const root = cwdOf(repo);
      if (!existsSync(join(root, '.gitmodules'))) return ok([]);
      const cfg = await git(repo, ['config', '-z', '--file', '.gitmodules', '--list']);
      const byName = new Map<string, { path?: string; url?: string }>();
      for (const rec of out(cfg).split('\0')) {
        const m = /^submodule\.(.*)\.(path|url)\n(.*)$/s.exec(rec);
        if (m === null) continue;
        const e = byName.get(m[1] ?? '') ?? {};
        if (m[2] === 'path') e.path = m[3] ?? '';
        else e.url = m[3] ?? '';
        byName.set(m[1] ?? '', e);
      }
      const st = await git(repo, ['submodule', 'status']);
      const states = new Map<string, { state: Submodule['state']; head: string }>();
      for (const line of out(st).split('\n')) {
        const m = /^([ +\-U])([0-9a-f]+) (\S+)/.exec(line);
        if (m === null) continue;
        const flag = m[1];
        states.set(m[3] ?? '', {
          state:
            flag === '-'
              ? 'uninitialized'
              : flag === '+'
                ? 'modified'
                : flag === 'U'
                  ? 'conflict'
                  : 'initialized',
          head: m[2] ?? '',
        });
      }
      const list: Submodule[] = [];
      for (const [name, e] of byName) {
        if (e.path === undefined) continue;
        const p = parseRepoRelativePath(e.path);
        if (!p.ok) continue;
        const s = states.get(e.path);
        list.push({
          name,
          path: p.value,
          ...(e.url === undefined ? {} : { url: e.url }),
          ...(s === undefined ? {} : { head: s.head as Oid }),
          state: s?.state ?? 'missing',
        });
      }
      return ok(list);
    },
    async add(repo, opts) {
      const r = await git(repo, [
        'submodule',
        'add',
        '-q',
        ...(opts.name === undefined ? [] : ['--name', opts.name]),
        ...(opts.branch === undefined ? [] : ['-b', opts.branch]),
        '--',
        opts.url,
        opts.path,
      ]);
      if (r.code !== 0) return fail('Io', 'submodule add', r.stderr);
      const listed = await submodule.list(repo);
      if (!listed.ok) return listed;
      const found = listed.value.find((s) => s.path === opts.path);
      return found === undefined ? fail('GitFailed', 'submodule add') : ok(found);
    },
    async init(repo, ps) {
      const r = await git(repo, [
        'submodule',
        'init',
        '-q',
        ...(ps === undefined ? [] : ['--', ...ps]),
      ]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'submodule init', r.stderr);
    },
    async update(repo, opts) {
      const r = await git(repo, [
        'submodule',
        'update',
        '-q',
        ...(opts.init === true ? ['--init'] : []),
        ...(opts.recursive === true ? ['--recursive'] : []),
        ...(opts.paths === undefined ? [] : ['--', ...opts.paths]),
      ]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'submodule update', r.stderr);
    },
    async deinit(repo, path, opts) {
      const r = await git(repo, [
        'submodule',
        'deinit',
        '-q',
        ...(opts.force ? ['-f'] : []),
        '--',
        path,
      ]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', 'submodule deinit', r.stderr);
    },
    async remove(repo, path) {
      const listed = await submodule.list(repo);
      if (!listed.ok) return listed;
      const sub = listed.value.find((s) => s.path === path);
      if (sub === undefined) return fail('NotFound', 'no submodule');
      const d = await git(repo, ['submodule', 'deinit', '-q', '-f', '--', path]);
      if (d.code !== 0) return fail('GitFailed', 'submodule deinit', d.stderr);
      const r = await git(repo, ['rm', '-q', '-f', '--', path]);
      if (r.code !== 0) return fail('GitFailed', 'rm', r.stderr);
      await git(repo, ['config', '--local', '--remove-section', `submodule.${sub.name}`]);
      await rm(join(repo.commonDir, 'modules', sub.name), { recursive: true, force: true });
      return ok(undefined);
    },
  };

  const unused = (name: string): never =>
    // A port the local services never call: every member answers Unsupported.
    new Proxy({}, { get: () => () => Promise.resolve(fail('Unsupported', name)) }) as never;

  return {
    calls,
    capabilities: {
      version: { major: 2, minor: 43, patch: 0, raw: '2.43.0' },
      aheadBehindFormat: true,
      reftable: false,
      fsmonitorBuiltin: false,
      sparseCone: true,
      executable: 'git',
    },
    discovery,
    graph: unused('graph'),
    log,
    refs,
    status,
    diff,
    blob,
    history: unused('history'),
    config,
    refUpdate,
    workingTree,
    commit,
    branch,
    tag,
    stash,
    reset,
    revert,
    worktree,
    submodule,
    hooks,
    maintenance: unused('maintenance'),
    dispose: () => Promise.resolve(),
  };
}
