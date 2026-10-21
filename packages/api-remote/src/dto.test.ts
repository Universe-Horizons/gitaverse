/** DTO mappers: shapes, optional fields, redaction, JSON safety. */
import { describe, expect, it } from 'vitest';

import type { ProgressEvent } from '@git-averse/application';
import { AppError } from '@git-averse/kernel';

import { redactedJson, redactedText, remoteDto, toJson } from './dto.js';
import { remoteSchemas } from './schemas.js';

const oid = (c: string) => c.repeat(40) as never;

describe('toJson', () => {
  it('maps the non-JSON values', () => {
    expect(toJson(undefined)).toBeNull();
    expect(toJson([1, undefined, 3])).toEqual([1, null, 3]);
    expect(toJson({ a: undefined, b: 1, c: () => 1, d: Symbol('x') })).toEqual({ b: 1 });
    expect(toJson(Number.NaN)).toBe('NaN');
    expect(toJson(Infinity)).toBe('Infinity');
    expect(toJson(-0)).toBe(0);
    expect(Object.is(toJson(-0), 0)).toBe(true);
    expect(toJson(10n)).toBe('10');
  });

  it('cuts off very deep structures instead of overflowing the stack', () => {
    let v: unknown = 'leaf';
    for (let i = 0; i < 100; i++) v = { v };
    expect(JSON.stringify(toJson(v))).toContain('[Truncated]');
  });
});

describe('redaction', () => {
  it('masks URL credentials, authorization headers and query tokens', () => {
    const t = redactedText(
      'GET https://me:pw12345678@h.test/x?access_token=abcdef123 Authorization: Bearer tok123456789',
    );
    expect(t).not.toContain('pw12345678');
    expect(t).not.toContain('abcdef123');
    expect(t).not.toContain('tok123456789');
  });

  it('redactedJson masks secret-looking keys', () => {
    expect(JSON.stringify(redactedJson({ password: 'hunter2hunter2', ok: 1 }))).not.toContain(
      'hunter2hunter2',
    );
  });
});

