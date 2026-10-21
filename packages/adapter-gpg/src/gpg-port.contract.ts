/**
 * GpgPort contract suite (ADR-0003 layer C): behaviour every implementation must show, bound to
 * the real gpg (integration) and to a scripted process spawner (unit).
 */
import { describe, expect, it, onTestFinished } from 'vitest';

import { AppError, type Result } from '@git-averse/kernel';
import type { GpgKey, GpgPort } from '@git-averse/ports';

/** What a binding provides for one test. */
export interface GpgContractSubject {
  readonly port: GpgPort;
  /** gpg is really usable, so generated keys must be listable. */
  readonly available: boolean;
  dispose?(): Promise<void>;
}

const abortedSignal = (): AbortSignal => {
  const ac = new AbortController();
  ac.abort();
  return ac.signal;
};

function codeOf<T>(r: Result<T>): string {
  return r.ok ? 'ok' : r.error.code;
}

function expectWellFormed(key: GpgKey): void {
  expect(key.keyId).toMatch(/^[0-9A-F]{16}$/);
  expect(key.fingerprint).toMatch(/^[0-9A-F]{40,64}$/);
  expect(key.fingerprint.endsWith(key.keyId)).toBe(true);
  expect(Number.isInteger(key.created)).toBe(true);
  expect(key.algorithm).not.toBe('');
  expect(['valid', 'expired', 'revoked', 'invalid', 'unknown']).toContain(key.validity);
  if (key.expires !== undefined) expect(key.expires).toBeGreaterThan(key.created);
}

/** Registers the contract; `make` builds a fresh subject (and keyring) per test. */
export function gpgPortContract(label: string, make: () => Promise<GpgContractSubject>): void {
  describe(`GpgPort contract [${label}]`, () => {
    const subject = async (): Promise<GpgContractSubject> => {
      const s = await make();
      if (s.dispose !== undefined) {
        onTestFinished(async () => {
          await s.dispose?.();
        });
      }
      return s;
    };

    it('version is a string or null, never an error, and stable across calls', async () => {
      const { port, available } = await subject();
      const a = await port.version();
      const b = await port.version();
      expect(a.ok).toBe(true);
      expect(b).toEqual(a);
      if (a.ok) expect(a.value !== null).toBe(available);
    });

    it('listSecretKeys returns well-formed keys, or NotFound when gpg is missing', async () => {
      const { port, available } = await subject();
      const r = await port.listSecretKeys();
      if (!available) {
        expect(codeOf(r)).toBe('NotFound');
        return;
      }
      expect(r.ok).toBe(true);
      if (r.ok) for (const k of r.value) expectWellFormed(k);
    });

    it('a generated key is returned and then listed', async () => {
      const { port, available } = await subject();
      if (!available) return;
      const made = await port.generateKey({ name: 'Contract User', email: 'contract@example.org' });
      expect(made.ok).toBe(true);
      if (!made.ok) return;
      expectWellFormed(made.value);
      expect(made.value.userIds).toEqual(['Contract User <contract@example.org>']);
      expect(made.value.canSign).toBe(true);
      expect(made.value.validity).not.toBe('revoked');
      const listed = await port.listSecretKeys();
      expect(listed.ok && listed.value.map((k) => k.fingerprint)).toContain(made.value.fingerprint);
    });

    it('rejects an unusable key spec with InvalidArgument', async () => {
      const { port } = await subject();
      expect(codeOf(await port.generateKey({ name: '', email: 'a@b.org' }))).toBe(
        'InvalidArgument',
      );
      expect(
        codeOf(await port.generateKey({ name: 'A', email: 'a@b.org', expiresInDays: -3 })),
      ).toBe('InvalidArgument');
    });

    it('reports Cancelled for an already aborted signal on every operation', async () => {
      const { port } = await subject();
      const o = { signal: abortedSignal() };
      expect(codeOf(await port.listSecretKeys(o))).toBe('Cancelled');
      expect(codeOf(await port.version(o))).toBe('Cancelled');
      expect(codeOf(await port.generateKey({ name: 'A', email: 'a@b.org' }, o))).toBe('Cancelled');
    });

    it('never rejects with an exception and returns AppError-shaped failures', async () => {
      const { port } = await subject();
      const r = await port.generateKey({ name: '', email: '' });
      expect(!r.ok && AppError.is(r.error)).toBe(true);
    });
  });
}
