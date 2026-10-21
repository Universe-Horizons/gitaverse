/**
 * `WorkingFileService` against an in-memory file system and a recording executor: reads
 * (encodings, EOL, binary, size cap, symlinks, consistency), the command specs `write` builds,
 * option and path validation, `version` and `changedSince`.
 */
import { afterEach, describe, expect, it } from 'vitest';

import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { err, ok, AppError } from '@git-averse/kernel';
import { InMemoryFileSystem, scenarioBuilder } from '@git-averse/testing';

import type { CommandExecutor, CommandSpec } from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import { WorkingFileService } from './service.js';
import type { WorkingFile } from './types.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

async function setup(maxFileBytes?: number) {
  const session = await createTestSession({
    readModel: scenarioBuilder({ path: '/repo' })
      .commit('a', { files: { 'a.txt': 'a\n' } })
      .build(),
  });
  sessions.push(session);
  const fs = new InMemoryFileSystem();
  fs.seedDir('/repo');
  fs.seedDir('/outside');
  const specs: CommandSpec[] = [];
  const answers: unknown[] = [];
  const executor = {
    run: (_s: unknown, spec: CommandSpec) => {
      specs.push(spec);
      const next = answers.shift();
      return Promise.resolve(
        next ?? ok({ opId: 'op-1', value: { path: 'x' }, warnings: [] as const }),
      );
    },
  } as unknown as CommandExecutor;
  const service = new WorkingFileService({
    executor,
    fs,
    ...(maxFileBytes === undefined ? {} : { maxFileBytes }),
  });
  return { session: session as RepositorySession, fs, service, specs, answers };
}

function value<T>(r: { ok: true; value: T } | { ok: false; error: AppError }): T {
  if (!r.ok) throw new Error(`${r.error.code} ${r.error.message.key}`);
  return r.value;
}

function code(r: { ok: boolean; error?: AppError }): string {
  if (r.ok || r.error === undefined) throw new Error('expected an error');
  return `${r.error.code}:${r.error.message.key}`;
}