describe('mappers produce schema-valid payloads', () => {
  const remote = {
    name: 'o',
    fetchUrl: 'https://h/r',
    pushUrls: ['https://h/p'],
    fetchRefspecs: ['+refs/heads/*:refs/remotes/o/*'],
    credentialsInUrl: false,
  };

  it('remote and removal results', () => {
    expect(remoteDto.remote({ ...remote, fetchUrl: null })).toEqual({ ...remote, fetchUrl: null });
    const removed = remoteDto.remoteRemoveResult({
      remote,
      url: null,
      noTags: true,
      refs: [{ ref: 'refs/remotes/o/m', oid: oid('a') }],
      upstreams: [],
    });
    expect(removed).toEqual({
      remote,
      url: null,
      noTags: true,
      refs: [{ ref: 'refs/remotes/o/m', oid: oid('a') }],
      upstreams: [],
    });
    expect('pushUrl' in removed).toBe(false);
    expect(
      remoteDto.remoteRemoveResult({
        remote,
        url: 'u',
        pushUrl: 'pu',
        noTags: false,
        refs: [],
        upstreams: [],
      }).pushUrl,
    ).toBe('pu');
  });

  it('set-url distinguishes "no previous URL" (null) from "not recorded" (absent)', () => {
    expect(remoteDto.setUrlResult({ remote, previous: null }).previous).toBeNull();
    expect('previous' in remoteDto.setUrlResult({ remote })).toBe(false);
    expect(remoteDto.setUrlResult({ remote, previous: 'https://h/old' }).previous).toBe(
      'https://h/old',
    );
  });

  it('push updates keep rejection and reason only when present', () => {
    const base = {
      src: 'refs/heads/m',
      dst: 'refs/heads/m',
      status: 'fastForward' as const,
      summary: 'a..b',
    };
    expect(remoteDto.pushUpdate(base)).toEqual(base);
    expect(
      remoteDto.pushUpdate({
        ...base,
        status: 'rejected',
        rejection: 'staleInfo',
        reason: 'stale info',
      }),
    ).toMatchObject({ rejection: 'staleInfo', reason: 'stale info' });
    expect(
      remoteDto.pushUpdate({ ...base, reason: 'hook said https://u:pw00000000@h/x' }).reason,
    ).not.toContain('pw00000000');
  });

  it('pull values keep the autostash outcome only when present', () => {
    const base = {
      branch: 'b',
      upstream: 'u',
      strategy: 'merge' as const,
      status: 'merged' as const,
      before: oid('a'),
      after: oid('b'),
      fetched: [{ ref: 'r', kind: 'created' as const, from: null, to: oid('b') }],
      conflicts: 0,
    };
    expect('autostash' in remoteDto.pullValue(base)).toBe(false);
    expect(remoteDto.pullValue({ ...base, autostash: 'applied' }).autostash).toBe('applied');
  });

  it('push plan keeps a null lease expectation', () => {
    const plan = {
      remote: 'o',
      branch: 'b',
      remoteBranch: 'b',
      force: 'lease' as const,
      expect: null,
      setUpstream: false,
      followTags: false,
      noVerify: false,
    };
    expect(remoteDto.pushPlan(plan).expect).toBeNull();
    expect('expect' in remoteDto.pushPlan({ ...plan, expect: undefined })).toBe(false);
  });

  it('credential requests keep only the declared fields and redact text', () => {
    const e = remoteDto.credentialRequest({
      requestId: 'c1',
      kind: 'password',
      prompt: 'Password for https://me:abcdefghij@h/',
      operation: 'push',
      expiresAt: 5,
      extra: 'x',
    } as never);
    expect(remoteSchemas.events['credential.requested'].parse(e)).toEqual(e);
    expect(JSON.stringify(e)).not.toContain('abcdefghij');
    expect(e).not.toHaveProperty('extra');
    expect('repoId' in e).toBe(false);
  });

  it('progress events: meters and messages', () => {
    const meter: ProgressEvent = {
      kind: 'progress',
      source: 'remote',
      phase: 'receiving',
      title: 'Receiving',
      current: 1,
      total: null,
      percent: null,
      bytes: 10,
      bytesPerSecond: null,
      done: false,
    };
    const p = remoteDto.progressEvent({ opId: 'o', operation: 'fetch', repoId: 'R' }, meter);
    expect(remoteSchemas.events['network.progress'].parse(p)).toEqual(p);
    const q = remoteDto.progressEvent(
      { opId: 'o', operation: 'clone' },
      { kind: 'message', source: 'remote', text: 'x'.repeat(200_000) },
    );
    expect(q.kind).toBe('message');
    expect(q.kind === 'message' && q.text.length).toBe(100_000);
    expect('repoId' in q).toBe(false);
  });

  it('commit-and-push values map ok, failed and skipped steps', () => {
    const v = remoteDto.commitAndPushValue({
      status: 'partial',
      steps: [
        {
          name: 'commit',
          status: 'ok',
          value: {
            opId: 'c',
            value: { oid: 'x' },
            warnings: [{ code: 'w', message: { key: 'k', fallback: 'f' } }],
            journalEntryId: 'j',
          },
        },
        {
          name: 'push',
          status: 'failed',
          error: AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'no' } }),
        },
        { name: 'after', status: 'skipped' },
      ],
    });
    expect(v).toMatchObject({
      status: 'partial',
      steps: [
        { status: 'ok', value: { journalEntryId: 'j' } },
        { status: 'failed', error: { code: 'AuthFailed' } },
        { status: 'skipped' },
      ],
    });
  });

  it('proxy settings and git proxy config redact credentials', () => {
    expect(remoteDto.proxySettings(undefined)).toBeNull();
    expect(remoteDto.proxySettings({})).toEqual({});
    expect(
      JSON.stringify(remoteDto.proxySettings({ url: 'http://u:proxypw1234@p:3128' })),
    ).not.toContain('proxypw1234');
    expect(
      JSON.stringify(
        remoteDto.gitProxyConfig({ proxy: 'http://u:proxypw1234@p:3128', caInfo: null }),
      ),
    ).not.toContain('proxypw1234');
  });

  it('warnings keep details and params', () => {
    expect(
      remoteDto.warning({
        code: 'w',
        message: { key: 'k', fallback: 'f', params: { a: 1 } },
        details: { b: true },
      }),
    ).toEqual({
      code: 'w',
      message: { key: 'k', fallback: 'f', params: { a: 1 } },
      details: { b: true },
    });
  });

  it('warnings redact URL credentials in params and details', () => {
    const w = remoteDto.warning({
      code: 'w',
      message: { key: 'k', fallback: 'f', params: { url: 'https://me:pwwarn1234@h.test/r', n: 2 } },
      details: { remote: 'https://me:pwwarn1234@h.test/r', ok: true },
    });
    expect(JSON.stringify(w)).not.toContain('pwwarn1234');
    expect(w.message.params?.['n']).toBe(2);
    expect(w.details?.['ok']).toBe(true);
  });
});
