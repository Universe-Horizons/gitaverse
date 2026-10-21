import { describe, expect, it } from 'vitest';

import type { RepositoryInfo } from '@git-averse/domain';
import { ok } from '@git-averse/kernel';
import type { ConfigPort } from '@git-averse/ports';

import { FakeGitConfig, errorCode } from './__fixtures__/harness.js';
import { applyIdentity, globalGitConfigFromPort, restoreIdentity } from './global-git-config.js';

const anchor = { id: 'anchor' } as unknown as RepositoryInfo; // only forwarded to the fake port

describe('applyIdentity', () => {
  it('sets name and email, removes a missing signing key and returns the previous values', async () => {
    const git = new FakeGitConfig({
      'user.name': 'Old',
      'user.email': 'old@example.com',
      'user.signingkey': 'OLDKEY',
    });
    const r = await applyIdentity(git, { name: 'New', email: 'new@example.com' });
    expect(r).toEqual({
      ok: true,
      value: { 'user.name': 'Old', 'user.email': 'old@example.com', 'user.signingkey': 'OLDKEY' },
    });
    expect([...git.values]).toEqual([
      ['user.name', 'New'],
      ['user.email', 'new@example.com'],
    ]);
  });

  it('sets the signing key when given', async () => {
    const git = new FakeGitConfig();
    await applyIdentity(git, { name: 'N', email: 'e@x.org', signingKey: 'ABC123' });
    expect(git.values.get('user.signingkey')).toBe('ABC123');
  });

  it('skips writes for values that are already right', async () => {
    const git = new FakeGitConfig({ 'user.name': 'N', 'user.email': 'e@x.org' });
    await applyIdentity(git, { name: 'N', email: 'e@x.org' });
    expect(git.log).toEqual([]);
  });

  it('refuses an identity without name or email before writing', async () => {
    const git = new FakeGitConfig();
    expect(errorCode(await applyIdentity(git, { name: '', email: 'e@x.org' }))).toBe(
      'InvalidArgument',
    );
    expect(git.log).toEqual([]);
  });

  it('restores the previous config when a write fails part way', async () => {
    const git = new FakeGitConfig({ 'user.name': 'Old', 'user.email': 'old@example.com' });
    git.failOn = { op: 'set', key: 'user.email' };
    const r = await applyIdentity(git, { name: 'New', email: 'new@example.com' });
    expect(errorCode(r)).toBe('Io');
    git.failOn = undefined;
    expect(Object.fromEntries(git.values)).toEqual({
      'user.name': 'Old',
      'user.email': 'old@example.com',
    });
  });

  it('propagates read failures without writing', async () => {
    const git = new FakeGitConfig();
    git.failOn = { op: 'get', key: 'user.email' };
    expect(errorCode(await applyIdentity(git, { name: 'N', email: 'e@x.org' }))).toBe('Io');
    expect(git.log).toEqual([]);
  });
});

describe('restoreIdentity', () => {
  it('puts all three keys back, including unsetting keys that were absent', async () => {
    const git = new FakeGitConfig({
      'user.name': 'X',
      'user.email': 'x@x',
      'user.signingkey': 'K',
    });
    await restoreIdentity(git, { 'user.name': 'A', 'user.email': null, 'user.signingkey': null });
    expect(Object.fromEntries(git.values)).toEqual({ 'user.name': 'A' });
  });

  it('keeps going after a failure and reports the first one', async () => {
    const git = new FakeGitConfig({
      'user.name': 'X',
      'user.email': 'x@x',
      'user.signingkey': 'K',
    });
    git.failOn = { op: 'set', key: 'user.name' };
    const r = await restoreIdentity(git, {
      'user.name': 'A',
      'user.email': 'a@a',
      'user.signingkey': null,
    });
    expect(errorCode(r)).toBe('Io');
    expect(git.values.get('user.email')).toBe('a@a');
    expect(git.values.has('user.signingkey')).toBe(false);
  });
});

describe('globalGitConfigFromPort', () => {
  it('reads the last global value case-insensitively and writes with the global scope', async () => {
    const calls: unknown[][] = [];
    const config: ConfigPort = {
      list: () =>
        Promise.resolve(
          ok([
            { key: 'user.name', value: 'system', scope: 'system', origin: 'file:/etc/gitconfig' },
            { key: 'user.name', value: 'first', scope: 'global', origin: 'file:/h/.gitconfig' },
            { key: 'user.name', value: 'local', scope: 'local', origin: 'file:.git/config' },
            {
              key: 'user.name',
              value: 'second',
              scope: 'global',
              origin: 'file:/h/.config/git/config',
            },
          ]),
        ),
      get: () => Promise.resolve(ok(null)),
      set: (...a) => {
        calls.push(['set', ...a.slice(1)]);
        return Promise.resolve(ok(undefined));
      },
      unset: (...a) => {
        calls.push(['unset', ...a.slice(1)]);
        return Promise.resolve(ok(undefined));
      },
    };
    const git = globalGitConfigFromPort(config, anchor);
    expect(await git.get('User.Name')).toEqual({ ok: true, value: 'second' });
    expect(await git.get('user.email')).toEqual({ ok: true, value: null });
    await git.set('user.name', 'v');
    await git.unset('user.email');
    expect(calls).toEqual([
      ['set', 'user.name', 'v', 'global', undefined],
      ['unset', 'user.email', 'global', undefined],
    ]);
  });
});
