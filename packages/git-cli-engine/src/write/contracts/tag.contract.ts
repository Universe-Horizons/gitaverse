/** Contract of {@link TagPort} (ADR-0003 layer C). */
import { expect, it } from 'vitest';

import type { TagPort } from '@git-averse/ports';
import { defineContract } from '@git-averse/testing';

import {
  expectErr,
  git,
  ref,
  refValue,
  rev,
  unwrap,
  type WriteSubject,
} from '../__fixtures__/contract-support.js';

export const tagContract = defineContract<TagPort, WriteSubject<TagPort>>('TagPort', (make) => {
  it('creates a lightweight tag at HEAD or a target', async () => {
    const { port, info, repo } = await make('basic');
    const t = unwrap(await port.create(info, { name: ref('refs/tags/v1') }));
    expect(t).toMatchObject({ name: 'refs/tags/v1', oid: repo.oid('c'), objectType: 'commit' });
    const t2 = unwrap(
      await port.create(info, { name: ref('refs/tags/v0'), target: rev(repo.oid('a')) }),
    );
    expect(t2.oid).toBe(repo.oid('a'));
  });

  it('creates an annotated tag keeping the message as given', async () => {
    const { port, info, repo } = await make('basic');
    const message = 'Release ünïcødé\n\n#1 is not a comment\n';
    const t = unwrap(await port.create(info, { name: ref('refs/tags/v2'), message, sign: false }));
    expect(t.objectType).toBe('tag');
    expect(t.peeled).toBe(repo.oid('c'));
    expect(t.annotation?.subject).toBe('Release ünïcødé');
    expect(await git(repo, ['tag', '-l', '--format=%(contents)', 'v2'])).toBe(message.trimEnd());
  });

  it('refuses an existing tag unless force (moving it)', async () => {
    const { port, info, repo } = await make('basic');
    unwrap(await port.create(info, { name: ref('refs/tags/v1') }));
    expectErr(
      await port.create(info, { name: ref('refs/tags/v1'), target: rev(repo.oid('a')) }),
      'PreconditionFailed',
    );
    const moved = unwrap(
      await port.create(info, {
        name: ref('refs/tags/v1'),
        target: rev(repo.oid('a')),
        force: true,
      }),
    );
    expect(moved.oid).toBe(repo.oid('a'));
  });

  it('deletes a tag; NotFound for a missing one; InvalidArgument outside refs/tags/', async () => {
    const { port, info, repo } = await make('basic');
    unwrap(await port.create(info, { name: ref('refs/tags/gone'), message: 'x' }));
    unwrap(await port.delete(info, ref('refs/tags/gone')));
    expect(await refValue(repo, 'refs/tags/gone')).toBeNull();
    expectErr(await port.delete(info, ref('refs/tags/gone')), 'NotFound');
    expectErr(await port.delete(info, ref('refs/heads/main')), 'InvalidArgument');
    expectErr(await port.create(info, { name: ref('refs/heads/x') }), 'InvalidArgument');
  });

  it('works in a bare repository', async () => {
    const { port, info, repo } = await make('bare');
    const t = unwrap(
      await port.create(info, { name: ref('refs/tags/bare-tag'), target: rev('feature') }),
    );
    expect(t.oid).toBe(await git(repo, ['rev-parse', 'feature']));
  });
});
