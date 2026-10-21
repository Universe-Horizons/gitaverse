import { Buffer } from 'node:buffer';
import { createHash } from 'node:crypto';

import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';
import { z } from 'zod';

import { ok } from '@git-averse/kernel';
import { InMemoryDocumentStore } from '@git-averse/testing';

import { maxWriteAttempts, updateDocument, loadDocument } from './internal/documents.js';
import { sha256 } from './internal/sha256.js';
import {
  abortedResult,
  base64url,
  formDecode,
  formEncode,
  hasControlChar,
  hostName,
  normalizeHost,
  sameText,
} from './internal/support.js';

describe('base64url', () => {
  it('matches Node for every length (no padding, url alphabet)', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 100 }), (bytes) => {
        expect(base64url(bytes)).toBe(Buffer.from(bytes).toString('base64url'));
      }),
    );
  });
});

describe('sha256', () => {
  it('matches node:crypto', () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 300 }), (bytes) => {
        expect(Buffer.from(sha256(bytes)).toString('hex')).toBe(
          createHash('sha256').update(bytes).digest('hex'),
        );
      }),
    );
  });
});

describe('form encoding', () => {
  it('round-trips arbitrary fields', () => {
    fc.assert(
      fc.property(
        fc.dictionary(fc.string({ minLength: 1, maxLength: 10 }), fc.string({ maxLength: 20 })),
        (fields) => {
          const decoded = formDecode(formEncode(fields));
          expect(decoded).toEqual(Object.fromEntries(Object.entries(fields)));
        },
      ),
    );
  });

  it('decodes + as space, keeps the first duplicate, tolerates bad escapes and empty parts', () => {
    expect(formDecode('a=b+c&a=2&&d&e=%ZZ&f=%41')).toEqual({ a: 'b c', d: '', e: '%ZZ', f: 'A' });
  });
});

describe('hosts and text', () => {
  it('normalizeHost lower-cases, drops trailing dots and default ports', () => {
    expect(normalizeHost(' GitHub.com. ')).toBe('github.com');
    expect(normalizeHost('h.example.:8443')).toBe('h.example:8443');
    expect(normalizeHost('h:443')).toBe('h');
    expect(normalizeHost('h:80')).toBe('h');
    expect(normalizeHost('h:22')).toBe('h');
    expect(normalizeHost('h:7999')).toBe('h:7999');
  });

  it('hostName strips the port, also for IPv6', () => {
    expect(hostName('a:1')).toBe('a');
    expect(hostName('a')).toBe('a');
    expect(hostName('[::1]:8')).toBe('[::1]');
    expect(hostName('[::1')).toBe('[::1');
  });

  it('control characters and case-insensitive equality', () => {
    expect(hasControlChar('a\u0000')).toBe(true);
    expect(hasControlChar('a\u007f')).toBe(true);
    expect(hasControlChar('a b')).toBe(false);
    expect(sameText('Ann', 'aNN')).toBe(true);
  });

  it('abortedResult reports Cancelled or the timeout reason', () => {
    expect(abortedResult(undefined)).toBeUndefined();
    const ac = new AbortController();
    expect(abortedResult(ac.signal)).toBeUndefined();
    ac.abort();
    expect(abortedResult(ac.signal)?.ok).toBe(false);
  });
});

describe('documents', () => {
  const schema = z.object({ n: z.number() });
  it('retries on Stale and gives up after the limit', async () => {
    const store = new InMemoryDocumentStore();
    store.failNext('write', 'Stale');
    let calls = 0;
    const r = await updateDocument(
      store,
      'd',
      schema,
      () => ({ n: 0 }),
      (d) => {
        calls++;
        return ok({ next: { n: d.n + 1 }, result: d.n + 1 });
      },
    );
    expect(r).toEqual({ ok: true, value: 1 });
    expect(calls).toBe(2);
    for (let i = 0; i < maxWriteAttempts; i++) store.failNext('write', 'Stale');
    const gave = await updateDocument(
      store,
      'd',
      schema,
      () => ({ n: 0 }),
      (d) => ok({ next: { n: d.n + 1 }, result: 0 }),
    );
    expect(gave.ok ? 'ok' : gave.error.code).toBe('Stale');
  });

  it('other write errors and read errors pass through; invalid data is ParseError', async () => {
    const store = new InMemoryDocumentStore();
    store.failNext('write', 'Io');
    const w = await updateDocument(
      store,
      'd',
      schema,
      () => ({ n: 0 }),
      () => ok({ next: { n: 1 }, result: 0 }),
    );
    expect(w.ok ? 'ok' : w.error.code).toBe('Io');
    store.failNext('read', 'Io');
    const r = await loadDocument(store, 'd', schema, () => ({ n: 0 }));
    expect(r.ok ? 'ok' : r.error.code).toBe('Io');
    store.simulateExternalChange('d', { n: 'x' });
    const bad = await loadDocument(store, 'd', schema, () => ({ n: 0 }));
    expect(bad.ok ? 'ok' : bad.error.code).toBe('ParseError');
  });
});