describe('read', () => {
  it('reads UTF-8 text with its version and EOL style', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/src/a.ts': 'one\r\ntwo\r\n' });
    const f = value(await service.read(session, 'src/a.ts'));
    expect(f).toMatchObject({
      path: 'src/a.ts',
      binary: false,
      content: 'one\r\ntwo\r\n',
      encoding: 'utf-8',
      bom: false,
      eol: 'crlf',
      lossy: false,
      symlink: false,
    });
    expect(f.version.size).toBe(10);
  });

  it('accepts native absolute paths inside the worktree', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'x' });
    expect(value(await service.read(session, '/repo/a.txt')).path).toBe('a.txt');
  });

  it('decodes BOM-marked UTF-16 and latin1 content', async () => {
    const { session, fs, service } = await setup();
    fs.seed({
      '/repo/u16.txt': Uint8Array.from([0xff, 0xfe, 0x68, 0, 0xe9, 0]),
      '/repo/l1.txt': Uint8Array.from([0x63, 0x61, 0x66, 0xe9]),
    });
    expect(value(await service.read(session, 'u16.txt'))).toMatchObject({
      content: 'hé',
      encoding: 'utf-16le',
      bom: true,
    });
    expect(value(await service.read(session, 'l1.txt'))).toMatchObject({
      content: 'café',
      encoding: 'latin1',
    });
  });

  it('passes an encoding hint on', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/h.txt': Uint8Array.from([0xc3, 0xa9]) });
    const f = value(await service.read(session, 'h.txt', { encoding: 'latin1' }));
    expect(f.encoding).toBe('latin1');
  });

  it('reports binary files without content', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/b.bin': Uint8Array.from([0, 1, 2, 0, 0, 255]) });
    expect(value(await service.read(session, 'b.bin'))).toMatchObject({
      binary: true,
      content: '',
      encoding: 'binary',
    });
  });

  it('reads an empty file', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/e.txt': '' });
    expect(value(await service.read(session, 'e.txt'))).toMatchObject({
      content: '',
      eol: 'none',
      version: { size: 0 },
    });
  });

  it('answers NotFound for a missing file', async () => {
    const { session, service } = await setup();
    expect(code(await service.read(session, 'nope.txt'))).toBe('NotFound:files.notFound');
    expect(code(await service.read(session, 'no/such/dir/x.txt'))).toBe('NotFound:files.notFound');
  });

  it('refuses directories', async () => {
    const { session, fs, service } = await setup();
    fs.seedDir('/repo/dir');
    expect(code(await service.read(session, 'dir'))).toBe('InvalidArgument:files.notAFile');
  });

  it('refuses traversal, outside paths and .git', async () => {
    const { session, service } = await setup();
    expect(code(await service.read(session, '../outside/x'))).toMatch(/^InvalidArgument/);
    expect(code(await service.read(session, '/etc/passwd'))).toBe(
      'InvalidArgument:files.path.outside',
    );
    expect(code(await service.read(session, '.git/config'))).toBe(
      'InvalidArgument:files.path.gitDir',
    );
  });

  it('refuses a symlink that escapes and flags one that stays inside', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/outside/secret.txt': 'top secret', '/repo/real.txt': 'real' });
    fs.symlink('/repo/evil.txt', '/outside/secret.txt');
    fs.symlink('/repo/dir-link', '/outside');
    fs.symlink('/repo/ok.txt', '/repo/real.txt');
    expect(code(await service.read(session, 'evil.txt'))).toBe('InvalidArgument:files.path.escape');
    expect(code(await service.read(session, 'dir-link/secret.txt'))).toBe(
      'InvalidArgument:files.path.escape',
    );
    const inside = value(await service.read(session, 'ok.txt'));
    expect(inside).toMatchObject({ content: 'real', symlink: true });
  });

  it('refuses files above the size cap, per call and per service', async () => {
    const { session, fs, service } = await setup(10);
    fs.seed({ '/repo/big.txt': 'x'.repeat(11), '/repo/small.txt': 'x'.repeat(10) });
    expect(code(await service.read(session, 'big.txt'))).toBe('PreconditionFailed:files.tooLarge');
    expect(value(await service.read(session, 'small.txt')).content).toHaveLength(10);
    expect(code(await service.read(session, 'small.txt', { maxBytes: 5 }))).toBe(
      'PreconditionFailed:files.tooLarge',
    );
  });

  it('reads a large file within the default cap', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/large.txt': 'abcdefghij\n'.repeat(500_000) });
    const f = value(await service.read(session, 'large.txt'));
    expect(f.content).toHaveLength(5_500_000);
  });

  it('reports lossy decoding of invalid UTF-8 declared by a hint', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/odd.txt': Uint8Array.from([0xff, 0xfe, 0x68, 0, 0x69]) });
    expect(value(await service.read(session, 'odd.txt')).lossy).toBe(true);
  });

  it('passes file system errors and cancellation through', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'a' });
    fs.failNext('readFile', 'Io');
    expect(code(await service.read(session, 'a.txt'))).toMatch(/^Io:/);
    const ctl = new AbortController();
    ctl.abort();
    expect(code(await service.read(session, 'a.txt', { signal: ctl.signal }))).toMatch(
      /^Cancelled:/,
    );
  });

  it('refuses a bare repository', async () => {
    const { service } = await setup();
    const bare = { info: { worktree: null } } as unknown as RepositorySession;
    expect(code(await service.read(bare, 'a.txt'))).toBe('PreconditionFailed:files.bareRepository');
  });

  it('keeps the older version when the file changes while it is read', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'old' });
    const original = fs.stat.bind(fs);
    let calls = 0;
    // A writer rewrites the file between the two stats of every attempt.
    fs.stat = async (path, o) => {
      calls++;
      if (calls % 2 === 0 && path === '/repo/a.txt') {
        await fs.writeFileAtomic('/repo/a.txt', `new ${String(calls)}`);
      }
      return original(path, o);
    };
    const r = value(await service.read(session, 'a.txt'));
    expect(calls).toBeGreaterThan(4);
    // The returned version is the one seen before reading, not the later one.
    const now = value(await service.version(session, 'a.txt'));
    expect(r.version).not.toEqual(now);
  });

  it('retries a read that raced a writer and returns the stable result', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'old' });
    const original = fs.stat.bind(fs);
    let calls = 0;
    fs.stat = async (path, o) => {
      calls++;
      // Only the first attempt is disturbed.
      if (calls === 2 && path === '/repo/a.txt') await fs.writeFileAtomic('/repo/a.txt', 'newer!');
      return original(path, o);
    };
    const f: WorkingFile = value(await service.read(session, 'a.txt'));
    expect(f.content).toBe('newer!');
    expect(f.version.size).toBe(6);
  });
});

describe('read edge cases', () => {
  it('reports NotFound when the file vanishes between the checks', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'a' });
    const original = fs.stat.bind(fs);
    fs.stat = (path, o) => (path === '/repo/a.txt' ? Promise.resolve(ok(null)) : original(path, o));
    expect(code(await service.read(session, 'a.txt'))).toBe('NotFound:files.notFound');
  });

  it('passes signal and timeout to the file system', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'a' });
    const ctl = new AbortController();
    expect(
      value(await service.read(session, 'a.txt', { signal: ctl.signal, timeoutMs: 1000 })).content,
    ).toBe('a');
    expect(value(await service.version(session, 'a.txt', { signal: ctl.signal }))).not.toBeNull();
  });

  it('reports a vanished file in version() as null', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'a' });
    const original = fs.stat.bind(fs);
    fs.stat = (path, o) => (path === '/repo/a.txt' ? Promise.resolve(ok(null)) : original(path, o));
    expect(value(await service.version(session, 'a.txt'))).toBeNull();
  });
});

