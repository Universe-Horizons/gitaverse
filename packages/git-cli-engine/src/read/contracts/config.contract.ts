/** Contract of `ConfigPort` (list with scope and origin, get, scoped set/unset). */
import { expect, it } from 'vitest';

import type { ConfigPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  errCode,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

export const configContract = defineContract<ConfigPort, ReadSubject<ConfigPort>>(
  'ConfigPort',
  (make) => {
    it.each(allScenarios)('%s: core.bare reflects the repository kind', async (scenario) => {
      const { port, info } = await make(scenario);
      const bare = scenario === 'bare' ? 'true' : 'false';
      expect(unwrapOk(await port.get(info, 'core.bare'))).toBe(bare);
      const local = unwrapOk(await port.list(info)).filter((e) => e.scope === 'local');
      expect(local.find((e) => e.key === 'core.bare')?.value).toBe(bare);
      expect(local.every((e) => e.origin.startsWith('file:'))).toBe(true);
    });

    it('lists local and global entries with scope and origin', async () => {
      const s = await make('basic');
      const entries = unwrapOk(await s.port.list(s.info));
      const name = entries.find((e) => e.key === 'user.name');
      expect(name).toMatchObject({ value: 'Fixture User', scope: 'global' });
      expect(name?.origin).toMatch(/^file:/);
      expect(entries.some((e) => e.scope === 'local' && e.key === 'core.bare')).toBe(true);
      expect(entries.every((e) => e.scope !== 'command')).toBe(true);
      const outside = unwrapOk(await s.port.list(null));
      expect(outside.some((e) => e.key === 'user.name')).toBe(true);
      expect(outside.every((e) => e.scope === 'global' || e.scope === 'system')).toBe(true);
    });

    it('get returns the effective value or null', async () => {
      const s = await make('basic');
      expect(unwrapOk(await s.port.get(s.info, 'user.email'))).toBe('fixture@example.com');
      expect(unwrapOk(await s.port.get(s.info, 'core.bare'))).toBe('false');
      expect(unwrapOk(await s.port.get(s.info, 'no.such.key'))).toBeNull();
      const bare = await make('bare');
      expect(unwrapOk(await bare.port.get(bare.info, 'core.bare'))).toBe('true');
    });

    it('set, read back, unset (idempotent); values may start with "-" or hold spaces', async () => {
      const s = await make('basic');
      const key = 'gitaverse-contract.value';
      unwrapOk(await s.port.set(s.info, key, '-x with spaces', 'local'));
      expect(unwrapOk(await s.port.get(s.info, key))).toBe('-x with spaces');
      const listed = unwrapOk(await s.port.list(s.info)).filter((e) => e.key === key);
      expect(listed.map((e) => [e.scope, e.value])).toEqual([['local', '-x with spaces']]);
      unwrapOk(await s.port.set(s.info, 'gitaverse-contract.sub section.name', 'v', 'local'));
      expect(unwrapOk(await s.port.get(s.info, 'gitaverse-contract.sub section.name'))).toBe('v');
      unwrapOk(await s.port.unset(s.info, 'gitaverse-contract.sub section.name', 'local'));
      unwrapOk(await s.port.unset(s.info, key, 'local'));
      unwrapOk(await s.port.unset(s.info, key, 'local'));
      expect(unwrapOk(await s.port.get(s.info, key))).toBeNull();
    });

    it('invalid keys and credential keys are InvalidArgument', async () => {
      const s = await make('basic');
      for (const key of ['', 'nosection', '-c.x', 'a.b\nc', 'section.', '.name', 'a.1name']) {
        expect(errCode(await s.port.get(s.info, key))).toBe('InvalidArgument');
        expect(errCode(await s.port.set(s.info, key, 'v', 'local'))).toBe('InvalidArgument');
      }
      expect(errCode(await s.port.set(s.info, 'remote.origin.password', 'p', 'local'))).toBe(
        'InvalidArgument',
      );
    });

    it('an aborted signal is Cancelled', async () => {
      const s = await make('basic');
      const signal = abortedSignal();
      expect(errCode(await s.port.list(s.info, { signal }))).toBe('Cancelled');
      expect(errCode(await s.port.get(s.info, 'user.name', { signal }))).toBe('Cancelled');
      expect(errCode(await s.port.set(s.info, 'a.b', 'c', 'local', { signal }))).toBe('Cancelled');
    });
  },
);
