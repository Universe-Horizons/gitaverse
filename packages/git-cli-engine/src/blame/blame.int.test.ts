/** Integration tests (I): blame over real git on purpose-built repositories. */
import { describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, unsafeRevspec, type RepositoryInfo } from '@git-averse/domain';
import type { GitCommand, GitRunner } from '@git-averse/git-cli-exec';
import type { Repo } from '@git-averse/git-fixtures';
import type { ResultStream } from '@git-averse/kernel';

import { infoOf } from '../read/__fixtures__/int-stack.js';

import { realBlame, useIntHarness } from './__fixtures__/int.js';
import type { BlameHunk, BlameOptions } from './types.js';

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;
const h = useIntHarness();
const isWindows = process.platform === 'win32';

async function run(s: ResultStream<BlameHunk>): Promise<BlameHunk[]> {
  const out: BlameHunk[] = [];
  for await (const x of s) out.push(x);
  const done = await s.completion;
  if (!done.ok) throw new Error(`blame failed: ${done.error.code} ${done.error.message.fallback}`);
  return out;
}

async function blame(repo: Repo, r: string, p: string, o: BlameOptions = {}): Promise<BlameHunk[]> {
  const port = realBlame(h.stack());
  return run(port.blame(infoOf(repo), rev(r), path(p), o));
}

const lines = (hunks: readonly BlameHunk[]): string[] => hunks.flatMap((x) => [...x.lines]);

async function show(repo: Repo, spec: string): Promise<Uint8Array> {
  const r = await repo.git(['show', spec]);
  if (r.code !== 0) throw new Error(`git show ${spec}: ${r.stderr}`);
  return r.stdout;
}

/**
 * Oracle: the lines of the hunks are the file at `rev`, and each line really exists in its
 * blamed commit at the reported original position and path.
 */
async function verify(
  repo: Repo,
  r: string,
  p: string,
  hunks: readonly BlameHunk[],
): Promise<void> {
  const content = new TextDecoder().decode(await show(repo, `${r}:${p}`));
  const expected = content === '' ? [] : content.replace(/\n$/, '').split('\n');
  expect(lines(hunks)).toEqual(expected);
  let next = 1;
  const cache = new Map<string, string[]>();
  for (const x of hunks) {
    expect(x.finalStart).toBe(next);
    next += x.lineCount;
    const key = `${x.oid}:${x.path}`;
    let orig = cache.get(key);
    if (orig === undefined) {
      const t = new TextDecoder().decode(await show(repo, key));
      orig = t.replace(/\n$/, '').split('\n');
      cache.set(key, orig);
    }
    expect(x.lines).toEqual(orig.slice(x.origStart - 1, x.origStart - 1 + x.lineCount));
  }
}

const long = (s: string): string => `${s} ${'lorem ipsum dolor sit amet '.repeat(2)}`;

