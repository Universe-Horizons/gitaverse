/** Methods of working files (over a scripted service) and the terminal (over a fake pty). */
import * as fc from 'fast-check';
import { afterEach, describe, expect, it } from 'vitest';

import { AppError } from '@git-averse/kernel';

import { bootUnit, codeOf, must, settle, type UnitRig } from './__fixtures__/unit-rig.js';

let rig: UnitRig;
afterEach(async () => {
  await rig.dispose();
});

const enc = new TextEncoder();
const dec = new TextDecoder();

describe('files.read', () => {
  it('maps the file, keeps CRLF and unicode byte-exact, and passes options', async () => {
    rig = await bootUnit();
    rig.files.file = {
      ...rig.files.file,
      content: 'zeile ü\r\n日本語 🎉\r\n',
      eol: 'crlf',
      bom: true,
      encoding: 'utf-16le',
    };
    const r = must(
      await rig.client.call('files.read', {
        repoId: rig.repoId,
        path: 'dir/a.txt',
        encoding: 'utf-16le',
        maxBytes: 1000,
      }),
    );
    expect(r).toEqual({
      path: 'a.txt',
      binary: false,
      content: 'zeile ü\r\n日本語 🎉\r\n',
      encoding: 'utf-16le',
      bom: true,
      eol: 'crlf',
      lossy: false,
      symlink: false,
      version: { mtimeMs: 1000, size: 14 },
    });
    expect(rig.files.calls[0]?.args[0]).toBe('dir/a.txt');
    expect(rig.files.calls[0]?.args[1]).toMatchObject({ encoding: 'utf-16le', maxBytes: 1000 });
  });

  it('a binary file arrives flagged with empty content', async () => {
    rig = await bootUnit();
    rig.files.file = { ...rig.files.file, binary: true, content: '', encoding: 'binary' };
    const r = must(await rig.client.call('files.read', { repoId: rig.repoId, path: 'img.png' }));
    expect(r).toMatchObject({ binary: true, content: '', encoding: 'binary' });
  });

  it('passes service errors through (NotFound, too large, outside the tree)', async () => {
    rig = await bootUnit();
    for (const code of ['NotFound', 'PreconditionFailed', 'InvalidArgument'] as const) {
      rig.files.failure = AppError.create({ code, message: { key: 'f', fallback: 'f' } });
      expect(codeOf(await rig.client.call('files.read', { repoId: rig.repoId, path: 'x' }))).toBe(
        code,
      );
    }
  });

  it('refuses an unknown repository without calling the service', async () => {
    rig = await bootUnit();
    expect(codeOf(await rig.client.call('files.read', { repoId: 'r-9', path: 'x' }))).toBe(
      'NotFound',
    );
    expect(rig.files.calls).toHaveLength(0);
  });
});

describe('files.write', () => {
  const base = { path: 'a.txt', content: 'hello\r\n', encoding: 'utf-8', eol: 'crlf' } as const;

  it('hands the request to the service as one command and hides undo internals', async () => {
    rig = await bootUnit();
    const r = must(
      await rig.client.call('files.write', {
        repoId: rig.repoId,
        ...base,
        bom: true,
        stage: true,
        expected: { mtimeMs: 1000, size: 14 },
      }),
    );
    expect(r.opId).toBe('op-1');
    expect(r.journalEntryId).toBe('j1');
    expect(r.value).toEqual({
      path: 'a.txt',
      created: false,
      changed: true,
      bytes: 14,
      staged: true,
      createdDirs: [],
      version: { mtimeMs: 2000, size: 14 },
    });
    expect(JSON.stringify(r)).not.toMatch(/indexAfter|"before"|"after"/);
    const [path, content, options, run] = rig.files.calls[0]?.args ?? [];
    expect(path).toBe('a.txt');
    expect(content).toBe('hello\r\n');
    expect(options).toEqual({
      encoding: 'utf-8',
      eol: 'crlf',
      bom: true,
      stage: true,
      expected: { mtimeMs: 1000, size: 14 },
    });
    // The correlation id is the operation id, so `commands.cancel` reaches the command.
    const ro = run as { opId: string; correlationId: string };
    expect(ro.opId).toBeTypeOf('string');
    expect(ro.opId).toBe(ro.correlationId);
  });

  it('`expected: null` means the file must not exist and is passed as null', async () => {
    rig = await bootUnit();
    must(await rig.client.call('files.write', { repoId: rig.repoId, ...base, expected: null }));
    expect((rig.files.calls[0]?.args[2] as { expected: unknown }).expected).toBeNull();
    must(await rig.client.call('files.write', { repoId: rig.repoId, ...base }));
    expect(rig.files.calls[1]?.args[2]).not.toHaveProperty('expected');
  });

  it('passes Stale and other failures through', async () => {
    rig = await bootUnit();
    rig.files.failure = AppError.create({
      code: 'Stale',
      message: { key: 'files.stale', fallback: 'The file changed on disk.' },
      details: { what: 'modified' },
    });
    const r = await rig.client.call('files.write', { repoId: rig.repoId, ...base });
    expect(codeOf(r)).toBe('Stale');
  });

  it('refuses over-long content and bad encodings before the service sees them', async () => {
    rig = await bootUnit();
    const big = await rig.client.call('files.write', {
      repoId: rig.repoId,
      ...base,
      content: 'x'.repeat(16 * 1024 * 1024 + 1),
    });
    expect(codeOf(big)).toBe('InvalidArgument');
    expect(
      codeOf(
        await rig.client.call('files.write', {
          repoId: rig.repoId,
          ...base,
          encoding: 'binary' as never,
        }),
      ),
    ).toBe('InvalidArgument');
    expect(rig.files.calls).toHaveLength(0);
  });
});

