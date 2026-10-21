import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import {
  encodeText,
  unsafeOid,
  unsafeRepoRelativePath,
  unsafeRevspec,
  type Blob,
} from '@git-averse/domain';
import { scenarioBuilder } from '@git-averse/testing';

import { sessionOf } from './__fixtures__/harness.js';
import { BlobService, decorate } from './blob-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0x0d]);

async function open() {
  const b = scenarioBuilder({ path: '/repo' });
  b.commit('a', {
    files: {
      'utf8 é.txt': 'héllo\nwörld\n',
      'crlf.txt': 'a\r\nb\r\n',
      'mixed.txt': 'a\r\nb\n',
      'utf16le.txt': encodeText('hi\nthere\n', 'utf-16le', true),
      'utf16be-nobom.txt': encodeText('hello world, this is UTF-16\n', 'utf-16be', false),
      'latin1.txt': new Uint8Array([0x63, 0x61, 0x66, 0xe9, 0x0a]),
      image: png,
      'empty.txt': '',
    },
  });
  b.commit('b', { files: { 'utf8 é.txt': 'changed\n' } });
  const r = await sessionOf(b.build());
  sessions.push(r.s);
  return { ...r, b };
}

const rev = unsafeRevspec('HEAD');
const p = (x: string) => unsafeRepoRelativePath(x);

describe('BlobService', () => {
  it('decodes UTF-8 (paths with spaces and non-ASCII) and reports EOLs', async () => {
    const { s } = await open();
    const blobs = new BlobService();
    const r = await blobs.read(s, unsafeRevspec('HEAD~1'), p('utf8 é.txt'), { maxBytes: 1 << 20 });
    expect(r.ok && r.value.text).toEqual({
      encoding: 'utf-8',
      eol: 'lf',
      content: 'héllo\nwörld\n',
      lossy: false,
      bom: false,
    });
    const crlf = await blobs.read(s, rev, p('crlf.txt'), { maxBytes: 100 });
    expect(crlf.ok && crlf.value.text?.eol).toBe('crlf');
    expect(crlf.ok && crlf.value.text?.content).toBe('a\r\nb\r\n');
    const mixed = await blobs.read(s, rev, p('mixed.txt'), { maxBytes: 100 });
    expect(mixed.ok && mixed.value.text?.eol).toBe('mixed');
    const empty = await blobs.read(s, rev, p('empty.txt'), { maxBytes: 100 });
    expect(empty.ok && empty.value.text).toMatchObject({ content: '', eol: 'none' });
  });

  it('decodes UTF-16 with and without a BOM and latin1', async () => {
    const { s } = await open();
    const blobs = new BlobService();
    const le = await blobs.read(s, rev, p('utf16le.txt'), { maxBytes: 100 });
    expect(le.ok && le.value.text).toMatchObject({
      encoding: 'utf-16le',
      content: 'hi\nthere\n',
      bom: true,
    });
    const be = await blobs.read(s, rev, p('utf16be-nobom.txt'), { maxBytes: 1000 });
    expect(be.ok && be.value.info.isBinary).toBe(true);
    expect(be.ok && be.value.text).toMatchObject({
      encoding: 'utf-16be',
      content: 'hello world, this is UTF-16\n',
    });
    const latin = await blobs.read(s, rev, p('latin1.txt'), { maxBytes: 100 });
    expect(latin.ok && latin.value.text).toMatchObject({ encoding: 'latin1', content: 'café\n' });
  });

  it('binary content has no text and gets a sniffed MIME type', async () => {
    const { s } = await open();
    const r = await new BlobService().read(s, rev, p('image'), { maxBytes: 100 });
    expect(r.ok && r.value.text).toBeUndefined();
    expect(r.ok && r.value.info.mime).toBe('image/png');
  });

  it('caches by resolved commit, path and byte cap', async () => {
    const { s, model, b } = await open();
    const blobs = new BlobService();
    await blobs.read(s, rev, p('crlf.txt'), { maxBytes: 100 });
    await blobs.read(s, unsafeRevspec(b.oid('b')), p('crlf.txt'), { maxBytes: 100 });
    await blobs.read(s, unsafeRevspec('main'), p('crlf.txt'), { maxBytes: 100 });
    expect(model.callCount('blob.read')).toBe(1);
    await blobs.read(s, rev, p('crlf.txt'), { maxBytes: 3 });
    expect(model.callCount('blob.read')).toBe(2);
    const cut = await blobs.read(s, rev, p('crlf.txt'), { maxBytes: 3 });
    expect(cut.ok && cut.value.truncated).toBe(true);
    expect(cut.ok && cut.value.text?.content).toBe('a\r\n');
  });

  it('rejects bad byte caps and propagates NotFound, UnknownRevision and cancellation', async () => {
    const { s } = await open();
    const blobs = new BlobService();
    for (const maxBytes of [0, -1, 1.5, Number.POSITIVE_INFINITY]) {
      expect(await blobs.read(s, rev, p('crlf.txt'), { maxBytes })).toMatchObject({
        ok: false,
        error: { code: 'InvalidArgument' },
      });
    }
    expect(await blobs.read(s, rev, p('missing'), { maxBytes: 10 })).toMatchObject({
      ok: false,
      error: { code: 'NotFound' },
    });
    expect(
      await blobs.read(s, unsafeRevspec('nope'), p('crlf.txt'), { maxBytes: 10 }),
    ).toMatchObject({
      ok: false,
      error: { code: 'UnknownRevision' },
    });
    const c = new AbortController();
    c.abort();
    expect(
      await blobs.read(s, rev, p('crlf.txt'), { maxBytes: 10 }, { signal: c.signal }),
    ).toMatchObject({
      ok: false,
      error: { code: 'Cancelled' },
    });
  });
});

describe('decorate', () => {
  const blob = (bytes: Uint8Array, info: Blob['info']): Blob => ({
    oid: unsafeOid('a'.repeat(40)),
    size: bytes.length,
    bytes,
    truncated: false,
    info,
  });

  it('keeps an engine MIME type and leaves binary blobs without text', () => {
    const d = decorate(
      blob(new Uint8Array([1, 0, 2]), { isBinary: true, mime: 'application/x-foo', size: 3 }),
      'x',
    );
    expect(d.info.mime).toBe('application/x-foo');
    expect(d.text).toBeUndefined();
  });

  it('control-character noise is binary even when the engine said text', () => {
    const noise = new Uint8Array(64).map((_, i) => (i % 2 === 0 ? 1 : 2));
    expect(decorate(blob(noise, { isBinary: false, size: 64 }), 'n').text).toBeUndefined();
  });

  it('invalid UTF-8 cut in the middle falls back to latin1 or reports lossy', () => {
    const cut = new Uint8Array([0x68, 0xc3]);
    const d = decorate(blob(cut, { isBinary: false, size: 2 }), 'cut.txt');
    expect(d.text?.content.length).toBe(2);
  });
});