describe('blame over real git', () => {
  it('whitespace-only changes: -w keeps the original attribution', async () => {
    const repo = await h.build('ws', (b) =>
      b
        .commit('a', { files: { 'f.txt': 'function f() {\n  return 1;\n}\n' } })
        .commit('b', { files: { 'f.txt': 'function f() {\n\t\treturn 1;\n}  \n' } }),
    );
    const plain = await blame(repo, 'HEAD', 'f.txt');
    expect(plain.map((x) => [x.oid, x.finalStart, x.lineCount])).toEqual([
      [repo.oid('a'), 1, 1],
      [repo.oid('b'), 2, 2],
    ]);
    const w = await blame(repo, 'HEAD', 'f.txt', { ignoreWhitespace: true });
    expect(w.map((x) => [x.oid, x.lineCount])).toEqual([[repo.oid('a'), 3]]);
    expect(lines(w)).toEqual(['function f() {', '\t\treturn 1;', '}  ']);
  });

  it('moves: -M attributes reordered lines to their original commit', async () => {
    const block = ['one', 'two', 'three', 'four', 'five'].map(long);
    const repo = await h.build('moves', (b) =>
      b.commit('a', { files: { 'f.txt': `${block.join('\n')}\n` } }).commit('b', {
        files: { 'f.txt': `${[...block.slice(3), ...block.slice(0, 3)].join('\n')}\n` },
      }),
    );
    const plain = await blame(repo, 'HEAD', 'f.txt');
    expect(new Set(plain.map((x) => x.oid))).toEqual(new Set([repo.oid('a'), repo.oid('b')]));
    const moved = await blame(repo, 'HEAD', 'f.txt', { moves: true });
    expect(moved.every((x) => x.oid === repo.oid('a'))).toBe(true);
    await verify(repo, 'HEAD', 'f.txt', moved);
  });

  it('copies: -C attributes lines copied from another file of the same commit', async () => {
    const block = Array.from({ length: 8 }, (_, i) => long(`line ${String(i)}`));
    const rest = Array.from({ length: 8 }, (_, i) => long(`kept ${String(i)}`));
    const repo = await h.build('copies', (b) =>
      b.commit('a', { files: { 'a.txt': `${[...block, ...rest].join('\n')}\n` } }).commit('b', {
        files: {
          'a.txt': `${rest.join('\n')}\n`,
          'b.txt': `${block.join('\n')}\nnew line in b\n`,
        },
      }),
    );
    const plain = await blame(repo, 'HEAD', 'b.txt');
    expect(plain.every((x) => x.oid === repo.oid('b'))).toBe(true);
    const copied = await blame(repo, 'HEAD', 'b.txt', { copies: true });
    expect(copied[0]).toMatchObject({ oid: repo.oid('a'), path: 'a.txt', lineCount: 8 });
    expect(copied[1]).toMatchObject({
      oid: repo.oid('b'),
      path: 'b.txt',
      lines: ['new line in b'],
    });
    await verify(repo, 'HEAD', 'b.txt', copied);
  });

  it('copies from a commit with several paths: previous is reported per path', async () => {
    const kept = Array.from({ length: 6 }, (_, i) => long(`kept ${String(i)}`));
    const grown = Array.from({ length: 6 }, (_, i) => long(`grown in a ${String(i)}`));
    const fresh = Array.from({ length: 6 }, (_, i) => long(`fresh in c ${String(i)}`));
    const repo = await h.build('copies-multi', (b) =>
      b
        .commit('a', { files: { 'a.txt': `${kept.join('\n')}\n` } })
        .commit('b', {
          files: {
            'a.txt': `${[...kept, ...grown].join('\n')}\n`,
            'c.txt': `${fresh.join('\n')}\n`,
          },
        })
        // -C looks for copies in files changed by the same commit, so c touches a.txt and c.txt.
        .commit('c', {
          files: {
            'a.txt': `${[...kept, ...grown].join('\n')}\nmore a\n`,
            'c.txt': `${fresh.join('\n')}\nmore c\n`,
            'f.txt': `${[...grown, ...fresh].join('\n')}\n`,
          },
        }),
    );
    const hunks = await blame(repo, 'HEAD', 'f.txt', { copies: true });
    expect(hunks.map((x) => [x.oid, x.path, x.previous])).toEqual([
      [repo.oid('b'), 'a.txt', { oid: repo.oid('a'), path: 'a.txt' }],
      [repo.oid('b'), 'c.txt', undefined],
    ]);
    await verify(repo, 'HEAD', 'f.txt', hunks);
  });

  it('merges: every line is attributed to the commit that wrote it', async () => {
    const base = Array.from({ length: 12 }, (_, i) => `base ${String(i)}`);
    const repo = await h.build('merge', (b) =>
      b
        .commit('a', { files: { 'f.txt': `${base.join('\n')}\n` } })
        .branch('topic', { checkout: true })
        .commit('t', {
          files: { 'f.txt': `${base.map((l, i) => (i === 9 ? 'topic 9' : l)).join('\n')}\n` },
        })
        .checkout('main')
        .commit('m', {
          files: { 'f.txt': `${base.map((l, i) => (i === 1 ? 'main 1' : l)).join('\n')}\n` },
        })
        .merge('topic', { noFf: true, label: 'merge' }),
    );
    const hunks = await blame(repo, 'HEAD', 'f.txt');
    const byLine = new Map(hunks.flatMap((x) => x.lines.map((l) => [l, x.oid] as const)));
    expect(byLine.get('main 1')).toBe(repo.oid('m'));
    expect(byLine.get('topic 9')).toBe(repo.oid('t'));
    expect(byLine.get('base 5')).toBe(repo.oid('a'));
    await verify(repo, 'HEAD', 'f.txt', hunks);
  });

  it('follows a chain of renames and reports the name at each commit', async () => {
    const body = Array.from({ length: 10 }, (_, i) => long(`body ${String(i)}`)).join('\n');
    const repo = await h.build('chain', (b) =>
      b
        .commit('a', { files: { 'one.txt': `${body}\n` } })
        .exec(['mv', 'one.txt', 'two.txt'])
        .commit('b', { message: 'to two' })
        .exec(['mv', 'two.txt', 'three.txt'])
        .commit('c', { files: { 'three.txt': `${body}\nadded\n` }, message: 'to three' }),
    );
    const hunks = await blame(repo, 'HEAD', 'three.txt');
    expect(hunks.map((x) => [x.oid, x.path, x.lineCount])).toEqual([
      [repo.oid('a'), 'one.txt', 10],
      [repo.oid('c'), 'three.txt', 1],
    ]);
    expect(hunks[1]?.previous).toEqual({ oid: repo.oid('b'), path: 'two.txt' });
    // At the middle commit the same lines carry their then-current name.
    const mid = await blame(repo, 'HEAD~1', 'two.txt');
    expect(mid.every((x) => x.oid === repo.oid('a') && x.path === 'one.txt')).toBe(true);
    await verify(repo, 'HEAD', 'three.txt', hunks);
  });

  it('tags, annotated tags and expressions are resolved to commits', async () => {
    const repo = await h.build('tags', (b) =>
      b
        .commit('a', { files: { 'f.txt': 'one\n' } })
        .tag('light', { at: 'a' })
        .commit('b', { files: { 'f.txt': 'two\n' } })
        .tag('annotated', { message: 'release' }),
    );
    expect((await blame(repo, 'light', 'f.txt'))[0]?.oid).toBe(repo.oid('a'));
    expect((await blame(repo, 'annotated', 'f.txt'))[0]?.oid).toBe(repo.oid('b'));
    expect((await blame(repo, 'annotated~1', 'f.txt'))[0]?.oid).toBe(repo.oid('a'));
    expect((await blame(repo, 'HEAD^{commit}', 'f.txt'))[0]?.oid).toBe(repo.oid('b'));
  });

  it('file shapes: empty, blank lines, no final newline, BOM, tabs, CRLF', async () => {
    const repo = await h.build('shapes', (b) =>
      b.commit('a', {
        files: {
          'empty.txt': '',
          'blank.txt': '\n\n\n',
          'nonl.txt': 'first\nlast without newline',
          'bom.txt': '﻿bom first\nsecond\n',
          'tabs.txt': '\tindented\t\ttabs\t\n',
          'crlf.txt': 'a\r\nb\r\n',
          'lone-cr.txt': 'a\rb\nc\n',
        },
      }),
    );
    expect(await blame(repo, 'HEAD', 'empty.txt')).toEqual([]);
    expect(lines(await blame(repo, 'HEAD', 'blank.txt'))).toEqual(['', '', '']);
    expect(lines(await blame(repo, 'HEAD', 'nonl.txt'))).toEqual(['first', 'last without newline']);
    expect(lines(await blame(repo, 'HEAD', 'bom.txt'))).toEqual(['﻿bom first', 'second']);
    expect(lines(await blame(repo, 'HEAD', 'tabs.txt'))).toEqual(['\tindented\t\ttabs\t']);
    expect(lines(await blame(repo, 'HEAD', 'crlf.txt'))).toEqual(['a\r', 'b\r']);
    expect(lines(await blame(repo, 'HEAD', 'lone-cr.txt'))).toEqual(['a\rb', 'c']);
  });

  it('lines that look like porcelain headers are content', async () => {
    const fake = `${'a'.repeat(40)} 1 1 1`;
    const repo = await h.build('lookalike', (b) =>
      b.commit('a', {
        files: { 'f.txt': `${fake}\nauthor Mallory\nfilename ../../etc/passwd\n\tx\n` },
      }),
    );
    const hunks = await blame(repo, 'HEAD', 'f.txt');
    expect(lines(hunks)).toEqual([fake, 'author Mallory', 'filename ../../etc/passwd', '\tx']);
    expect(hunks.every((x) => x.path === 'f.txt')).toBe(true);
  });

  it('binary and invalid UTF-8 content does not break the stream', async () => {
    const bytes = new Uint8Array([0x61, 0x0a, 0xff, 0xfe, 0x00, 0x62, 0x0a, 0x80, 0x0a]);
    const repo = await h.build('bin', (b) => b.commit('a', { files: { 'f.bin': bytes } }));
    const hunks = await blame(repo, 'HEAD', 'f.bin');
    expect(lines(hunks)).toEqual(['a', '��\u0000b', '�']);
  });

  it('file names that git quotes: quotes, backslashes, tabs, unicode, leading dashes', async () => {
    const names = isWindows
      ? ['-dash.txt', '--help', 'sp ace/é.txt', '日本語.txt']
      : [
          '-dash.txt',
          '--help',
          'we"ird.txt',
          'back\\slash.txt',
          'tab\tname.txt',
          'sp ace/é 日本.txt',
        ];
    const files = Object.fromEntries(names.map((n, i) => [n, `content ${String(i)}\n`]));
    const repo = await h.build('names', (b) => b.commit('a', { files }));
    for (const [i, n] of names.entries()) {
      const hunks = await blame(repo, 'HEAD', n);
      expect(hunks[0]).toMatchObject({ path: n, lines: [`content ${String(i)}`] });
    }
  });

  it('a renamed file whose new name needs quoting reports the old and new names', async () => {
    if (isWindows) return;
    const body = Array.from({ length: 10 }, (_, i) => long(`q ${String(i)}`)).join('\n');
    const repo = await h.build('qrename', (b) =>
      b
        .commit('a', { files: { 'plain.txt': `${body}\n` } })
        .exec(['mv', 'plain.txt', 'q"uo\\te é.txt'])
        .commit('b', { message: 'rename' }),
    );
    const hunks = await blame(repo, 'HEAD', 'q"uo\\te é.txt');
    expect(hunks[0]).toMatchObject({ oid: repo.oid('a'), path: 'plain.txt', lineCount: 10 });
  });

  it('different authors, committers and time zones are reported', async () => {
    const repo = await h.build('people', (b) =>
      b
        .commit('a', {
          files: { 'f.txt': 'one\n' },
          author: { name: 'Zoë 日本', email: 'zoe@example.org' },
        })
        .commit('b', {
          files: { 'f.txt': 'one\ntwo\n' },
          author: { name: 'Bob', email: 'bob@example.org' },
        }),
    );
    const hunks = await blame(repo, 'HEAD', 'f.txt');
    expect(hunks.map((x) => [x.author.name, x.author.email, x.summary])).toEqual([
      ['Zoë 日本', 'zoe@example.org', 'a'],
      ['Bob', 'bob@example.org', 'b'],
    ]);
    expect(hunks[0]?.committer.time).toBeGreaterThan(0);
    expect(Number.isInteger(hunks[0]?.author.offsetMinutes)).toBe(true);
  });

  it('large file: 30000 lines alternating between two commits', async () => {
    const n = 30_000;
    const a = Array.from({ length: n }, (_, i) => `line ${String(i)} original`);
    const b2 = a.map((l, i) => (i % 2 === 1 ? `line ${String(i)} changed` : l));
    const repo = await h.build('large', (b) =>
      b
        .commit('a', { files: { 'f.txt': `${a.join('\n')}\n` } })
        .commit('b', { files: { 'f.txt': `${b2.join('\n')}\n` } }),
    );
    const t0 = performance.now();
    const hunks = await blame(repo, 'HEAD', 'f.txt');
    expect(hunks).toHaveLength(n);
    expect(lines(hunks)).toEqual(b2);
    expect(hunks[1]?.oid).toBe(repo.oid('b'));
    expect(performance.now() - t0).toBeLessThan(30_000);
  }, 60_000);

  it('one very long line (2 MB) survives chunking', async () => {
    const big = 'x'.repeat(2_000_000);
    const repo = await h.build('longline', (b) =>
      b.commit('a', { files: { 'f.txt': `${big}\nshort\n` } }),
    );
    const hunks = await blame(repo, 'HEAD', 'f.txt');
    expect(hunks[0]?.lines[0]).toHaveLength(2_000_000);
    expect(lines(hunks).slice(1)).toEqual(['short']);
  }, 30_000);

  it('cancelling a running blame yields Cancelled and does not hang', async () => {
    const n = 60_000;
    const text = `${Array.from({ length: n }, (_, i) => `line ${String(i)} ${'y'.repeat(40)}`).join('\n')}\n`;
    const repo = await h.build('cancel', (b) => b.commit('a', { files: { 'f.txt': text } }));
    const port = realBlame(h.stack(), { cacheMaxBytes: 0 });
    const ac = new AbortController();
    const s = port.blame(infoOf(repo), rev('HEAD'), path('f.txt'), {}, { signal: ac.signal });
    const it = s[Symbol.asyncIterator]();
    const first = it.next();
    ac.abort();
    await first.catch(() => undefined);
    const done = await s.completion;
    expect(done.ok ? 'ok' : done.error.code).toBe('Cancelled');
    // The executor stays usable afterwards.
    expect((await blame(repo, 'HEAD', 'f.txt')).length).toBeGreaterThan(0);
  }, 30_000);

  it('a repository record without a worktree (git-dir access) blames the same', async () => {
    const repo = await h.build('norepo', (b) => b.commit('a', { files: { 'f.txt': 'x\n' } }));
    const info: RepositoryInfo = { ...infoOf(repo), worktree: null, gitDir: infoOf(repo).gitDir };
    const port = realBlame(h.stack(), { cacheMaxBytes: 0 });
    const s = port.blame(info, rev('HEAD'), path('f.txt'), {});
    const got: BlameHunk[] = [];
    for await (const x of s) got.push(x);
    expect((await s.completion).ok).toBe(true);
    expect(got).toHaveLength(1);
  });
});

