import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import {
  FakeAskpass,
  RemoteWorld,
  codeOf,
  servicesOf,
  value,
  worldHarness,
  type WorldHarness,
} from './__fixtures__/world.js';
import type { RemoteServices } from './remote-services.js';

let h: WorldHarness;
let s: RemoteServices;

beforeEach(async () => {
  h = await worldHarness(new RemoteWorld());
  s = servicesOf(h);
});
afterEach(async () => {
  s.dispose();
  await h.dispose();
});

describe('RemoteService.add', () => {
  it('adds a remote as an undoable command and redoes it', async () => {
    const r = value(
      await s.remotes.add(h.session, { name: 'upstream', url: 'https://example.test/u.git' }),
    );
    expect(r.value).toMatchObject({ name: 'upstream', fetchUrl: 'https://example.test/u.git' });
    expect(r.journalEntryId).toBeDefined();
    expect(h.world.remotes.has('upstream')).toBe(true);
    value(await h.undo());
    expect(h.world.remotes.has('upstream')).toBe(false);
    value(await h.redo());
    expect(h.world.remotes.get('upstream')?.url).toBe('https://example.test/u.git');
  });

  it('records --no-tags', async () => {
    value(
      await s.remotes.add(h.session, {
        name: 'u',
        url: 'https://example.test/u.git',
        noTags: true,
      }),
    );
    expect(h.world.getConfig('remote.u.tagopt')).toBe('--no-tags');
  });

  it('refuses an existing name (PreconditionFailed, alreadyExists) before running', async () => {
    const r = await s.remotes.add(h.session, { name: 'origin', url: 'https://example.test/x.git' });
    expect(codeOf(r)).toBe('PreconditionFailed');
    expect(!r.ok && r.error.details['reason']).toBe('alreadyExists');
    expect(h.world.calls.filter((c) => c.method === 'add')).toHaveLength(0);
  });

  it.each(['', '-x', 'a/b', 'a b', '.', '..', 'a..b', 'x\u0000', 'tab\tname', 'a'.repeat(256)])(
    'refuses the remote name %j (InvalidArgument)',
    async (name) => {
      expect(
        codeOf(await s.remotes.add(h.session, { name, url: 'https://example.test/x.git' })),
      ).toBe('InvalidArgument');
    },
  );

  it.each(['', '-upload-pack=evil', 'https://x.test/\nrepo'])('refuses the URL %j', async (url) => {
    expect(codeOf(await s.remotes.add(h.session, { name: 'x', url }))).toBe('InvalidArgument');
  });

  it('accepts unicode remote names', async () => {
    value(await s.remotes.add(h.session, { name: 'café', url: 'https://example.test/c.git' }));
    expect(h.world.remotes.has('café')).toBe(true);
  });

  it('undo accepts a remote already removed, refuses one whose URL changed', async () => {
    value(await s.remotes.add(h.session, { name: 'u', url: 'https://example.test/u.git' }));
    h.world.remotes.delete('u');
    value(await h.undo());
    value(await h.redo());
    h.world.remotes.get('u')!.url = 'https://example.test/other.git';
    expect(codeOf(await h.undo())).toBe('UndoConflict');
  });

  it('redo accepts an identical remote and refuses a different one', async () => {
    value(await s.remotes.add(h.session, { name: 'u', url: 'https://example.test/u.git' }));
    value(await h.undo());
    h.world.addRemote('u', 'https://example.test/u.git');
    value(await h.redo());
    value(await h.undo());
    h.world.addRemote('u', 'https://example.test/other.git');
    expect(codeOf(await h.redo())).toBe('UndoConflict');
  });

  it('reports port failures', async () => {
    h.world.failNext('add', 'Io');
    expect(
      codeOf(await s.remotes.add(h.session, { name: 'u', url: 'https://example.test/u.git' })),
    ).toBe('Io');
    h.world.failNext('list', 'Io');
    expect(
      codeOf(await s.remotes.add(h.session, { name: 'u', url: 'https://example.test/u.git' })),
    ).toBe('Io');
  });
});

