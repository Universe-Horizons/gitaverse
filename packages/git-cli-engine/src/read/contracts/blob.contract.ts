/** Contract of `BlobPort` (file contents and trees at revisions). */
import { expect, it } from 'vitest';

import { unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';
import type { BlobPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  errCode,
  hexLength,
  text,
  unbornScenarios,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;

export const blobContract = defineContract<BlobPort, ReadSubject<BlobPort>>('BlobPort', (make) => {
  it.each(allScenarios)(
    '%s: the root tree of HEAD lists, and its files read back',
    async (scenario) => {
      const { port, info } = await make(scenario);
      const root = await port.lsTree(info, rev('HEAD'));
      if (unbornScenarios.has(scenario)) {
        expect(errCode(root)).toBe('UnknownRevision');
        expect(errCode(await port.read(info, rev('HEAD'), path('README.md'), {}))).toBe(
          'UnknownRevision',
        );
        return;
      }
      const entries = unwrapOk(root);
      expect(entries.length).toBeGreaterThan(0);
      for (const e of entries) {
        expect(e.oid).toHaveLength(hexLength(info));
        expect(['blob', 'tree', 'commit']).toContain(e.type);
        expect(e.path.includes('/')).toBe(false);
      }
      for (const e of entries.filter((x) => x.type === 'blob')) {
        const b = unwrapOk(await port.read(info, rev('HEAD'), e.path, {}));
        expect([b.oid, b.size, b.truncated]).toEqual([e.oid, e.size, false]);
        expect(unwrapOk(await port.info(info, rev('HEAD'), e.path))).toEqual(b.info);
      }
      for (const e of entries.filter((x) => x.type === 'tree')) {
        const sub = unwrapOk(await port.lsTree(info, rev('HEAD'), e.path));
        expect(sub.every((x) => x.path.startsWith(`${e.path}/`))).toBe(true);
      }
    },
  );

  it('reads files at revisions', async () => {
    const s = await make('basic');
    const readme = unwrapOk(await s.port.read(s.info, rev('HEAD'), path('README.md'), {}));
    expect(text(readme.bytes)).toBe('hello world\n');
    expect(readme).toMatchObject({ size: 12, truncated: false });
    expect(readme.info).toEqual({ isBinary: false, size: 12 });
    expect(readme.oid).toHaveLength(hexLength(s.info));
    const old = unwrapOk(await s.port.read(s.info, rev(s.oid('a')), path('README.md'), {}));
    expect(text(old.bytes)).toBe('hello\n');
    const nested = unwrapOk(await s.port.read(s.info, rev('feature'), path('src/index.ts'), {}));
    expect(text(nested.bytes)).toBe('export {};\n');
  });

  it('maxBytes truncates and keeps the full size', async () => {
    const s = await make('basic');
    const cut = unwrapOk(
      await s.port.read(s.info, rev('HEAD'), path('README.md'), { maxBytes: 5 }),
    );
    expect(text(cut.bytes)).toBe('hello');
    expect(cut).toMatchObject({ size: 12, truncated: true });
    const none = unwrapOk(
      await s.port.read(s.info, rev('HEAD'), path('README.md'), { maxBytes: 0 }),
    );
    expect(none.bytes).toHaveLength(0);
    expect(none.truncated).toBe(true);
    const exact = unwrapOk(
      await s.port.read(s.info, rev('HEAD'), path('README.md'), { maxBytes: 12 }),
    );
    expect(exact.truncated).toBe(false);
  });

  it('binary sniffing and MIME types', async () => {
    const s = await make('binary');
    const png = unwrapOk(await s.port.read(s.info, rev('HEAD'), path('image.png'), {}));
    expect(png.info).toEqual({ isBinary: true, mime: 'image/png', size: 18 });
    expect(unwrapOk(await s.port.info(s.info, rev('HEAD'), path('image.png')))).toEqual(png.info);
    expect(unwrapOk(await s.port.info(s.info, rev('HEAD'), path('text.txt')))).toEqual({
      isBinary: false,
      size: 5,
    });
  });

  it('unicode, space and glob-character paths; CRLF bytes are kept', async () => {
    const s = await make('unicode-paths');
    for (const [p, content] of [
      ['café.txt', 'accent changed\n'],
      ['日本語/ファイル.md', 'japanese\n'],
      ['with space/file name.txt', 'spaces\n'],
      ['emoji-😀.txt', 'emoji\n'],
      ['[glob]{set}.txt', 'glob characters\n'],
    ] as const) {
      expect(text(unwrapOk(await s.port.read(s.info, rev('HEAD'), path(p), {})).bytes)).toBe(
        content,
      );
    }
    const crlf = await make('crlf');
    const w = unwrapOk(await crlf.port.read(crlf.info, rev('HEAD'), path('windows.txt'), {}));
    expect(text(w.bytes)).toBe('one\r\ntwo\r\nthree\r\n');
  });

  it('missing paths are NotFound, unknown revisions UnknownRevision, trees not files', async () => {
    const s = await make('basic');
    expect(errCode(await s.port.read(s.info, rev('HEAD~2'), path('docs/guide.md'), {}))).toBe(
      'NotFound',
    );
    expect(errCode(await s.port.read(s.info, rev('no-such-rev'), path('README.md'), {}))).toBe(
      'UnknownRevision',
    );
    expect(errCode(await s.port.read(s.info, rev('HEAD'), path('src'), {}))).toBe('NotFound');
    expect(errCode(await s.port.info(s.info, rev('HEAD'), path('nope'), {}))).toBe('NotFound');
  });

  it('lsTree lists one level with repository paths, sizes for blobs', async () => {
    const s = await make('basic');
    const root = unwrapOk(await s.port.lsTree(s.info, rev('HEAD')));
    expect(root.map((e) => [e.type, e.path, e.mode])).toEqual([
      ['blob', 'README.md', '100644'],
      ['tree', 'docs', '040000'],
      ['tree', 'src', '040000'],
    ]);
    expect(root[0]?.size).toBe(12);
    const docs = unwrapOk(await s.port.lsTree(s.info, rev('HEAD'), path('docs')));
    expect(docs.map((e) => [e.type, e.path])).toEqual([['blob', 'docs/guide.md']]);
    expect(errCode(await s.port.lsTree(s.info, rev('HEAD'), path('nope')))).toBe('NotFound');
    expect(errCode(await s.port.lsTree(s.info, rev('HEAD'), path('README.md')))).toBe('NotFound');
    expect(errCode(await s.port.lsTree(s.info, rev('no-such-rev')))).toBe('UnknownRevision');
  });

  it('submodule entries are commits in trees', async () => {
    const s = await make('submodules');
    const vendor = unwrapOk(await s.port.lsTree(s.info, rev('HEAD'), path('vendor')));
    expect(vendor.map((e) => [e.type, e.path, e.mode])).toEqual([
      ['commit', 'vendor/lib', '160000'],
    ]);
    expect(errCode(await s.port.read(s.info, rev('HEAD'), path('vendor/lib'), {}))).toBe(
      'NotFound',
    );
  });

  it('sha256 and bare repositories', async () => {
    const sha = await make('sha256');
    const r = unwrapOk(await sha.port.read(sha.info, rev('HEAD'), path('README.md'), {}));
    expect(r.oid).toHaveLength(64);
    const bare = await make('bare');
    expect(
      text(unwrapOk(await bare.port.read(bare.info, rev('v1.0.0'), path('README.md'), {})).bytes),
    ).toBe('hello world\n');
  });

  it('an aborted signal is Cancelled', async () => {
    const s = await make('basic');
    const signal = abortedSignal();
    expect(errCode(await s.port.read(s.info, rev('HEAD'), path('README.md'), {}, { signal }))).toBe(
      'Cancelled',
    );
    expect(errCode(await s.port.lsTree(s.info, rev('HEAD'), undefined, { signal }))).toBe(
      'Cancelled',
    );
  });
});
