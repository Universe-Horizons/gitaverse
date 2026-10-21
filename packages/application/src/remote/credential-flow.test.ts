import { describe, expect, it, vi } from 'vitest';

import { ok, redact, secret } from '@git-averse/kernel';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import {
  CredentialRequestFlow,
  type CredentialFlowEvents,
  type CredentialRequestEvent,
} from './credential-flow.js';
import type { AskpassRequest, CredentialStorePort } from './ports.js';

function setup(o: { timeoutMs?: number; store?: CredentialStorePort } = {}) {
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const flow = new CredentialRequestFlow({
    clock,
    logger,
    ...(o.timeoutMs === undefined ? {} : { timeoutMs: o.timeoutMs }),
    ...(o.store === undefined ? {} : { store: o.store }),
  });
  const requested: CredentialRequestEvent[] = [];
  const resolved: CredentialFlowEvents['credential.resolved'][] = [];
  flow.events.on('credential.requested', (e) => requested.push(e));
  flow.events.on('credential.resolved', (e) => resolved.push(e));
  return { clock, logger, flow, requested, resolved };
}

const user: AskpassRequest = {
  kind: 'username',
  prompt: "Username for 'https://example.test':",
  url: 'https://example.test',
  host: 'example.test',
};
const pass: AskpassRequest = {
  kind: 'password',
  prompt: "Password for 'https://alice@example.test':",
  url: 'https://alice@example.test',
  host: 'example.test',
  username: 'alice',
};
const token = secret('fake-token-123');

const live = () => ({ signal: new AbortController().signal });

