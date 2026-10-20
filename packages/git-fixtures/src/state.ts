import { createHash } from 'node:crypto';
import { lstat, readFile, readlink } from 'node:fs/promises';
import { join } from 'node:path';

import { text } from './git-runner.js';
import type {
  ObservableState,
  Repo,
  ScenarioCommit,
  ScenarioData,
  ScenarioStash,
  ScenarioTag,
  ScenarioTreeEntry,
  ScenarioWorktree,
} from './types.js';

const decode = (b: Uint8Array): string => Buffer.from(b).toString('utf8');

/** Hash of `blob <len>\0<content>` in the repository's object format. */
export function blobOid(content: Uint8Array, format: 'sha1' | 'sha256'): string {
  const h = createHash(format);
  h.update(`blob ${String(content.byteLength)}\0`);
  h.update(content);
  return h.digest('hex');
}

async function git(repo: Repo, args: readonly string[]): Promise<string> {
  const r = await repo.git(args);
  return decode(r.stdout);
}

/** HEAD description. */
async function headOf(repo: Repo): Promise<ObservableState['head']> {
  const sym = await repo.git(['symbolic-ref', '-q', 'HEAD'], { expectFail: true });
  const oid = await repo.git(['rev-parse', '--verify', '-q', 'HEAD'], { expectFail: true });
  const ref = sym.code === 0 ? text(sym) : undefined;
  const id = oid.code === 0 ? text(oid) : undefined;
  if (ref !== undefined) {
    return id === undefined ? { kind: 'unborn', ref } : { kind: 'branch', ref, oid: id };
  }
  return id === undefined ? { kind: 'unborn' } : { kind: 'detached', oid: id };
}

async function allRefs(repo: Repo): Promise<Record<string, string>> {
  const out = await git(repo, ['for-each-ref', '--format=%(objectname) %(refname)']);
  const refs: Record<string, string> = {};
  for (const line of out.split('\n')) {
    if (line === '') continue;
    const space = line.indexOf(' ');
    refs[line.slice(space + 1)] = line.slice(0, space);
  }
  return refs;
}

/** `ls-files -s` lines of the index; empty for bare repositories. */
async function indexLines(repo: Repo): Promise<string[]> {
  if (repo.bare) return [];
  const out = await git(repo, ['ls-files', '-s', '-z']);
  return out.split('\0').filter((l) => l !== '');
}

async function hashTracked(repo: Repo, lines: readonly string[]): Promise<Record<string, string>> {
  const hashes: Record<string, string> = {};
  for (const line of lines) {
    const tab = line.indexOf('\t');
    const mode = line.slice(0, 6);
    const path = line.slice(tab + 1);
    if (mode === '160000') continue;
    const abs = join(repo.path, ...path.split('/'));
    try {
      const st = await lstat(abs);
      const bytes = st.isSymbolicLink() ? Buffer.from(await readlink(abs)) : await readFile(abs);
      hashes[path] = blobOid(bytes, repo.objectFormat);
    } catch (e) {
      // A tracked file deleted from the worktree is simply absent from the hashes.
      if ((e as NodeJS.ErrnoException).code !== 'ENOENT') throw e;
    }
  }
  return hashes;
}

/** Observable state of `repo`: HEAD, refs, index entries and raw worktree hashes. */
export async function observableState(repo: Repo): Promise<ObservableState> {
  const index = await indexLines(repo);
  return {
    head: await headOf(repo),
    refs: await allRefs(repo),
    index,
    trackedHashes: await hashTracked(repo, index),
  };
}

async function commitsOf(repo: Repo, state: ObservableState): Promise<ScenarioCommit[]> {
  const roots = ['--branches', '--tags', '--remotes'];
  if (state.head.kind === 'detached') roots.push('HEAD');
  if (Object.keys(state.refs).length === 0 && state.head.kind !== 'detached') return [];
  const fmt = '%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%T%x1f%B';
  const r = await repo.git(['log', '-z', '--topo-order', `--format=${fmt}`, ...roots], {
    expectFail: true,
  });
  if (r.code !== 0) return [];
  const commits: ScenarioCommit[] = [];
  for (const rec of decode(r.stdout).split('\0')) {
    if (rec === '') continue;
    const f = rec.split('\x1f');
    const [oid, parents, an, ae, at, cn, ce, ct, tree] = f;
    if (oid === undefined || tree === undefined) continue;
    commits.push({
      oid,
      parents: (parents ?? '').split(' ').filter((p) => p !== ''),
      tree,
      author: { name: an ?? '', email: ae ?? '', time: Number(at) },
      committer: { name: cn ?? '', email: ce ?? '', time: Number(ct) },
      message: f.slice(9).join('\x1f'),
    });
  }
  return commits;
}

