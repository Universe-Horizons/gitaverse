import { afterEach, describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';
import { AppError } from '@git-averse/kernel';

import {
  dec,
  enc,
  errCode,
  fakeRepo,
  unitEngine,
  unwrap,
  type UnitEngine,
} from './__fixtures__/helpers.js';
import { ScriptedPool } from './__fixtures__/scripted-pool.js';

const path = unsafeRepoRelativePath;
const rev = unsafeRevspec;
const O = 'a'.repeat(40);
const TREE = 'b'.repeat(40);
const SUB = 'c'.repeat(40);

describe('BlobCli', () => {
  let u: UnitEngine;
  afterEach(async () => {
    await u.engine.dispose();
  });

  describe('with the real pool over the fake spawner', () => {
    it('reads a small blob through the batch process (no extra process)', async () => {
      u = unitEngine({ inlineMaxBytes: 1024 });
      u.spawner
        .on(['cat-file', '--batch-command'])
        .stdout([`${O} blob 6\n`, `${O} blob 6\nhello\n\n`]);
      const b = unwrap(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('a b/ü.txt'), {}));
      expect(dec(b.bytes)).toBe('hello\n');
      expect(b).toMatchObject({
        oid: O,
        size: 6,
        truncated: false,
        info: { isBinary: false, size: 6 },
      });
      expect(u.args(0)).toEqual(['cat-file', '--batch-command']);
      expect(u.spawner.calls).toHaveLength(1);
      expect(u.spawner.calls[0]?.spec.env['GIT_OPTIONAL_LOCKS']).toBe('0');
    });

    it('streams a blob above inlineMaxBytes with a dedicated cat-file, capped at maxBytes', async () => {
      u = unitEngine({ inlineMaxBytes: 16 });
      const body = 'x'.repeat(100);
      u.spawner.on(['cat-file', '--batch-command']).stdout(`${O} blob 100\n`);
      u.spawner.on(['cat-file', '--end-of-options', 'blob', O]).stdout(body);
      const b = unwrap(
        await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('big.bin'), { maxBytes: 40 }),
      );
      expect(b.bytes).toHaveLength(40);
      expect(b).toMatchObject({ size: 100, truncated: true });
      expect(u.args(1)).toEqual(['cat-file', '--end-of-options', 'blob', O]);
    });

    it('small blobs are cut at maxBytes too', async () => {
      u = unitEngine({ inlineMaxBytes: 1024 });
      u.spawner
        .on(['cat-file', '--batch-command'])
        .stdout([`${O} blob 6\n`, `${O} blob 6\nhello\n\n`]);
      const b = unwrap(
        await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('a'), { maxBytes: 2 }),
      );
      expect(dec(b.bytes)).toBe('he');
      expect(b.truncated).toBe(true);
    });
  });

  describe('with a scripted pool', () => {
    it('binary sniffing, MIME and info()', async () => {
      const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 1]);
      const pool = new ScriptedPool().add({ oid: O, type: 'blob', body: png }, 'HEAD:img.png');
      u = unitEngine({ pool });
      const b = unwrap(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('img.png'), {}));
      expect(b.info).toEqual({ isBinary: true, mime: 'image/png', size: 11 });
      expect(unwrap(await u.engine.blob.info(fakeRepo(), rev('HEAD'), path('img.png')))).toEqual(
        b.info,
      );
      expect(pool.requests.at(-1)).toBe('read HEAD:img.png 8192');
    });

    it('a missing path is NotFound when the revision exists, else UnknownRevision', async () => {
      const pool = new ScriptedPool().add({ oid: TREE, type: 'tree' }, 'HEAD');
      u = unitEngine({ pool });
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('nope'), {}))).toBe(
        'NotFound',
      );
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('nope'), path('a'), {}))).toBe(
        'UnknownRevision',
      );
      pool.ambiguous.add('abc');
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('abc'), path('a'), {}))).toBe(
        'UnknownRevision',
      );
    });

    it('trees and submodules are not files', async () => {
      const pool = new ScriptedPool()
        .add({ oid: TREE, type: 'tree' }, 'HEAD:src')
        .add({ oid: SUB, type: 'commit' }, 'HEAD:vendor/lib');
      u = unitEngine({ pool });
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('src'), {}))).toBe(
        'NotFound',
      );
      expect(errCode(await u.engine.blob.info(fakeRepo(), rev('HEAD'), path('vendor/lib')))).toBe(
        'NotFound',
      );
    });

    it('pool errors other than a missing object propagate; aborts are Cancelled', async () => {
      const pool = new ScriptedPool();
      pool.failures.push(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'pipe' } }));
      u = unitEngine({ pool });
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('a'), {}))).toBe('Io');
      pool.failures.push(
        AppError.create({ code: 'NotFound', message: { key: 'k', fallback: 'x' } }),
      );
      pool.failures.push(AppError.cancelled());
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('a'), {}))).toBe(
        'Cancelled',
      );
      const ac = new AbortController();
      ac.abort();
      expect(
        errCode(
          await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('a'), {}, { signal: ac.signal }),
        ),
      ).toBe('Cancelled');
      expect(
        errCode(
          await u.engine.blob.lsTree(fakeRepo(), rev('HEAD'), undefined, { signal: ac.signal }),
        ),
      ).toBe('Cancelled');
    });

    it('invalid arguments are refused', async () => {
      const pool = new ScriptedPool();
      u = unitEngine({ pool });
      expect(
        errCode(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('a'), { maxBytes: -1 })),
      ).toBe('InvalidArgument');
      expect(errCode(await u.engine.blob.read(fakeRepo(), '-x' as never, path('a'), {}))).toBe(
        'InvalidArgument',
      );
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('HEAD'), '' as never, {}))).toBe(
        'InvalidArgument',
      );
      expect(errCode(await u.engine.blob.read(fakeRepo(), 'HEAD\n' as never, path('a'), {}))).toBe(
        'InvalidArgument',
      );
      expect(pool.requests).toEqual([]);
    });

    it('a path with a line break is resolved by rev-parse, then read by id', async () => {
      const pool = new ScriptedPool()
        .add({ oid: O, type: 'blob', body: enc('lf\n') })
        .add({ oid: TREE, type: 'tree' }, 'HEAD');
      u = unitEngine({ pool });
      u.spawner.on(['rev-parse']).stdout(`${O}\n`);
      const b = unwrap(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('a\nb'), {}));
      expect(dec(b.bytes)).toBe('lf\n');
      expect(u.args(0)).toEqual(['rev-parse', '--verify', '-q', '--end-of-options', 'HEAD:a\nb']);
      expect(pool.requests).toEqual([`read ${O} undefined`]);
      u.spawner.on(['rev-parse']).exit(1);
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('HEAD'), path('x\ny'), {}))).toBe(
        'NotFound',
      );
      u.spawner.on(['rev-parse']).exit(1);
      expect(errCode(await u.engine.blob.read(fakeRepo(), rev('gone'), path('x\ny'), {}))).toBe(
        'UnknownRevision',
      );
    });

    it('lsTree: the root tree or a subtree by id, with repository-relative paths', async () => {
      const pool = new ScriptedPool()
        .add({ oid: TREE, type: 'tree' }, 'HEAD', 'HEAD^{tree}', 'HEAD:docs')
        .add({ oid: O, type: 'blob' }, 'HEAD:README.md');
      u = unitEngine({ pool });
      u.spawner
        .on(['ls-tree'])
        .stdout(
          `100644 blob ${O}      12\tREADME.md\x00040000 tree ${TREE}       -\tdocs\x00160000 commit ${SUB}       -\tlib\x00`,
        )
        .times(2);
      const root = unwrap(await u.engine.blob.lsTree(fakeRepo(), rev('HEAD')));
      expect(root.map((e) => [e.type, e.path, e.size])).toEqual([
        ['blob', 'README.md', 12],
        ['tree', 'docs', undefined],
        ['commit', 'lib', undefined],
      ]);
      expect(u.args(0)).toEqual(['ls-tree', '-z', '--long', '--end-of-options', TREE]);
      const docs = unwrap(await u.engine.blob.lsTree(fakeRepo(), rev('HEAD'), path('docs')));
      expect(docs.map((e) => e.path)).toEqual(['docs/README.md', 'docs/docs', 'docs/lib']);
      expect(errCode(await u.engine.blob.lsTree(fakeRepo(), rev('HEAD'), path('README.md')))).toBe(
        'NotFound',
      );
      expect(errCode(await u.engine.blob.lsTree(fakeRepo(), rev('gone')))).toBe('UnknownRevision');
      expect(errCode(await u.engine.blob.lsTree(fakeRepo(), rev('HEAD'), path('nope')))).toBe(
        'NotFound',
      );
    });

    it('lsTree propagates git and parse failures', async () => {
      const pool = new ScriptedPool().add({ oid: TREE, type: 'tree' }, 'HEAD^{tree}');
      u = unitEngine({ pool });
      u.spawner.on(['ls-tree']).stderr('fatal: not a tree object\n').exit(128);
      expect(errCode(await u.engine.blob.lsTree(fakeRepo(), rev('HEAD')))).toBe('GitFailed');
      u.spawner.on(['ls-tree']).stdout('garbage');
      expect(errCode(await u.engine.blob.lsTree(fakeRepo(), rev('HEAD')))).toBe('ParseError');
      pool.failures.push(AppError.create({ code: 'Io', message: { key: 'k', fallback: 'x' } }));
      expect(errCode(await u.engine.blob.lsTree(fakeRepo(), rev('HEAD')))).toBe('Io');
    });
  });
});
