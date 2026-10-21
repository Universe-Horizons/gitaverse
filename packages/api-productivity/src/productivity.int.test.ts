/**
 * End to end through the API, over both transports, against real git: blame (renames, CRLF,
 * unicode, boundary commits, options, cancellation), search (branches, tags, files, refresh),
 * the author index, working files (save and stage as one undoable step, stale writes, encodings,
 * path escapes), workspaces (synced folders, WIP, bulk fetch against local bare remotes with a
 * partial failure, the Launchpad's WIP items) and the terminal's binary frames over a fake pty.
 */
import { mkdir, readFile, rm, symlink, utimes, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, afterEach, beforeAll, describe, expect, it } from 'vitest';

import { parseRepoId } from '@git-averse/domain';
import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type RepoFixtureBuilder,
} from '@git-averse/git-fixtures';
import { eventually as poll } from '@git-averse/testing';

import {
  bootProductivity,
  transportKinds,
  type ProductivityRig,
  type TransportKind,
} from './__fixtures__/rig.js';
import { codeOf, must } from './__fixtures__/unit-rig.js';

const dec = new TextDecoder();

/** Polls an assertion until it holds. */
const eventually = (assertion: () => void) =>
  poll(() => {
    assertion();
    return true;
  });

let env: IsolatedGitEnv;
beforeAll(async () => {
  env = await makeIsolatedGitEnv();
});
afterAll(async () => {
  await env.dispose();
});

const rigs: ProductivityRig[] = [];
afterEach(async () => {
  for (const r of rigs.splice(0)) await r.dispose();
});

async function open(
  build: (b: RepoFixtureBuilder) => RepoFixtureBuilder,
  kind: TransportKind = 'in-process',
  others = 0,
): Promise<ProductivityRig> {
  const rig = await bootProductivity(env, build(RepoFixture.in(env)), kind, others);
  rigs.push(rig);
  return rig;
}

const ada = { name: 'Ada Lovelace', email: 'ada@example.test' };
const bob = { name: 'Bob Builder', email: 'bob@example.test' };

/** a.txt written by Ada, then edited by Bob; README by Ada. */
const history = (b: RepoFixtureBuilder) =>
  b
    .commit('first', {
      files: { 'a.txt': 'one\ntwo\nthree\n', 'README.md': 'readme\n' },
      author: ada,
    })
    .commit('second', { files: { 'a.txt': 'one\nTWO\nthree\nfour\n' }, author: bob })
    .branch('feature/login', { checkout: false })
    .tag('v1.0');

