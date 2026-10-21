import * as fc from 'fast-check';
import { afterEach, describe, expect, it } from 'vitest';

import { AppError, err } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import { worldHarness, type WorldHarness } from './__fixtures__/world.js';
import {
  LfsService,
  addLfsPatterns,
  isValidLfsPattern,
  lfsAttributes,
  removeLfsPatterns,
} from './lfs-service.js';

describe('LFS pattern editing (pure)', () => {
  it('appends missing patterns with git lfs track attributes', () => {
    expect(addLfsPatterns('', ['*.psd', 'assets/**'])).toEqual({
      text: `*.psd ${lfsAttributes}\nassets/** ${lfsAttributes}\n`,
      added: ['*.psd', 'assets/**'],
    });
  });

  it('keeps CRLF files CRLF and adds a missing final newline', () => {
    const r = addLfsPatterns('*.txt text\r\n*.bin binary', ['*.zip']);
    expect(r.text).toBe(`*.txt text\r\n*.bin binary\r\n*.zip ${lfsAttributes}\r\n`);
  });

  it('skips patterns already routed through LFS and duplicates in the request', () => {
    const text = `*.psd ${lfsAttributes}\n`;
    expect(addLfsPatterns(text, ['*.psd', '*.mp4', '*.mp4'])).toEqual({
      text: `${text}*.mp4 ${lfsAttributes}\n`,
      added: ['*.mp4'],
    });
  });

  it('adds LFS for a pattern that has other attributes only', () => {
    const r = addLfsPatterns('*.psd binary\n', ['*.psd']);
    expect(r.added).toEqual(['*.psd']);
  });

  it('removes only LFS lines of the given patterns, byte-identical elsewhere', () => {
    const text = `# comment\r\n*.psd ${lfsAttributes}\r\n*.psd binary\n*.mp4 filter=lfs\n`;
    expect(removeLfsPatterns(text, ['*.psd', '*.nope'])).toEqual({
      text: '# comment\r\n*.psd binary\n*.mp4 filter=lfs\n',
      removed: ['*.psd'],
    });
    expect(removeLfsPatterns(`*.a ${lfsAttributes}`, ['*.a']).text).toBe('');
    expect(removeLfsPatterns('', ['*.a'])).toEqual({ text: '', removed: [] });
  });

  it.each(['', '#x', '!x', '"x"', 'a b', 'a\tb', 'a\u0000', 'x'.repeat(1025)])(
    'refuses pattern %j',
    (p) => {
      expect(isValidLfsPattern(p)).toBe(false);
    },
  );

  it.each(['*.psd', 'assets/**/*.bin', 'résumé.pdf', '图片/*.png', 'x'.repeat(1024)])(
    'accepts pattern %j',
    (p) => {
      expect(isValidLfsPattern(p)).toBe(true);
    },
  );

  it('property: removing what was added restores the original text', () => {
    const pattern = fc
      .stringMatching(/^[A-Za-z0-9*./_é图-]{1,12}$/)
      .filter((p) => isValidLfsPattern(p));
    const line = fc.oneof(
      fc.constant('# comment'),
      fc.constant('*.txt text'),
      fc.constant(''),
      pattern.map((p) => `${p} binary`),
    );
    fc.assert(
      fc.property(
        fc.array(line, { maxLength: 6 }),
        fc.constantFrom('\n', '\r\n'),
        fc.uniqueArray(pattern, { minLength: 1, maxLength: 5 }),
        (lines, eol, patterns) => {
          const text = lines.length === 0 ? '' : `${lines.join(eol)}${eol}`;
          const added = addLfsPatterns(text, patterns);
          expect(added.added).toEqual(patterns);
          const removed = removeLfsPatterns(added.text, patterns);
          expect(removed.text).toBe(text);
          expect([...removed.removed].sort()).toEqual([...patterns].sort());
        },
      ),
    );
  });
});