describe('write', () => {
  const opts = { encoding: 'utf-8', eol: 'lf' } as const;

  it('runs file.write with defaults filled in', async () => {
    const { session, service, specs } = await setup();
    value(await service.write(session, 'dir/a.txt', 'hello\n', opts));
    expect(specs).toEqual([
      {
        type: 'file.write',
        params: {
          path: 'dir/a.txt',
          content: 'hello\n',
          encoding: 'utf-8',
          eol: 'lf',
          bom: false,
          stage: false,
        },
      },
    ]);
  });

  it('converts absolute paths and passes stage, bom and expected on', async () => {
    const { session, service, specs } = await setup();
    const expected = { mtimeMs: 5, size: 3 };
    value(
      await service.write(
        session,
        '/repo/a.txt',
        'x',
        { encoding: 'utf-16le', eol: 'crlf', bom: true, stage: true, expected },
        { opId: 'op-9' },
      ),
    );
    expect(specs[0]?.params).toEqual({
      path: 'a.txt',
      content: 'x',
      encoding: 'utf-16le',
      eol: 'crlf',
      bom: true,
      stage: true,
      expected,
    });
  });

  it('passes expected: null (must not exist) through', async () => {
    const { session, service, specs } = await setup();
    value(await service.write(session, 'n.txt', 'x', { ...opts, expected: null }));
    expect(specs[0]?.params).toMatchObject({ expected: null });
  });

  it('refuses bad paths without running anything', async () => {
    const { session, service, specs } = await setup();
    for (const p of ['../x', '/etc/passwd', '.git/hooks/pre-commit', '', 'dir/']) {
      expect(code(await service.write(session, p, 'x', opts)), p).toMatch(/^InvalidArgument/);
    }
    expect(specs).toEqual([]);
  });

  it('refuses unknown options and unencodable text without running anything', async () => {
    const { session, service, specs } = await setup();
    expect(
      code(await service.write(session, 'a', 'x', { encoding: 'ebcdic', eol: 'lf' } as never)),
    ).toBe('InvalidArgument:files.options');
    expect(
      code(await service.write(session, 'a', 'x', { encoding: 'utf-8', eol: 'cr' } as never)),
    ).toBe('InvalidArgument:files.options');
    expect(code(await service.write(session, 'a', '日本', { encoding: 'latin1', eol: 'lf' }))).toBe(
      'InvalidArgument:files.unencodable',
    );
    expect(code(await service.write(session, 'a', '\ud800', opts))).toBe(
      'InvalidArgument:files.unencodable',
    );
    expect(specs).toEqual([]);
  });

  it('refuses content over the size cap', async () => {
    const { session, service, specs } = await setup(8);
    expect(code(await service.write(session, 'a', '123456789', opts))).toBe(
      'InvalidArgument:files.tooLarge',
    );
    value(await service.write(session, 'a', '12345678', opts));
    expect(specs).toHaveLength(1);
  });

  it('counts encoded bytes against the cap (UTF-16 doubles)', async () => {
    const { session, service } = await setup(8);
    expect(
      code(await service.write(session, 'a', '12345', { encoding: 'utf-16le', eol: 'keep' })),
    ).toBe('InvalidArgument:files.tooLarge');
  });

  it('returns the executor error unchanged', async () => {
    const { session, service, answers } = await setup();
    const e = AppError.create({ code: 'Stale', message: { key: 'files.stale', fallback: 's' } });
    answers.push(err(e));
    const r = await service.write(session, 'a', 'x', opts);
    expect(!r.ok && r.error).toBe(e);
  });
});

describe('version and changedSince', () => {
  it('reports the version, or null for a missing file', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'abc' });
    expect(value(await service.version(session, 'a.txt'))).toMatchObject({ size: 3 });
    expect(value(await service.version(session, 'missing.txt'))).toBeNull();
    fs.seedDir('/repo/d');
    expect(code(await service.version(session, 'd'))).toBe('InvalidArgument:files.notAFile');
  });

  it('classifies unchanged, modified, deleted and created', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'abc' });
    const seen = value(await service.version(session, 'a.txt'));
    expect(value(await service.changedSince(session, 'a.txt', seen))).toBe('unchanged');
    await fs.writeFileAtomic('/repo/a.txt', 'abcd');
    expect(value(await service.changedSince(session, 'a.txt', seen))).toBe('modified');
    await fs.remove('/repo/a.txt', { recursive: false });
    expect(value(await service.changedSince(session, 'a.txt', seen))).toBe('deleted');
    expect(value(await service.changedSince(session, 'a.txt', null))).toBe('unchanged');
    await fs.writeFileAtomic('/repo/a.txt', 'x');
    expect(value(await service.changedSince(session, 'a.txt', null))).toBe('created');
  });

  it('detects a same-size rewrite through the modification time', async () => {
    const { session, fs, service } = await setup();
    fs.seed({ '/repo/a.txt': 'abc' });
    const seen = value(await service.version(session, 'a.txt'));
    await fs.writeFileAtomic('/repo/a.txt', 'xyz');
    expect(value(await service.changedSince(session, 'a.txt', seen))).toBe('modified');
  });

  it('refuses escaping paths', async () => {
    const { session, service } = await setup();
    expect(code(await service.changedSince(session, '../x', null))).toMatch(/^InvalidArgument/);
  });
});