describe('RemoteService.remove', () => {
  it('removes the remote with its tracking refs; undo restores refs, URLs, refspec and upstreams', async () => {
    const base = h.world.tracked();
    h.world.local.refs.set('refs/remotes/origin/feature', base);
    h.world.remotes.get('origin')!.pushUrls.push('https://example.test/push.git');
    h.world.remotes.get('origin')!.fetch = ['+refs/heads/main:refs/remotes/origin/main'];
    h.world.setConfig('remote.origin.tagopt', '--no-tags');
    const r = value(await s.remotes.remove(h.session, 'origin'));
    expect(r.value.refs.map((x) => x.ref).sort()).toEqual([
      'refs/remotes/origin/feature',
      'refs/remotes/origin/main',
    ]);
    expect(r.value.upstreams).toEqual([
      { branch: 'refs/heads/main', upstream: 'refs/remotes/origin/main' },
    ]);
    expect(r.value.noTags).toBe(true);
    expect(h.world.remotes.has('origin')).toBe(false);
    expect(h.world.local.refs.has('refs/remotes/origin/main')).toBe(false);
    expect(h.world.upstreams.size).toBe(0);

    value(await h.undo());
    expect(h.world.remotes.get('origin')?.url).toBe('https://example.test/origin.git');
    expect(h.world.remotes.get('origin')?.pushUrls).toEqual(['https://example.test/push.git']);
    expect(h.world.getConfig('remote.origin.fetch')).toBe(
      '+refs/heads/main:refs/remotes/origin/main',
    );
    expect(h.world.getConfig('remote.origin.tagopt')).toBe('--no-tags');
    expect(h.world.local.refs.get('refs/remotes/origin/main')).toBe(base);
    expect(h.world.local.refs.get('refs/remotes/origin/feature')).toBe(base);
    expect(h.world.upstreams.get('refs/heads/main')).toEqual({
      remote: 'origin',
      merge: 'refs/heads/main',
    });

    value(await h.redo());
    expect(h.world.remotes.has('origin')).toBe(false);
  });

  it('undo restores the configured push URL, never its redacted display form', async () => {
    h.world.remotes.get('origin')!.pushUrls.push('https://example.test/[REDACTED]/push.git');
    h.world.setConfig('remote.origin.pushurl', 'https://example.test/team/push.git');
    const r = value(await s.remotes.remove(h.session, 'origin'));
    expect(r.value.pushUrl).toBe('https://example.test/team/push.git');
    value(await h.undo());
    expect(h.world.remotes.get('origin')?.pushUrls).toEqual(['https://example.test/team/push.git']);
  });

  it('undo never writes a redacted push URL back', async () => {
    h.world.remotes.get('origin')!.pushUrls.push('https://example.test/[REDACTED]/push.git');
    value(await s.remotes.remove(h.session, 'origin'));
    value(await h.undo());
    expect(h.world.remotes.get('origin')?.pushUrls).toEqual([]);
  });

  it('refuses an unknown remote (NotFound)', async () => {
    expect(codeOf(await s.remotes.remove(h.session, 'nope'))).toBe('NotFound');
  });

  it('never journals a URL with credentials; undo then refuses', async () => {
    h.world.remotes.get('origin')!.url = 'https://user:fake-secret@example.test/o.git';
    h.world.setConfig('remote.origin.url', 'https://user:fake-secret@example.test/o.git');
    const r = value(await s.remotes.remove(h.session, 'origin'));
    expect(r.value.url).toBeNull();
    const entries = await h.journal.load(h.session);
    expect(JSON.stringify(entries)).not.toContain('fake-secret');
    const u = await h.undo();
    expect(codeOf(u)).toBe('PreconditionFailed');
    expect(h.world.remotes.has('origin')).toBe(false);
  });

  it('skips upstreams of branches deleted since, and accepts an already restored remote', async () => {
    h.world.tracked();
    value(await s.remotes.remove(h.session, 'origin'));
    h.world.local.refs.delete('refs/heads/main');
    value(await h.undo());
    expect(h.world.upstreams.size).toBe(0);
    value(await h.redo());
    h.world.addRemote('origin');
    value(await h.undo());
  });

  it('undo refuses a remote of the same name that points elsewhere', async () => {
    value(await s.remotes.remove(h.session, 'origin'));
    h.world.addRemote('origin', 'https://example.test/elsewhere.git');
    expect(codeOf(await h.undo())).toBe('UndoConflict');
  });

  it('a failure while restoring removes the half-restored remote again', async () => {
    h.world.tracked();
    h.world.remotes.get('origin')!.pushUrls.push('https://example.test/push.git');
    value(await s.remotes.remove(h.session, 'origin'));
    h.world.failNext('setUrl', 'Io');
    expect(codeOf(await h.undo())).toBe('Io');
    expect(h.world.remotes.has('origin')).toBe(false);
    expect(h.world.local.refs.has('refs/remotes/origin/main')).toBe(false);
    value(await h.undo());
    expect(h.world.remotes.has('origin')).toBe(true);
  });

  it('restore failures of config, refs and upstreams are reported and rolled back', async () => {
    h.world.tracked();
    h.world.remotes.get('origin')!.fetch = ['+refs/heads/x:refs/remotes/origin/x'];
    value(await s.remotes.remove(h.session, 'origin'));
    h.world.failNext('config.set', 'Io');
    expect(codeOf(await h.undo())).toBe('Io');
    h.world.local.failNext('refUpdate.update', 'Io');
    expect(codeOf(await h.undo())).toBe('Io');
    h.world.failNext('branch.setUpstream', 'Io');
    expect(codeOf(await h.undo())).toBe('Io');
    expect(h.world.remotes.has('origin')).toBe(false);
    value(await h.undo());
  });

  it('redo refuses when the remote was changed after the undo', async () => {
    value(await s.remotes.remove(h.session, 'origin'));
    value(await h.undo());
    h.world.remotes.get('origin')!.url = 'https://example.test/changed.git';
    expect(codeOf(await h.redo())).toBe('UndoConflict');
  });

  it('redo accepts a remote already gone', async () => {
    value(await s.remotes.remove(h.session, 'origin'));
    value(await h.undo());
    h.world.remotes.delete('origin');
    value(await h.redo());
  });
});