describe('LfsService', () => {
  let h: WorldHarness | undefined;
  afterEach(async () => {
    await h?.dispose();
    h = undefined;
  });

  it('reports the engine status', async () => {
    h = await worldHarness();
    const lfs = new LfsService({ remote: h.world.port, fs: h.world.local.fs });
    expect(await lfs.status(h.session)).toEqual({
      ok: true,
      value: { installed: true, tracked: false, patterns: [] },
    });
  });

  it('tracks and untracks patterns in the root .gitattributes under the write lock', async () => {
    h = await worldHarness();
    const fs = h.world.local.fs;
    const lfs = new LfsService({ remote: h.world.port, fs });
    const writes: unknown[] = [];
    h.session.lock.events.on('writeStart', (e) => writes.push(e));
    expect(await lfs.track(h.session, ['*.psd', '*.mp4'])).toEqual({
      ok: true,
      value: { added: ['*.psd', '*.mp4'] },
    });
    expect(writes).toEqual([{ touches: ['worktree'] }]);
    const text = await fs.readText('/repo/.gitattributes');
    expect(text.ok && text.value).toBe(`*.psd ${lfsAttributes}\n*.mp4 ${lfsAttributes}\n`);
    expect(await lfs.track(h.session, ['*.psd'])).toEqual({ ok: true, value: { added: [] } });
    expect(await lfs.untrack(h.session, ['*.psd'])).toEqual({
      ok: true,
      value: { removed: ['*.psd'] },
    });
    const after = await fs.readText('/repo/.gitattributes');
    expect(after.ok && after.value).toBe(`*.mp4 ${lfsAttributes}\n`);
    expect(await lfs.untrack(h.session, ['*.none'])).toEqual({ ok: true, value: { removed: [] } });
  });

  it('refuses empty and invalid patterns', async () => {
    h = await worldHarness();
    const lfs = new LfsService({ remote: h.world.port, fs: h.world.local.fs });
    for (const patterns of [[], ['a b'], ['ok', '#bad']]) {
      const r = await lfs.track(h.session, patterns);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    }
  });

  it('refuses a bare repository', async () => {
    h = await worldHarness();
    const lfs = new LfsService({ remote: h.world.port, fs: h.world.local.fs });
    const bare = { ...h.session, info: { ...h.session.info, worktree: null, isBare: true } };
    const r = await lfs.track(bare, ['*.psd']);
    expect(r.ok).toBe(false);
    if (!r.ok) expect(r.error.code).toBe('Unsupported');
  });

  it('reports read and write failures other than a missing file', async () => {
    h = await worldHarness();
    const fs = h.world.local.fs;
    const io = () =>
      Promise.resolve(err(AppError.create({ code: 'Io', message: { key: 'io', fallback: 'io' } })));
    const port = (o: Partial<FileSystemPort>): FileSystemPort => ({
      readFile: (p, c) => fs.readFile(p, c),
      readText: (p, c) => fs.readText(p, c),
      writeFileAtomic: (p, d, c) => fs.writeFileAtomic(p, d, c),
      stat: (p, c) => fs.stat(p, c),
      readDir: (p, c) => fs.readDir(p, c),
      mkdirp: (p, c) => fs.mkdirp(p, c),
      remove: (p, x, c) => fs.remove(p, x, c),
      realpath: (p, c) => fs.realpath(p, c),
      rename: (a, b, c) => fs.rename(a, b, c),
      exists: (p, c) => fs.exists(p, c),
      ...o,
    });
    const failingRead = new LfsService({ remote: h.world.port, fs: port({ readText: io }) });
    expect((await failingRead.track(h.session, ['*.psd'])).ok).toBe(false);
    const failingWrite = new LfsService({
      remote: h.world.port,
      fs: port({ writeFileAtomic: io }),
    });
    expect((await failingWrite.untrack(h.session, ['*.psd'])).ok).toBe(true);
    expect((await failingWrite.track(h.session, ['*.psd'])).ok).toBe(false);
  });
});