describe('blame cache over real git', () => {
  /** An executor that counts the blame processes it starts. */
  function counting(inner: GitRunner): { runner: GitRunner; blames: () => number } {
    let n = 0;
    const note = (cmd: GitCommand): void => {
      if (cmd.args.includes('blame')) n++;
    };
    return {
      blames: () => n,
      runner: {
        run: (cmd, o) => {
          note(cmd);
          return inner.run(cmd, o);
        },
        stream: (cmd, o) => {
          note(cmd);
          return inner.stream(cmd, o);
        },
      },
    };
  }

  it('serves repeats from the cache, but never a stale moving ref', async () => {
    const repo = await h.build('cache', (b) => b.commit('a', { files: { 'f.txt': 'one\n' } }));
    const stack = h.stack();
    const c = counting(stack.executor);
    const port = realBlame(stack, { executor: c.runner });
    const info = infoOf(repo);
    const first = await run(port.blame(info, rev('HEAD'), path('f.txt'), {}));
    const second = await run(port.blame(info, rev('HEAD'), path('f.txt'), {}));
    expect(second).toEqual(first);
    expect(c.blames()).toBe(1);
    expect(port.cache.size).toBe(1);
    // A new commit moves HEAD: the next blame must see it.
    await repo.writeFile('f.txt', 'one\ntwo\n');
    await repo.git(['add', '-A']);
    await repo.git(['commit', '-q', '-m', 'second']);
    const third = await run(port.blame(info, rev('HEAD'), path('f.txt'), {}));
    expect(lines(third)).toEqual(['one', 'two']);
    expect(c.blames()).toBe(2);
    // The old commit is still cached under its id.
    const old = await run(port.blame(info, rev(repo.oid('a')), path('f.txt'), {}));
    expect(lines(old)).toEqual(['one']);
    expect(c.blames()).toBe(2);
  });

  it('cached and uncached ports return identical hunks for a rename scenario', async () => {
    const body = Array.from({ length: 12 }, (_, i) => long(`r ${String(i)}`)).join('\n');
    const repo = await h.build('cache-rename', (b) =>
      b
        .commit('a', { files: { 'x.txt': `${body}\n` } })
        .exec(['mv', 'x.txt', 'y.txt'])
        .commit('b', { message: 'mv' }),
    );
    const info = infoOf(repo);
    const cached = realBlame(h.stack());
    const plain = realBlame(h.stack(), { cacheMaxBytes: 0 });
    const a = await run(cached.blame(info, rev('HEAD'), path('y.txt'), {}));
    const a2 = await run(cached.blame(info, rev('HEAD'), path('y.txt'), {}));
    const p = await run(plain.blame(info, rev('HEAD'), path('y.txt'), {}));
    expect(a).toEqual(p);
    expect(a2).toEqual(p);
  });
});