describe('files.version and files.changedSince', () => {
  it('answer versions, nulls and the change kind', async () => {
    rig = await bootUnit();
    expect(must(await rig.client.call('files.version', { repoId: rig.repoId, path: 'a' }))).toEqual(
      {
        version: { mtimeMs: 1000, size: 14 },
      },
    );
    rig.files.version_ = null;
    expect(
      must(await rig.client.call('files.version', { repoId: rig.repoId, path: 'a' })).version,
    ).toBeNull();
    for (const change of ['unchanged', 'modified', 'deleted', 'created'] as const) {
      rig.files.change = change;
      expect(
        must(
          await rig.client.call('files.changedSince', {
            repoId: rig.repoId,
            path: 'a',
            seen: null,
          }),
        ).change,
      ).toBe(change);
    }
    expect(rig.files.calls.at(-1)?.args[1]).toBeNull();
  });

  it('are Unsupported without the service', async () => {
    rig = await bootUnit({ omit: ['files'] });
    expect(codeOf(await rig.client.call('files.version', { repoId: rig.repoId, path: 'a' }))).toBe(
      'Unsupported',
    );
    expect(codeOf(await rig.client.call('files.read', { repoId: rig.repoId, path: 'a' }))).toBe(
      'Unsupported',
    );
  });
});