async function tagsOf(repo: Repo): Promise<ScenarioTag[]> {
  const out = await git(repo, [
    'for-each-ref',
    '--format=%(refname:strip=2) %(objectname) %(objecttype) %(*objectname)',
    'refs/tags',
  ]);
  const tags: ScenarioTag[] = [];
  for (const line of out.split('\n')) {
    if (line === '') continue;
    const [name, oid, type, peeled] = line.split(' ');
    if (name === undefined || oid === undefined) continue;
    const annotated = type === 'tag';
    tags.push({ name, oid, annotated, target: annotated && peeled ? peeled : oid });
  }
  return tags;
}

async function stashesOf(repo: Repo): Promise<ScenarioStash[]> {
  // `git stash list` refuses to run in a bare repository; the reflog of refs/stash is the same data.
  const r = await repo.git(['reflog', 'show', '--format=%gd%x1f%H%x1f%gs', 'refs/stash'], {
    expectFail: true,
  });
  const out = r.code === 0 ? decode(r.stdout) : '';
  const stashes: ScenarioStash[] = [];
  for (const line of out.split('\n')) {
    if (line === '') continue;
    const [rawRef, oid, ...message] = line.split('\x1f');
    const ref = rawRef?.replace(/^refs\/stash@/, 'stash@');
    if (ref === undefined || oid === undefined) continue;
    stashes.push({ ref, oid, message: message.join('\x1f') });
  }
  return stashes;
}

async function worktreesOf(repo: Repo): Promise<ScenarioWorktree[]> {
  const out = await git(repo, ['worktree', 'list', '--porcelain']);
  const result: ScenarioWorktree[] = [];
  for (const block of out.split('\n\n')) {
    if (block.trim() === '') continue;
    let path = '';
    let head: string | undefined;
    let branch: string | undefined;
    let detached = false;
    let bare = false;
    let locked = false;
    for (const line of block.split('\n')) {
      if (line.startsWith('worktree ')) path = line.slice('worktree '.length);
      else if (line.startsWith('HEAD ')) head = line.slice('HEAD '.length);
      else if (line.startsWith('branch ')) branch = line.slice('branch '.length);
      else if (line === 'detached') detached = true;
      else if (line === 'bare') bare = true;
      else if (line.startsWith('locked')) locked = true;
    }
    result.push({
      path,
      detached,
      bare,
      locked,
      ...(head === undefined ? {} : { head }),
      ...(branch === undefined ? {} : { branch }),
    });
  }
  return result;
}

async function remotesOf(repo: Repo): Promise<Record<string, string>> {
  const r = await repo.git(['config', '--get-regexp', '^remote\\..*\\.url$'], { expectFail: true });
  const remotes: Record<string, string> = {};
  for (const line of decode(r.stdout).split('\n')) {
    const m = /^remote\.(.+)\.url (.*)$/.exec(line);
    if (m?.[1] !== undefined && m[2] !== undefined) remotes[m[1]] = m[2];
  }
  return remotes;
}

async function headTreeOf(
  repo: Repo,
  state: ObservableState,
): Promise<Record<string, ScenarioTreeEntry>> {
  const tree: Record<string, ScenarioTreeEntry> = {};
  if (state.head.oid === undefined) return tree;
  const out = await git(repo, ['ls-tree', '-r', '-z', 'HEAD']);
  for (const rec of out.split('\0')) {
    const m = /^(\d+) (\w+) (\w+)\t([\s\S]*)$/.exec(rec);
    if (m?.[1] === undefined || m[2] === undefined || m[3] === undefined || m[4] === undefined)
      continue;
    tree[m[4]] = { mode: m[1], type: m[2], oid: m[3] };
  }
  return tree;
}

/** Full plain-data description of `repo` (labels are supplied by the repository implementation). */
export async function snapshotOf(
  repo: Repo,
  labels: Record<string, string>,
): Promise<ScenarioData> {
  const state = await observableState(repo);
  const shallowOut = await repo.git(['rev-parse', '--is-shallow-repository']);
  return {
    objectFormat: repo.objectFormat,
    bare: repo.bare,
    shallow: text(shallowOut) === 'true',
    labels,
    state,
    commits: await commitsOf(repo, state),
    tags: await tagsOf(repo),
    stashes: await stashesOf(repo),
    worktrees: await worktreesOf(repo),
    submodules: state.index
      .filter((l) => l.startsWith('160000 '))
      .map((l) => ({ path: l.slice(l.indexOf('\t') + 1), oid: l.split(' ')[1] ?? '' })),
    remotes: await remotesOf(repo),
    headTree: await headTreeOf(repo, state),
  };
}
