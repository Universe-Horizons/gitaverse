/** Contract of `RepositoryDiscoveryPort` (discover, head, operationState). */
import { expect, it } from 'vitest';

import type { RepositoryDiscoveryPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  abortedSignal,
  allScenarios,
  errCode,
  unwrapOk,
  type ReadSubject,
} from './__fixtures__/support.js';

const join = (dir: string, name: string): string =>
  `${dir.replace(/[\\/]+$/, '')}${dir.includes('\\') ? '\\' : '/'}${name}`;

export const discoveryContract = defineContract<
  RepositoryDiscoveryPort,
  ReadSubject<RepositoryDiscoveryPort>
>('RepositoryDiscoveryPort', (make) => {
  it.each(allScenarios)('discovers %s from its root with the reported facts', async (scenario) => {
    const { port, info } = await make(scenario);
    const again = unwrapOk(await port.discover(info.worktree ?? info.gitDir));
    expect(again).toEqual(info);
    expect(again.isBare).toBe(scenario === 'bare');
    expect(again.worktree === null).toBe(scenario === 'bare');
    expect(again.objectFormat).toBe(scenario === 'sha256' ? 'sha256' : 'sha1');
    expect(again.isShallow).toBe(scenario === 'shallow');
    const head = unwrapOk(await port.head(info));
    if (scenario === 'empty') expect(head).toEqual({ kind: 'unborn', ref: 'refs/heads/main' });
    else if (scenario === 'detached') expect(head.kind).toBe('detached');
    else expect(head.kind).toBe('branch');
  });

  it('reports HEAD on a branch with its commit', async () => {
    const s = await make('basic');
    expect(unwrapOk(await s.port.head(s.info))).toEqual({
      kind: 'branch',
      ref: 'refs/heads/main',
      oid: s.oid('c'),
    });
  });

  it('reports a detached HEAD with its commit and no ref', async () => {
    const s = await make('detached');
    expect(unwrapOk(await s.port.head(s.info))).toEqual({ kind: 'detached', oid: s.oid('b') });
  });

  it('reports the checked-out orphan branch', async () => {
    const s = await make('orphan');
    expect(unwrapOk(await s.port.head(s.info))).toEqual({
      kind: 'branch',
      ref: 'refs/heads/orphan-branch',
      oid: s.oid('o1'),
    });
  });

  it('discovers the same repository from a subdirectory and from a file', async () => {
    const { port, info } = await make('basic');
    const root = info.worktree ?? info.gitDir;
    expect(unwrapOk(await port.discover(join(root, 'src')))).toEqual(info);
    expect(unwrapOk(await port.discover(join(root, 'README.md')))).toEqual(info);
  });

  it('discovers a repository whose paths contain spaces and non-ASCII characters', async () => {
    const { port, info } = await make('unicode-paths');
    const root = info.worktree ?? info.gitDir;
    expect(unwrapOk(await port.discover(join(root, 'with space')))).toEqual(info);
    expect(unwrapOk(await port.discover(join(root, '日本語')))).toEqual(info);
  });

  it('a missing path is NotFound; a relative path is InvalidArgument', async () => {
    const { port, info } = await make('basic');
    const root = info.worktree ?? info.gitDir;
    expect(errCode(await port.discover(join(root, 'no-such-dir')))).toBe('NotFound');
    expect(errCode(await port.discover('relative/path'))).toBe('InvalidArgument');
    expect(errCode(await port.discover(''))).toBe('InvalidArgument');
  });

  it('operation state: none normally, a merge with its head during a conflict', async () => {
    const basic = await make('basic');
    expect(unwrapOk(await basic.port.operationState(basic.info))).toEqual({ kind: 'none' });
    const conflict = await make('conflict');
    expect(unwrapOk(await conflict.port.operationState(conflict.info))).toEqual({
      kind: 'merge',
      heads: [conflict.oid('conflict-theirs')],
    });
  });

  it('an aborted signal is Cancelled', async () => {
    const { port, info } = await make('basic');
    const signal = abortedSignal();
    expect(errCode(await port.discover(info.worktree ?? info.gitDir, { signal }))).toBe(
      'Cancelled',
    );
    expect(errCode(await port.head(info, { signal }))).toBe('Cancelled');
    expect(errCode(await port.operationState(info, { signal }))).toBe('Cancelled');
  });
});