describe.each(Object.keys(transportKinds) as TransportKind[])(
  'productivity flows over %s',
  (kind) => {
    describe('blame', () => {
      it('attributes every line once, to the right commit and author', async () => {
        const r = await open(history, kind);
        const res = must(
          await r.client.call('blame.file', { repoId: r.repoId, rev: 'HEAD', path: 'a.txt' }),
        );
        expect(res.truncated).toBe(false);
        expect(res.lineCount).toBe(4);
        const covered = res.hunks.flatMap((h) =>
          Array.from({ length: h.lineCount }, (_, i) => h.finalStart + i),
        );
        expect(covered).toEqual([1, 2, 3, 4]);
        expect(res.hunks.flatMap((h) => h.lines ?? [])).toEqual(['one', 'TWO', 'three', 'four']);
        const second = await r.git(['rev-parse', 'HEAD']);
        const first = await r.git(['rev-parse', 'HEAD~1']);
        const byLine = new Map(
          res.hunks.flatMap((h) =>
            Array.from({ length: h.lineCount }, (_, i) => [h.finalStart + i, h] as const),
          ),
        );
        expect(byLine.get(1)).toMatchObject({ oid: first, summary: 'first', boundary: true });
        expect(byLine.get(1)?.author).toMatchObject({ name: ada.name, email: ada.email });
        expect(byLine.get(2)).toMatchObject({ oid: second, summary: 'second' });
        expect(byLine.get(2)?.author).toMatchObject({ name: bob.name, email: bob.email });
        expect(byLine.get(4)?.oid).toBe(second);
      });

      it('blames an older revision and omits the line texts on request', async () => {
        const r = await open(history, kind);
        const res = must(
          await r.client.call('blame.file', {
            repoId: r.repoId,
            rev: 'HEAD~1',
            path: 'a.txt',
            lines: false,
          }),
        );
        expect(res.lineCount).toBe(3);
        expect(res.hunks).toHaveLength(1);
        expect(res.hunks[0]).not.toHaveProperty('lines');
        expect(res.hunks[0]?.author.name).toBe(ada.name);
      });

      it('keeps CR of CRLF endings and unicode content', async () => {
        const r = await open(
          (b) =>
            b.commit('crlf', {
              files: { 'w.txt': 'zeile eins\r\nzweite ü 日本語 🎉\r\nlast' },
              author: ada,
            }),
          kind,
        );
        const res = must(
          await r.client.call('blame.file', { repoId: r.repoId, rev: 'HEAD', path: 'w.txt' }),
        );
        expect(res.hunks.flatMap((h) => h.lines ?? [])).toEqual([
          'zeile eins\r',
          'zweite ü 日本語 🎉\r',
          'last',
        ]);
      });

      it('follows a rename: the hunk reports the file name at its commit', async () => {
        const r = await open(
          (b) =>
            b.commit('add', { files: { 'old.txt': 'x\ny\nz\n' }, author: ada }).commit('rename', {
              remove: ['old.txt'],
              files: { 'new.txt': 'x\ny\nz\n' },
              author: bob,
            }),
          kind,
        );
        const res = must(
          await r.client.call('blame.file', { repoId: r.repoId, rev: 'HEAD', path: 'new.txt' }),
        );
        expect(res.lineCount).toBe(3);
        expect(res.hunks.every((h) => h.summary === 'add' && h.author.name === ada.name)).toBe(
          true,
        );
        expect(res.hunks[0]?.path).toBe('old.txt');
      });

      it('an empty file has no hunks; a missing path and an unknown revision are errors', async () => {
        const r = await open(
          (b) => b.commit('e', { files: { 'empty.txt': '' }, author: ada }),
          kind,
        );
        expect(
          must(
            await r.client.call('blame.file', { repoId: r.repoId, rev: 'HEAD', path: 'empty.txt' }),
          ),
        ).toMatchObject({ hunks: [], lineCount: 0 });
        const missing = await r.client.call('blame.file', {
          repoId: r.repoId,
          rev: 'HEAD',
          path: 'nope.txt',
        });
        expect(missing.ok).toBe(false);
        const badRev = await r.client.call('blame.file', {
          repoId: r.repoId,
          rev: 'no-such-branch',
          path: 'empty.txt',
        });
        expect(badRev.ok).toBe(false);
        // Neither failure leaked an absolute path of the machine into the message.
        expect(JSON.stringify(missing)).not.toContain(r.stack.repo.path);
      });

      it('a request cancelled up front answers Cancelled and runs no blame', async () => {
        const r = await open(history, kind);
        const res = await r.client.call(
          'blame.file',
          { repoId: r.repoId, rev: 'HEAD', path: 'a.txt' },
          { signal: AbortSignal.abort() },
        );
        expect(codeOf(res)).toBe('Cancelled');
      });

      it('maxLines cuts a long file on a hunk boundary', async () => {
        const lines = Array.from({ length: 3000 }, (_, i) => `line ${String(i)}`).join('\n') + '\n';
        const r = await open(
          (b) =>
            b.commit('big', { files: { 'big.txt': lines }, author: ada }).commit('edit', {
              files: { 'big.txt': lines.replace('line 1500', 'LINE 1500') },
              author: bob,
            }),
          kind,
        );
        const full = must(
          await r.client.call('blame.file', {
            repoId: r.repoId,
            rev: 'HEAD',
            path: 'big.txt',
            lines: false,
          }),
        );
        expect(full.lineCount).toBe(3000);
        expect(full.hunks).toHaveLength(3);
        const cut = must(
          await r.client.call('blame.file', {
            repoId: r.repoId,
            rev: 'HEAD',
            path: 'big.txt',
            maxLines: 2000,
            lines: false,
          }),
        );
        expect(cut.truncated).toBe(true);
        // Hunks: lines 1-1500 (Ada), line 1501 (Bob), lines 1502-3000 (Ada); the last does not fit.
        expect(cut.lineCount).toBe(1501);
        expect(cut.hunks).toHaveLength(2);
        expect(cut.hunks[1]).toMatchObject({ finalStart: 1501, lineCount: 1 });
      });
    });

    describe('search and authors', () => {
      it('finds branches, tags, files and repositories, and follows a new branch', async () => {
        const r = await open(history, kind);
        must(await r.client.call('search.rebuild', { repoId: r.repoId }));
        const q = async (text: string, kinds?: ('branch' | 'tag' | 'file' | 'repo')[]) =>
          must(
            await r.client.call('search.query', {
              text,
              ...(kinds === undefined ? {} : { kinds }),
              repoId: r.repoId,
            }),
          ).hits;
        expect((await q('login', ['branch'])).map((h) => h.id)).toEqual([
          'refs/heads/feature/login',
        ]);
        expect((await q('v1', ['tag'])).map((h) => h.label)).toEqual(['v1.0']);
        expect((await q('readme', ['file'])).map((h) => h.id)).toEqual(['README.md']);
        expect((await q('a.txt')).some((h) => h.kind === 'file' && h.id === 'a.txt')).toBe(true);
        const hit = (await q('login', ['branch']))[0];
        expect(hit?.ranges.length).toBeGreaterThan(0);

        await r.git(['branch', 'hotfix/urgent']);
        // The fixture's file watcher is fake: tell the session what changed, as a watcher would.
        const session = r.stack.session.registry.get(must(parseRepoId(r.repoId)));
        await session?.refresh.forceRefresh(['refs', 'head'], 'manual');
        must(await r.client.call('search.rebuild', { repoId: r.repoId }));
        expect((await q('urgent', ['branch'])).map((h) => h.label)).toEqual(['hotfix/urgent']);
      });

      it('groups the authors of the repository by e-mail and name spelling', async () => {
        const r = await open(
          (b) =>
            b
              .commit('one', { files: { 'a.txt': '1\n' }, author: ada })
              .commit('two', {
                files: { 'a.txt': '2\n' },
                author: { name: 'ada lovelace', email: 'ADA@example.test' },
              })
              .commit('three', { files: { 'a.txt': '3\n' }, author: bob }),
          kind,
        );
        const res = must(await r.client.call('authors.list', { repoId: r.repoId, refresh: true }));
        expect(res.groups.map((g) => g.commits).sort()).toEqual([1, 2]);
        const merged = res.groups.find((g) => g.commits === 2);
        expect(merged?.emails).toEqual(['ada@example.test']);
        expect(merged?.identities).toHaveLength(2);
        // The patterns select exactly those commits through git's --author.
        const patterns = (merged?.filter ?? []).map((p) => `--author=${p}`);
        expect(patterns.length).toBeGreaterThan(0);
        const subjects = await r.git(['log', '--format=%s', ...patterns]);
        expect(subjects.split('\n').sort()).toEqual(['one', 'two']);
      });
    });

    describe('working files', () => {
      it('saves with CRLF and stages in one undoable step', async () => {
        const r = await open(history, kind);
        const read = must(await r.client.call('files.read', { repoId: r.repoId, path: 'a.txt' }));
        expect(read).toMatchObject({ eol: 'lf', encoding: 'utf-8', binary: false, symlink: false });
        expect(read.content).toBe('one\nTWO\nthree\nfour\n');

        const w = must(
          await r.client.call('files.write', {
            repoId: r.repoId,
            path: 'a.txt',
            content: 'one\nTWO\nthree\nfour\nfive ü 日本語\n',
            encoding: 'utf-8',
            eol: 'crlf',
            stage: true,
            expected: read.version,
          }),
        );
        expect(w.value).toMatchObject({ created: false, changed: true, staged: true });
        expect(w.journalEntryId).toBeTypeOf('string');
        const onDisk = await readFile(join(r.stack.repo.path, 'a.txt'));
        expect(dec.decode(onDisk)).toBe('one\r\nTWO\r\nthree\r\nfour\r\nfive ü 日本語\r\n');
        expect(await r.git(['status', '--porcelain'])).toBe('M  a.txt');

        // One undo step reverts the content and the staging.
        const undone = await r.stack.undo();
        expect(undone.ok).toBe(true);
        expect(await readFile(join(r.stack.repo.path, 'a.txt'), 'utf8')).toBe(
          'one\nTWO\nthree\nfour\n',
        );
        expect(await r.git(['status', '--porcelain'])).toBe('');
      });

      it('creates a file in a new directory; undo removes both', async () => {
        const r = await open(history, kind);
        const w = must(
          await r.client.call('files.write', {
            repoId: r.repoId,
            path: 'docs/deep/new.md',
            content: '# new\n',
            encoding: 'utf-8',
            eol: 'lf',
            expected: null,
          }),
        );
        expect(w.value).toMatchObject({ created: true, createdDirs: ['docs', 'docs/deep'] });
        expect(await readFile(join(r.stack.repo.path, 'docs/deep/new.md'), 'utf8')).toBe('# new\n');
        expect((await r.stack.undo()).ok).toBe(true);
        await expect(readFile(join(r.stack.repo.path, 'docs/deep/new.md'))).rejects.toThrow();
      });

      it('refuses a stale save and leaves the file as the other writer left it', async () => {
        const r = await open(history, kind);
        const read = must(
          await r.client.call('files.read', { repoId: r.repoId, path: 'README.md' }),
        );
        await writeFile(join(r.stack.repo.path, 'README.md'), 'changed elsewhere, longer\n');
        const res = await r.client.call('files.write', {
          repoId: r.repoId,
          path: 'README.md',
          content: 'mine\n',
          encoding: 'utf-8',
          eol: 'lf',
          expected: read.version,
        });
        expect(codeOf(res)).toBe('Stale');
        expect(await readFile(join(r.stack.repo.path, 'README.md'), 'utf8')).toBe(
          'changed elsewhere, longer\n',
        );
        // The editor learns the change without reading the file.
        expect(
          must(
            await r.client.call('files.changedSince', {
              repoId: r.repoId,
              path: 'README.md',
              seen: read.version,
            }),
          ).change,
        ).toBe('modified');
        await rm(join(r.stack.repo.path, 'README.md'));
        expect(
          must(
            await r.client.call('files.changedSince', {
              repoId: r.repoId,
              path: 'README.md',
              seen: read.version,
            }),
          ).change,
        ).toBe('deleted');
        expect(
          must(await r.client.call('files.version', { repoId: r.repoId, path: 'README.md' }))
            .version,
        ).toBeNull();
      });

      it('round-trips UTF-16 with a BOM and detects it on read', async () => {
        const r = await open(history, kind);
        must(
          await r.client.call('files.write', {
            repoId: r.repoId,
            path: 'u16.txt',
            content: 'héllo 日本語\r\n',
            encoding: 'utf-16le',
            eol: 'keep',
            bom: true,
          }),
        );
        const bytes = await readFile(join(r.stack.repo.path, 'u16.txt'));
        expect([...bytes.subarray(0, 2)]).toEqual([0xff, 0xfe]);
        const read = must(await r.client.call('files.read', { repoId: r.repoId, path: 'u16.txt' }));
        expect(read).toMatchObject({
          encoding: 'utf-16le',
          bom: true,
          eol: 'crlf',
          content: 'héllo 日本語\r\n',
        });
      });

      it('refuses paths that escape the worktree, .git in any spelling, and oversize reads', async () => {
        const r = await open(history, kind);
        for (const path of [
          '../outside.txt',
          '/etc/passwd',
          '.git/config',
          '.GIT/config',
          'sub/../../x',
        ]) {
          const res = await r.client.call('files.write', {
            repoId: r.repoId,
            path,
            content: 'x',
            encoding: 'utf-8',
            eol: 'lf',
          });
          expect(codeOf(res), path).toBe('InvalidArgument');
          expect(codeOf(await r.client.call('files.read', { repoId: r.repoId, path })), path).toBe(
            'InvalidArgument',
          );
        }
        expect(await r.git(['status', '--porcelain'])).toBe('');
        expect(
          codeOf(
            await r.client.call('files.read', { repoId: r.repoId, path: 'a.txt', maxBytes: 3 }),
          ),
        ).toBe('PreconditionFailed');
      });

      it.skipIf(isOs('win32'))('never writes through a symbolic link', async () => {
        const r = await open(history, kind);
        const target = join(r.scratch, 'target.txt');
        await writeFile(target, 'original\n');
        await symlink(target, join(r.stack.repo.path, 'link.txt'));
        const res = await r.client.call('files.write', {
          repoId: r.repoId,
          path: 'link.txt',
          content: 'pwned\n',
          encoding: 'utf-8',
          eol: 'lf',
        });
        expect(res.ok).toBe(false);
        expect(await readFile(target, 'utf8')).toBe('original\n');
      });

      it('a binary file is flagged and not decoded', async () => {
        const r = await open(history, kind);
        await writeFile(join(r.stack.repo.path, 'bin.dat'), Buffer.from([0, 1, 2, 0, 255, 0, 0]));
        const read = must(await r.client.call('files.read', { repoId: r.repoId, path: 'bin.dat' }));
        expect(read).toMatchObject({ binary: true, content: '', encoding: 'binary' });
      });

      it('a failing stage restores the file (nothing half-saved)', async () => {
        const r = await open(history, kind);
        // A held index lock makes `git add` fail after the file was written.
        await writeFile(join(r.stack.repo.path, '.git', 'index.lock'), '');
        const res = await r.client.call('files.write', {
          repoId: r.repoId,
          path: 'a.txt',
          content: 'changed\n',
          encoding: 'utf-8',
          eol: 'lf',
          stage: true,
        });
        await rm(join(r.stack.repo.path, '.git', 'index.lock'), { force: true });
        expect(res.ok).toBe(false);
        expect(await readFile(join(r.stack.repo.path, 'a.txt'), 'utf8')).toBe(
          'one\nTWO\nthree\nfour\n',
        );
      });
    });

    describe('workspaces', () => {
      it('lists WIP across repositories, the Launchpad shows it, and a synced folder follows the disk', async () => {
        const r = await open(history, kind, 2);
        const ws = must(await r.client.call('workspaces.create', { name: 'All' }));
        for (const p of [r.stack.repo.path, ...r.others.map((o) => o.path)]) {
          must(await r.client.call('workspaces.addRepo', { workspaceId: ws.id, path: p }));
        }
        expect(must(await r.client.call('wip.repos', { workspaceId: ws.id })).repos).toEqual([]);

        await writeFile(join(r.others[0]?.path ?? '', 'new.txt'), 'untracked\n');
        await writeFile(join(r.others[1]?.path ?? '', 'o1.txt'), 'edited\n');
        await r.others[1]?.git(['add', 'o1.txt']);
        const wip = must(await r.client.call('wip.repos', { workspaceId: ws.id }));
        expect(wip.examined).toBe(3);
        expect(wip.repos.map((x) => [x.untracked, x.staged, x.dirty]).sort()).toEqual([
          [0, 1, true],
          [1, 0, true],
        ]);
        expect(wip.failures).toEqual([]);

        const lp = must(
          await r.client.call('launchpad.items', { workspaceId: ws.id, kinds: ['wip'] }),
        );
        expect(lp.items.map((i) => i.kind)).toEqual(['wip', 'wip']);
        expect(lp.counts.wip).toBe(2);

        // A synced folder: clones of the bare remotes under one parent.
        const parent = join(r.scratch, 'projects');
        await mkdir(parent, { recursive: true });
        for (const [i, o] of r.others.entries()) {
          await o.git(['clone', '-q', o.remotes['origin'] ?? '', join(parent, `p${String(i)}`)]);
        }
        const sync = must(await r.client.call('workspaces.syncFolder', { path: parent }));
        expect(sync).toMatchObject({ created: true, added: 2, truncated: false });
        await rm(join(parent, 'p1'), { recursive: true, force: true });
        const again = must(await r.client.call('workspaces.refresh', { id: sync.workspace.id }));
        expect(again.removed).toBe(1);
        expect(again.workspace.repos.map((x) => x.name)).toEqual(['p0']);
      });

      it('bulk fetch updates remote-tracking refs, with a missing repository as a skipped item', async () => {
        const r = await open(history, kind, 2);
        const ws = must(await r.client.call('workspaces.create', { name: 'Fetch' }));
        for (const o of r.others) {
          must(await r.client.call('workspaces.addRepo', { workspaceId: ws.id, path: o.path }));
        }
        // New work lands on the first remote from another clone.
        const bare = r.others[0]?.remotes['origin'] ?? '';
        const other = join(r.scratch, 'elsewhere');
        const first = r.others[0];
        if (first === undefined) throw new Error('no repository');
        await first.git(['clone', '-q', bare, other]);
        await writeFile(join(other, 'pushed.txt'), 'new\n');
        const gitIn = async (args: string[]): Promise<string> =>
          dec.decode((await first.git(args, { cwd: other })).stdout).trim();
        await gitIn(['add', 'pushed.txt']);
        await gitIn(['commit', '-q', '-m', 'pushed']);
        await gitIn(['push', '-q', 'origin', 'HEAD:main']);
        const tip = await gitIn(['rev-parse', 'HEAD']);

        // The second repository is gone from disk.
        await rm(r.others[1]?.path ?? '', { recursive: true, force: true });
        const res = must(
          await r.client.call('workspaces.bulk', { action: 'fetch', workspaceId: ws.id }),
        );
        expect(res.items.map((i) => i.status)).toEqual(['ok', 'skipped']);
        expect(res.items[1]?.reason).toBe('missing');
        expect(res.summary).toMatchObject({ ok: 1, skipped: 1, failed: 0 });
        expect(
          await r.others[0]
            ?.git(['rev-parse', 'origin/main'])
            .then((o) => dec.decode(o.stdout).trim()),
        ).toBe(tip);
        await eventually(() => {
          const progress = r.events.filter((e) => e.name === 'workspaces.bulkProgress');
          expect(progress.length).toBeGreaterThanOrEqual(2);
        });
      });
    });

    describe('terminal over the wire', () => {
      it('binary frames arrive as bytes; replay and input work through the transport', async () => {
        const r = await open(history, kind);
        const t = must(
          await r.client.call('terminal.open', { repoId: r.repoId, cols: 100, rows: 30 }),
        );
        expect(t.info.worktree).toBe(r.stack.repo.path);
        r.pty.last.emit('héllo 日本語 🎉\r\n');
        r.pty.last.emit('\u001b[31mred\u001b[0m\r\n');
        await eventually(() => {
          expect(r.events.filter((e) => e.name === 'terminal.data')).toHaveLength(2);
        });
        const frames = r.events
          .filter((e) => e.name === 'terminal.data')
          .map((e) => e.payload as { data: Uint8Array; offset: number });
        for (const f of frames) expect(f.data).toBeInstanceOf(Uint8Array);
        expect(dec.decode(frames[0]?.data)).toBe('héllo 日本語 🎉\r\n');
        expect(frames[1]?.offset).toBe('héllo 日本語 🎉\r\n'.length);

        const replay = must(await r.client.call('terminal.replay', { id: t.id }));
        expect(dec.decode(replay.data)).toBe('héllo 日本語 🎉\r\n\u001b[31mred\u001b[0m\r\n');

        must(
          await r.client.call('terminal.write', {
            id: t.id,
            data: new TextEncoder().encode('echo 日本\r'),
          }),
        );
        expect(r.pty.last.written.join('')).toBe('echo 日本\r');
        must(await r.client.call('terminal.close', { id: t.id }));
        await eventually(() => {
          expect(r.events.some((e) => e.name === 'terminal.closed')).toBe(true);
        });
      });
    });

    describe('settings over the wire', () => {
      it('stores a value, announces it and applies it to the notification policy', async () => {
        const r = await open(history, kind);
        must(
          await r.client.call('settings.set', {
            key: 'ui.notificationPosition',
            value: 'top-left',
          }),
        );
        await eventually(() => {
          expect(r.events.some((e) => e.name === 'settings.changed')).toBe(true);
        });
        must(
          await r.client.call('notifications.notify', {
            severity: 'success',
            source: 'test',
            message: { key: 'a', fallback: 'done' },
          }),
        );
        await eventually(() => {
          const e = r.events.find((x) => x.name === 'notification.delivered');
          expect((e?.payload as { position: string }).position).toBe('top-left');
        });
      });
    });
  },
);

describe('file timestamps', () => {
  it('detects a change that keeps the size by the modification time', async () => {
    const r = await open(history);
    const read = must(await r.client.call('files.read', { repoId: r.repoId, path: 'README.md' }));
    const file = join(r.stack.repo.path, 'README.md');
    await writeFile(file, 'README\n'); // same size (7 bytes)
    const later = new Date(Date.now() + 5000);
    await utimes(file, later, later);
    expect(
      must(
        await r.client.call('files.changedSince', {
          repoId: r.repoId,
          path: 'README.md',
          seen: read.version,
        }),
      ).change,
    ).toBe('modified');
  });
});