describe('RemoteService.rename', () => {
  it('renames the remote and its refs; undo and redo move them back and forth', async () => {
    h.world.tracked();
    value(await s.remotes.rename(h.session, 'origin', 'upstream'));
    expect(h.world.local.refs.has('refs/remotes/upstream/main')).toBe(true);
    value(await h.undo());
    expect(h.world.remotes.has('origin')).toBe(true);
    expect(h.world.local.refs.has('refs/remotes/origin/main')).toBe(true);
    value(await h.redo());
    expect(h.world.remotes.has('upstream')).toBe(true);
  });

  it('refuses an unknown source, an existing target and the same name', async () => {
    expect(codeOf(await s.remotes.rename(h.session, 'nope', 'x'))).toBe('NotFound');
    h.world.addRemote('other');
    expect(codeOf(await s.remotes.rename(h.session, 'origin', 'other'))).toBe('PreconditionFailed');
    expect(codeOf(await s.remotes.rename(h.session, 'origin', 'origin'))).toBe('InvalidArgument');
  });

  it('undo is idempotent and refuses when both names exist', async () => {
    value(await s.remotes.rename(h.session, 'origin', 'upstream'));
    const r = h.world.remotes.get('upstream')!;
    h.world.remotes.delete('upstream');
    h.world.remotes.set('origin', r);
    value(await h.undo());
    value(await h.redo());
    h.world.addRemote('origin');
    expect(codeOf(await h.undo())).toBe('UndoConflict');
  });

  it('redo refuses when both names exist and accepts an already-renamed remote', async () => {
    value(await s.remotes.rename(h.session, 'origin', 'upstream'));
    value(await h.undo());
    h.world.addRemote('upstream');
    expect(codeOf(await h.redo())).toBe('UndoConflict');
    h.world.remotes.delete('origin');
    value(await h.redo());
  });
});