describe('CredentialRequestFlow', () => {
  it('emits a request event and answers with the response', async () => {
    const { flow, requested, resolved, clock } = setup();
    const scope = flow.scope({ operation: 'fetch', repoId: 'r1' });
    const answer = scope.handler(pass, live());
    await Promise.resolve();
    expect(requested).toHaveLength(1);
    const ev = requested[0];
    expect(ev).toMatchObject({
      kind: 'password',
      host: 'example.test',
      username: 'alice',
      operation: 'fetch',
      repoId: 'r1',
      expiresAt: clock.now() + 120_000,
    });
    expect(JSON.stringify(ev)).not.toContain('fake-token');
    expect(flow.pending()).toHaveLength(1);
    expect(flow.respond(ev?.requestId ?? '', { password: token }).ok).toBe(true);
    expect(await answer).toEqual(ok(token));
    expect(resolved).toEqual([{ requestId: ev?.requestId, outcome: 'answered' }]);
    expect(flow.pending()).toHaveLength(0);
  });

  it('answers the password prompt that follows a username prompt without asking twice', async () => {
    const { flow, requested } = setup();
    const scope = flow.scope({ operation: 'push' });
    const u = scope.handler(user, live());
    await Promise.resolve();
    flow.respond(requested[0]?.requestId ?? '', { username: 'alice', password: token });
    expect(await u).toEqual(ok(secret('alice')));
    expect(await scope.handler(pass, live())).toEqual(ok(token));
    expect(requested).toHaveLength(1);
  });

  it('asks again in a later operation unless the answer was remembered for the session', async () => {
    const { flow, requested } = setup();
    const first = flow.scope({ operation: 'fetch' });
    const p1 = first.handler(pass, live());
    await Promise.resolve();
    flow.respond(requested[0]?.requestId ?? '', { password: token });
    await p1;
    first.release();
    const second = flow.scope({ operation: 'fetch' });
    const p2 = second.handler(pass, live());
    await Promise.resolve();
    expect(requested).toHaveLength(2);

    flow.respond(requested[1]?.requestId ?? '', { password: token, remember: 'session' });
    await p2;
    second.release();
    const third = flow.scope({ operation: 'fetch' });
    expect(await third.handler(pass, live())).toEqual(ok(token));
    expect(requested).toHaveLength(2);
    expect(flow.remembered()).toEqual(['host:example.test']);
  });

  it('does not reuse a remembered password for another user', async () => {
    const { flow, requested } = setup();
    const s = flow.scope({ operation: 'fetch' });
    const p = s.handler(user, live());
    await Promise.resolve();
    flow.respond(requested[0]?.requestId ?? '', {
      username: 'alice',
      password: token,
      remember: 'session',
    });
    await p;
    void flow.scope({ operation: 'fetch' }).handler({ ...pass, username: 'bob' }, live());
    await Promise.resolve();
    expect(requested).toHaveLength(2);
  });

  it('forgets session answers used by an operation that failed to authenticate', async () => {
    const { flow, requested } = setup();
    const s1 = flow.scope({ operation: 'fetch' });
    const p = s1.handler(pass, live());
    await Promise.resolve();
    flow.respond(requested[0]?.requestId ?? '', { password: token, remember: 'session' });
    await p;
    s1.release();
    const s2 = flow.scope({ operation: 'fetch' });
    expect(await s2.handler(pass, live())).toEqual(ok(token));
    s2.authFailed();
    expect(flow.remembered()).toEqual([]);
  });

  it('declines after the timeout (timedOut) and then rejects a late answer with NotFound', async () => {
    const { flow, requested, resolved, clock } = setup({ timeoutMs: 1000 });
    const answer = flow.scope({ operation: 'fetch' }).handler(pass, live());
    await Promise.resolve();
    await clock.advance(999);
    expect(flow.pending()).toHaveLength(1);
    await clock.advance(1);
    expect(await answer).toEqual(ok(null));
    expect(resolved[0]?.outcome).toBe('timedOut');
    const late = flow.respond(requested[0]?.requestId ?? '', { password: token });
    expect(late.ok).toBe(false);
    if (!late.ok) expect(late.error.code).toBe('NotFound');
  });

  it('declines when the operation is cancelled (cancelled)', async () => {
    const { flow, resolved } = setup();
    const ac = new AbortController();
    const answer = flow.scope({ operation: 'fetch' }).handler(pass, { signal: ac.signal });
    await Promise.resolve();
    ac.abort();
    expect(await answer).toEqual(ok(null));
    expect(resolved[0]?.outcome).toBe('cancelled');
  });

  it('never emits a request for an already-aborted signal', async () => {
    const { flow, requested, resolved } = setup();
    const ac = new AbortController();
    ac.abort();
    expect(await flow.scope({ operation: 'x' }).handler(pass, { signal: ac.signal })).toEqual(
      ok(null),
    );
    expect(requested).toHaveLength(0);
    expect(resolved[0]?.outcome).toBe('cancelled');
  });

  it('declines with respond(null)', async () => {
    const { flow, requested, resolved } = setup();
    const answer = flow.scope({ operation: 'fetch' }).handler(pass, live());
    await Promise.resolve();
    flow.respond(requested[0]?.requestId ?? '', null);
    expect(await answer).toEqual(ok(null));
    expect(resolved[0]?.outcome).toBe('declined');
  });

  it('refuses answers that do not fit the prompt and keeps the request pending', async () => {
    const { flow, requested } = setup();
    void flow.scope({ operation: 'fetch' }).handler(pass, live());
    await Promise.resolve();
    const id = requested[0]?.requestId ?? '';
    for (const bad of [
      { accept: true },
      { username: 'alice' },
      { password: secret('a\nb') },
      { username: 'a\u0000b', password: token },
      { username: 'x'.repeat(2000), password: token },
    ]) {
      const r = flow.respond(id, bad);
      expect(r.ok).toBe(false);
      if (!r.ok) expect(r.error.code).toBe('InvalidArgument');
    }
    expect(flow.pending()).toHaveLength(1);
  });

  it('requires a user name for a user-name prompt', async () => {
    const { flow, requested } = setup();
    void flow.scope({ operation: 'fetch' }).handler(user, live());
    await Promise.resolve();
    expect(flow.respond(requested[0]?.requestId ?? '', { password: token }).ok).toBe(false);
  });

  it('answers a host-key prompt with yes when accepted and declines otherwise', async () => {
    const { flow, requested } = setup();
    const scope = flow.scope({ operation: 'fetch' });
    const hostKey: AskpassRequest = {
      kind: 'hostKey',
      prompt: 'Are you sure you want to continue connecting (yes/no/[fingerprint])?',
    };
    const a = scope.handler(hostKey, live());
    await Promise.resolve();
    expect(flow.respond(requested[0]?.requestId ?? '', { password: token }).ok).toBe(false);
    flow.respond(requested[0]?.requestId ?? '', { accept: true });
    expect(await a).toEqual(ok('yes'));
    // The answer is not registered as a secret: redaction must not start masking the word.
    expect(redact('answered yes')).toBe('answered yes');
    const b = scope.handler(hostKey, live());
    await Promise.resolve();
    flow.respond(requested[1]?.requestId ?? '', { accept: false });
    expect(await b).toEqual(ok(null));
  });

  it('remembers SSH key passphrases per key file', async () => {
    const { flow, requested } = setup();
    const phrase: AskpassRequest = {
      kind: 'passphrase',
      prompt: "Enter passphrase for key '/home/u/.ssh/id_ed25519':",
      keyPath: '/home/u/.ssh/id_ed25519',
    };
    const a = flow.scope({ operation: 'fetch' }).handler(phrase, live());
    await Promise.resolve();
    flow.respond(requested[0]?.requestId ?? '', { password: token, remember: 'session' });
    expect(await a).toEqual(ok(token));
    expect(await flow.scope({ operation: 'fetch' }).handler(phrase, live())).toEqual(ok(token));
    void flow.scope({ operation: 'fetch' }).handler({ ...phrase, keyPath: '/k2' }, live());
    await Promise.resolve();
    expect(requested).toHaveLength(2);
  });

  it('asks for unclassified prompts every time (no cache key)', async () => {
    const { flow, requested } = setup();
    const other: AskpassRequest = { kind: 'other', prompt: 'Enter PIN for token:' };
    const s = flow.scope({ operation: 'fetch' });
    const a = s.handler(other, live());
    await Promise.resolve();
    flow.respond(requested[0]?.requestId ?? '', { password: token, remember: 'session' });
    expect(await a).toEqual(ok(token));
    void s.handler(other, live());
    await Promise.resolve();
    expect(requested).toHaveLength(2);
  });

  it('declines prompts of a released scope without asking', async () => {
    const { flow, requested } = setup();
    const s = flow.scope({ operation: 'fetch' });
    s.release();
    expect(await s.handler(pass, live())).toEqual(ok(null));
    expect(requested).toHaveLength(0);
  });

  it('forgetSession clears one host or everything', async () => {
    const { flow, requested } = setup();
    for (const host of ['a.test', 'b.test']) {
      const p = flow.scope({ operation: 'fetch' }).handler({ ...pass, host }, live());
      await Promise.resolve();
      flow.respond(requested[requested.length - 1]?.requestId ?? '', {
        password: token,
        remember: 'session',
      });
      await p;
    }
    expect(flow.remembered()).toEqual(['host:a.test', 'host:b.test']);
    flow.forgetSession('A.TEST');
    expect(flow.remembered()).toEqual(['host:b.test']);
    flow.forgetSession();
    expect(flow.remembered()).toEqual([]);
  });

  it('forgetAll clears memory and the credential store', async () => {
    const forgetAll = vi.fn(() => Promise.resolve(ok(undefined)));
    const store: CredentialStorePort = {
      fill: () => Promise.resolve(ok(null)),
      approve: () => Promise.resolve(ok(undefined)),
      reject: () => Promise.resolve(ok(undefined)),
      forgetAll,
    };
    const { flow } = setup({ store });
    expect((await flow.forgetAll()).ok).toBe(true);
    expect(forgetAll).toHaveBeenCalledTimes(1);
    const bare = setup();
    expect((await bare.flow.forgetAll()).ok).toBe(true);
  });

  it('dispose declines pending prompts and later ones', async () => {
    const { flow, resolved } = setup();
    const s = flow.scope({ operation: 'fetch' });
    const a = s.handler(pass, live());
    await Promise.resolve();
    flow.dispose();
    expect(await a).toEqual(ok(null));
    expect(resolved[0]?.outcome).toBe('cancelled');
    expect(await flow.scope({ operation: 'x' }).handler(pass, live())).toEqual(ok(null));
  });

  it('logs a throwing listener and keeps the request waiting', async () => {
    const { flow, logger, requested } = setup();
    flow.events.on('credential.requested', () => {
      throw new Error('listener defect');
    });
    const a = flow.scope({ operation: 'fetch' }).handler(pass, live());
    await Promise.resolve();
    expect(logger.records.some((r) => r.msg === 'credential flow listener threw')).toBe(true);
    flow.respond(requested[0]?.requestId ?? '', { password: token });
    expect(await a).toEqual(ok(token));
  });

  it('gives every request a distinct id', async () => {
    const { flow, requested } = setup();
    const s = flow.scope({ operation: 'fetch' });
    for (let i = 0; i < 5; i++) void s.handler({ kind: 'other', prompt: `p${String(i)}` }, live());
    await Promise.resolve();
    expect(new Set(requested.map((r) => r.requestId)).size).toBe(5);
  });
});