describe('terminal', () => {
  const open = async () => {
    const r = must(
      await rig.client.call('terminal.open', { repoId: rig.repoId, cols: 100, rows: 30 }),
    );
    return r;
  };

  it('opens a terminal in the worktree with the requested size and lists it', async () => {
    rig = await bootUnit();
    const t = await open();
    expect(t.info).toMatchObject({
      id: t.id,
      repoId: rig.repoId,
      state: 'running',
      cols: 100,
      rows: 30,
      worktree: '/repo',
      cwd: '/repo',
    });
    expect(rig.pty.spawned[0]).toMatchObject({ cwd: '/repo', shell: { executable: '/bin/sh' } });
    const list = must(await rig.client.call('terminal.list', {}));
    expect(list.terminals.map((x) => x.id)).toEqual([t.id]);
    expect(
      must(await rig.client.call('terminal.list', { repoId: rig.repoId })).terminals,
    ).toHaveLength(1);
    expect(
      must(await rig.client.call('terminal.list', { worktree: '/elsewhere' })).terminals,
    ).toHaveLength(0);
  });

  it('passes an environment and refuses another directory than a worktree of the repository', async () => {
    rig = await bootUnit();
    must(await rig.client.call('terminal.open', { repoId: rig.repoId, env: { FOO: 'bar' } }));
    expect(rig.pty.spawned[0]?.env).toEqual({ FOO: 'bar' });
    expect(
      codeOf(await rig.client.call('terminal.open', { repoId: rig.repoId, worktree: '/etc' })),
    ).toBe('InvalidArgument');
    expect(rig.pty.spawned).toHaveLength(1);
  });

  it('a pty that cannot start is an error', async () => {
    rig = await bootUnit();
    rig.pty.failWith = {
      ok: false,
      error: AppError.create({ code: 'NotFound', message: { key: 'pty', fallback: 'no shell' } }),
    };
    expect(codeOf(await rig.client.call('terminal.open', { repoId: rig.repoId }))).toBe('NotFound');
  });

  it('writes text and bytes; a character split across two byte writes arrives whole', async () => {
    rig = await bootUnit();
    const t = await open();
    must(await rig.client.call('terminal.write', { id: t.id, data: 'ls\r' }));
    const euro = enc.encode('€'); // 3 bytes
    must(await rig.client.call('terminal.write', { id: t.id, data: euro.slice(0, 1) }));
    must(await rig.client.call('terminal.write', { id: t.id, data: euro.slice(1) }));
    must(await rig.client.call('terminal.write', { id: t.id, data: enc.encode('日本🎉\n') }));
    expect(rig.pty.last.written.join('')).toBe('ls\r€日本🎉\n');
  });

  it('text after an incomplete byte sequence keeps the order and does not corrupt later bytes', async () => {
    rig = await bootUnit();
    const t = await open();
    const euro = enc.encode('€');
    must(await rig.client.call('terminal.write', { id: t.id, data: euro.slice(0, 2) }));
    must(await rig.client.call('terminal.write', { id: t.id, data: 'a' }));
    must(await rig.client.call('terminal.write', { id: t.id, data: enc.encode('b€') }));
    expect(rig.pty.last.written.join('')).toBe('�ab€');
  });

  it('any split of a byte string decodes to the same text (property)', async () => {
    rig = await bootUnit();
    const t = await open();
    await fc.assert(
      fc.asyncProperty(
        fc.string({ unit: 'grapheme', minLength: 1, maxLength: 40 }),
        fc.array(fc.nat(100), { maxLength: 6 }),
        async (text, cuts) => {
          const bytes = enc.encode(text);
          const points = [...new Set(cuts.map((c) => c % (bytes.length + 1)))].sort(
            (a, b) => a - b,
          );
          const before = rig.pty.last.written.length;
          let from = 0;
          for (const p of [...points, bytes.length]) {
            if (p > from)
              must(
                await rig.client.call('terminal.write', { id: t.id, data: bytes.slice(from, p) }),
              );
            from = Math.max(from, p);
          }
          return rig.pty.last.written.slice(before).join('') === text;
        },
      ),
      { numRuns: 40 },
    );
  });

  it('unknown terminals are NotFound for every method', async () => {
    rig = await bootUnit();
    const id = 'term-999';
    expect(codeOf(await rig.client.call('terminal.write', { id, data: 'x' }))).toBe('NotFound');
    expect(codeOf(await rig.client.call('terminal.write', { id, data: new Uint8Array([1]) }))).toBe(
      'NotFound',
    );
    expect(codeOf(await rig.client.call('terminal.resize', { id, cols: 1, rows: 1 }))).toBe(
      'NotFound',
    );
    expect(codeOf(await rig.client.call('terminal.close', { id }))).toBe('NotFound');
    expect(codeOf(await rig.client.call('terminal.replay', { id }))).toBe('NotFound');
  });

  it('resizes, and refuses a size the pty rejects', async () => {
    rig = await bootUnit();
    const t = await open();
    must(await rig.client.call('terminal.resize', { id: t.id, cols: 120, rows: 40 }));
    expect(rig.pty.last).toMatchObject({ cols: 120, rows: 40 });
    expect(
      codeOf(await rig.client.call('terminal.resize', { id: t.id, cols: 5000, rows: 5000 })),
    ).toBe('InvalidArgument');
  });

  it('writing to an exited terminal fails; close removes it', async () => {
    rig = await bootUnit();
    const t = await open();
    rig.pty.last.end({ exitCode: 3 });
    await settle();
    expect(codeOf(await rig.client.call('terminal.write', { id: t.id, data: 'x' }))).toBe(
      'PreconditionFailed',
    );
    const list = must(await rig.client.call('terminal.list', {}));
    expect(list.terminals[0]).toMatchObject({ state: 'exited', exit: { exitCode: 3 } });
    must(await rig.client.call('terminal.close', { id: t.id }));
    expect(must(await rig.client.call('terminal.list', {})).terminals).toEqual([]);
    expect(codeOf(await rig.client.call('terminal.close', { id: t.id }))).toBe('NotFound');
  });

  it('replay returns the buffered output as UTF-8 bytes with the offset to continue at', async () => {
    rig = await bootUnit();
    const t = await open();
    rig.pty.last.emit('héllo ');
    rig.pty.last.emit('日本語 🎉\r\n');
    const r = must(await rig.client.call('terminal.replay', { id: t.id }));
    expect(dec.decode(r.data)).toBe('héllo 日本語 🎉\r\n');
    expect(r.truncated).toBe(false);
    expect(r.offset).toBe('héllo 日本語 🎉\r\n'.length);
    expect(r.info.id).toBe(t.id);
    // Replaying does not leave a listener behind.
    rig.pty.last.emit('more');
    expect(dec.decode(must(await rig.client.call('terminal.replay', { id: t.id })).data)).toContain(
      'more',
    );
  });

  it('is Unsupported without the service', async () => {
    rig = await bootUnit({ omit: ['terminal'] });
    expect(codeOf(await rig.client.call('terminal.open', { repoId: rig.repoId }))).toBe(
      'Unsupported',
    );
    expect(codeOf(await rig.client.call('terminal.list', {}))).toBe('Unsupported');
    expect(codeOf(await rig.client.call('terminal.write', { id: 'x', data: 'y' }))).toBe(
      'Unsupported',
    );
  });

  it('open for an unknown repository is NotFound and starts no process', async () => {
    rig = await bootUnit();
    expect(codeOf(await rig.client.call('terminal.open', { repoId: 'r-404' }))).toBe('NotFound');
    expect(rig.pty.spawned).toHaveLength(0);
  });
});
