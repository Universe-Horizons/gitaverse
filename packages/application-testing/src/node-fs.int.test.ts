/**
 * nodeFileSystem against a temporary directory: results are `Result`s (`NotFound` / `Io`),
 * never rejections, and paths with spaces and non-ASCII characters work.
 */
import { mkdtemp, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { nodeFileSystem as fs } from './node-fs.js';

let dir: string;
beforeAll(async () => {
  dir = await mkdtemp(join(tmpdir(), 'git-averse-nodefs-'));
});
afterAll(async () => {
  await rm(dir, { recursive: true, force: true });
});

const code = (r: { ok: boolean; error?: { code: string } }) => (r.ok ? 'ok' : r.error?.code);

describe('nodeFileSystem', () => {
  it('writes atomically and reads back bytes and text, CRLF intact', async () => {
    const p = join(dir, 'só espaço ü.txt');
    expect(await fs.writeFileAtomic(p, 'one\r\ntwo\n')).toEqual({ ok: true, value: undefined });
    expect(await fs.readText(p)).toEqual({ ok: true, value: 'one\r\ntwo\n' });
    const bytes = await fs.readFile(p);
    expect(bytes.ok && new TextDecoder().decode(bytes.value)).toBe('one\r\ntwo\n');
    expect(await fs.exists(p)).toBe(true);
    expect(await fs.exists(`${p}.tmp`)).toBe(false);
  });

  it('stats files and directories, and reports a missing path as null', async () => {
    const p = join(dir, 'stat.txt');
    await fs.writeFileAtomic(p, new Uint8Array([1, 2, 3]));
    const file = await fs.stat(p);
    expect(file.ok && file.value?.kind).toBe('file');
    expect(file.ok && file.value?.size).toBe(3);
    const d = await fs.stat(dir);
    expect(d.ok && d.value?.kind).toBe('directory');
    expect(await fs.stat(join(dir, 'missing'))).toEqual({ ok: true, value: null });
  });

  it('answers NotFound for a missing file and Io for other failures, with the path', async () => {
    const missing = join(dir, 'nope.txt');
    const r = await fs.readFile(missing);
    expect(code(r)).toBe('NotFound');
    expect(!r.ok && r.error.details).toMatchObject({ path: missing, osCode: 'ENOENT' });
    expect(code(await fs.readDir(missing))).toBe('NotFound');
    expect(code(await fs.realpath(missing))).toBe('NotFound');
    // Reading a directory as a file is EISDIR.
    const dirRead = await fs.readText(dir);
    expect(code(dirRead)).toBe('Io');
    expect(!dirRead.ok && dirRead.error.details).toMatchObject({ osCode: 'EISDIR' });
  });

  it('lists entries with their kinds without following symbolic links', async () => {
    const root = join(dir, 'list');
    expect(code(await fs.mkdirp(join(root, 'sub', 'deep')))).toBe('ok');
    await fs.writeFileAtomic(join(root, 'f.txt'), 'f');
    await symlink('f.txt', join(root, 'link'));
    const r = await fs.readDir(root);
    const entries = r.ok ? [...r.value].sort((a, b) => a.name.localeCompare(b.name)) : [];
    expect(entries).toEqual([
      { name: 'f.txt', kind: 'file' },
      { name: 'link', kind: 'symlink' },
      { name: 'sub', kind: 'directory' },
    ]);
    const viaLink = await fs.stat(join(root, 'link'));
    expect(viaLink.ok && viaLink.value?.kind).toBe('file');
    const real = await fs.realpath(join(root, 'link'));
    expect(real.ok && real.value.endsWith(join('list', 'f.txt'))).toBe(true);
  });

  it('renames and removes, recursively when asked', async () => {
    const root = join(dir, 'rm');
    await fs.mkdirp(join(root, 'a'));
    await fs.writeFileAtomic(join(root, 'a', 'x.txt'), 'x');
    expect(code(await fs.rename(join(root, 'a', 'x.txt'), join(root, 'y.txt')))).toBe('ok');
    expect(await fs.exists(join(root, 'y.txt'))).toBe(true);
    expect(code(await fs.remove(join(root, 'a'), { recursive: false }))).toBe('ok');
    expect(code(await fs.remove(join(root, 'missing'), { recursive: false }))).toBe('ok');
    await fs.mkdirp(join(root, 'tree', 'inner'));
    const notEmpty = await fs.remove(join(root, 'tree'), { recursive: false });
    expect(code(notEmpty)).toBe('Io');
    expect(!notEmpty.ok && notEmpty.error.details).toMatchObject({ osCode: 'ENOTEMPTY' });
    expect(code(await fs.remove(join(root, 'tree'), { recursive: true }))).toBe('ok');
    expect(await fs.exists(join(root, 'tree'))).toBe(false);
    expect(code(await fs.remove(join(root, 'y.txt'), { recursive: false }))).toBe('ok');
    expect(await fs.exists(join(root, 'y.txt'))).toBe(false);
  });
});