describe('RemoteService.setUrl', () => {
  it('changes the fetch URL; undo restores it', async () => {
    const r = value(await s.remotes.setUrl(h.session, 'origin', 'https://example.test/new.git'));
    expect(r.value.previous).toBe('https://example.test/origin.git');
    expect(h.world.remotes.get('origin')?.url).toBe('https://example.test/new.git');
    value(await h.undo());
    expect(h.world.remotes.get('origin')?.url).toBe('https://example.test/origin.git');
    value(await h.redo());
    expect(h.world.remotes.get('origin')?.url).toBe('https://example.test/new.git');
  });

  it('sets a first push URL; undo unsets it', async () => {
    const r = value(
      await s.remotes.setUrl(h.session, 'origin', 'git@example.test:o.git', { push: true }),
    );
    expect(r.value.previous).toBeNull();
    expect(h.world.getConfig('remote.origin.pushurl')).toBe('git@example.test:o.git');
    value(await h.undo());
    expect(h.world.getConfig('remote.origin.pushurl')).toBeNull();
    value(await h.redo());
    expect(h.world.getConfig('remote.origin.pushurl')).toBe('git@example.test:o.git');
  });

  it('undo is idempotent and refuses a URL changed by someone else', async () => {
    value(await s.remotes.setUrl(h.session, 'origin', 'https://example.test/new.git'));
    h.world.setConfig('remote.origin.url', 'https://example.test/origin.git');
    value(await h.undo());
    value(await h.redo());
    h.world.setConfig('remote.origin.url', 'https://example.test/third.git');
    expect(codeOf(await h.undo())).toBe('UndoConflict');
  });

  it('redo refuses when the URL changed after the undo', async () => {
    value(await s.remotes.setUrl(h.session, 'origin', 'https://example.test/new.git'));
    value(await h.undo());
    h.world.setConfig('remote.origin.url', 'https://example.test/third.git');
    expect(codeOf(await h.redo())).toBe('UndoConflict');
  });

  it('never journals a previous URL with credentials; undo refuses', async () => {
    h.world.setConfig('remote.origin.url', 'https://u:fake-pw@example.test/o.git');
    const r = value(await s.remotes.setUrl(h.session, 'origin', 'https://example.test/new.git'));
    expect(r.value.previous).toBeUndefined();
    expect(JSON.stringify(await h.journal.load(h.session))).not.toContain('fake-pw');
    expect(codeOf(await h.undo())).toBe('PreconditionFailed');
  });

  it('refuses an unknown remote', async () => {
    expect(codeOf(await s.remotes.setUrl(h.session, 'nope', 'https://x.test/a.git'))).toBe(
      'NotFound',
    );
  });

  it('ignores configuration of other scopes and remotes when reading the previous URL', async () => {
    h.world.config.unshift(
      {
        key: 'remote.origin.url',
        value: 'https://global.test/x.git',
        scope: 'global',
        origin: 'g',
      },
      { key: 'remote.originx.url', value: 'https://other.test/x.git', scope: 'local', origin: 'l' },
      { key: 'core.bare', value: 'false', scope: 'local', origin: 'l' },
    );
    const r = value(await s.remotes.setUrl(h.session, 'origin', 'https://example.test/new.git'));
    expect(r.value.previous).toBe('https://example.test/origin.git');
  });

  it('reports setUrl failures', async () => {
    h.world.failNext('setUrl', 'Io');
    expect(codeOf(await s.remotes.setUrl(h.session, 'origin', 'https://x.test/a.git'))).toBe('Io');
  });
});

describe('RemoteService.list / lsRemote', () => {
  it('lists remotes', async () => {
    h.world.addRemote('second');
    expect(value(await s.remotes.list(h.session)).map((r) => r.name)).toEqual(['origin', 'second']);
  });

  it('lists a remote by name or URL with an askpass session and options', async () => {
    const askpass = new FakeAskpass();
    const h2 = await worldHarness();
    const s2 = servicesOf(h2, { askpass });
    try {
      const c = h2.world.tracked();
      const r = value(
        await s2.remotes.lsRemote(h2.session, 'origin', {
          heads: true,
          tags: false,
          patterns: ['main'],
        }),
      );
      expect(r.refs).toEqual([{ name: 'refs/heads/main', oid: c }]);
      const call = h2.world.calls.find((x) => x.method === 'lsRemote');
      expect(call?.options).toMatchObject({ heads: true, tags: false, patterns: ['main'] });
      expect(call?.options?.askpass).toBeDefined();
      expect(askpass.released).toBe(1);
      value(await s2.remotes.lsRemote(null, 'https://example.test/x.git'));
      h2.world.failNext('lsRemote', 'AuthFailed');
      expect(codeOf(await s2.remotes.lsRemote(null, 'https://example.test/x.git'))).toBe(
        'AuthFailed',
      );
    } finally {
      s2.dispose();
      await h2.dispose();
    }
  });
});
