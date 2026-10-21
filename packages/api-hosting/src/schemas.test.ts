/**
 * Unit tests of the wire schemas: the method and event tables, the boundary checks of
 * parameters, and the structural guarantee that no result or event schema can carry a secret.
 */
import { describe, expect, it } from 'vitest';
import { z } from 'zod';

import { hostingEventNames, hostingMethodNames } from './methods.js';
import { hasControl, hostingSchemas } from './schemas.js';

const m = hostingSchemas.methods;
const e = hostingSchemas.events;
const repoId = 'r-1';

describe('tables', () => {
  it('lists every method under the hosting. prefix, once', () => {
    expect(new Set(hostingMethodNames).size).toBe(hostingMethodNames.length);
    for (const n of hostingMethodNames) expect(n).toMatch(/^hosting\.[A-Za-z]+\.[A-Za-z]+$/);
    expect(hostingMethodNames).toHaveLength(Object.keys(m).length);
  });

  it('pins the method names (a rename is a wire-breaking change)', () => {
    expect([...hostingMethodNames].sort()).toMatchInlineSnapshot(`
      [
        "hosting.account.connect",
        "hosting.account.disconnect",
        "hosting.account.list",
        "hosting.account.setDefault",
        "hosting.account.update",
        "hosting.account.user",
        "hosting.ci.status",
        "hosting.decorations.get",
        "hosting.decorations.refresh",
        "hosting.fork.create",
        "hosting.fork.list",
        "hosting.issue.branchName",
        "hosting.issue.create",
        "hosting.issue.createBranch",
        "hosting.issue.get",
        "hosting.issue.list",
        "hosting.issue.update",
        "hosting.oauth.active",
        "hosting.oauth.cancel",
        "hosting.oauth.start",
        "hosting.provider.list",
        "hosting.pull.checkout",
        "hosting.pull.create",
        "hosting.pull.diff",
        "hosting.pull.forBranch",
        "hosting.pull.get",
        "hosting.pull.list",
        "hosting.pull.merge",
        "hosting.pull.review",
        "hosting.pull.templates",
        "hosting.remote.list",
        "hosting.repo.create",
        "hosting.repo.get",
        "hosting.repo.list",
        "hosting.sshKey.upload",
        "hosting.tracker.clear",
        "hosting.tracker.get",
        "hosting.tracker.set",
      ]
    `);
    expect([...hostingEventNames].sort()).toEqual([
      'account.connected',
      'account.disconnected',
      'account.updated',
      'circuit.closed',
      'circuit.halfOpened',
      'circuit.opened',
      'oauth.completed',
      'oauth.failed',
      'oauth.started',
    ]);
  });
});

/** Names of every object property reachable in a schema. */
function propertyNames(schema: z.ZodTypeAny, seen = new Set<z.ZodTypeAny>()): string[] {
  if (seen.has(schema)) return [];
  seen.add(schema);
  const out: string[] = [];
  if (schema instanceof z.ZodObject) {
    for (const [k, v] of Object.entries(schema.shape as Record<string, z.ZodTypeAny>)) {
      out.push(k, ...propertyNames(v, seen));
    }
  } else if (schema instanceof z.ZodArray) {
    out.push(...propertyNames(schema.element as z.ZodTypeAny, seen));
  } else if (schema instanceof z.ZodOptional || schema instanceof z.ZodNullable) {
    out.push(...propertyNames(schema.unwrap() as z.ZodTypeAny, seen));
  } else if (schema instanceof z.ZodRecord) {
    out.push(...propertyNames(schema.valueSchema as z.ZodTypeAny, seen));
  } else if (schema instanceof z.ZodDiscriminatedUnion) {
    for (const o of schema.options as z.ZodTypeAny[]) out.push(...propertyNames(o, seen));
  } else if (schema instanceof z.ZodUnion) {
    for (const o of schema.options as z.ZodTypeAny[]) out.push(...propertyNames(o, seen));
  } else if (schema instanceof z.ZodEffects) {
    out.push(...propertyNames(schema.innerType() as z.ZodTypeAny, seen));
  }
  return out;
}

describe('no secret can leave through a result or an event', () => {
  const secretish = /token|password|passwd|secret|credential|authorization|apikey|refresh/i;

  it('no result schema has a token-like property', () => {
    for (const [name, s] of Object.entries(m)) {
      const bad = propertyNames(s.result).filter((p) => secretish.test(p));
      expect(bad, name).toEqual([]);
    }
  });

  it('no event schema has a token-like property', () => {
    for (const [name, s] of Object.entries(e)) {
      expect(
        propertyNames(s).filter((p) => secretish.test(p)),
        name,
      ).toEqual([]);
    }
  });

  it('the only parameter that carries a token is hosting.account.connect', () => {
    const carriers = Object.entries(m)
      .filter(([, s]) => propertyNames(s.params).some((p) => /token|password|secret/i.test(p)))
      .map(([n]) => n);
    expect(carriers).toEqual(['hosting.account.connect']);
  });
});

describe('parameters', () => {
  it('every repository method requires a valid repoId', () => {
    const repoMethods = Object.entries(m).filter(
      ([, s]) => 'repoId' in (s.params as z.ZodObject<z.ZodRawShape>).shape,
    );
    expect(repoMethods.length).toBeGreaterThan(20);
    for (const [name, s] of repoMethods) {
      const shape = (s.params as z.ZodObject<z.ZodRawShape>).shape;
      expect(shape['repoId']?.safeParse('').success, name).toBe(false);
      expect(shape['repoId']?.safeParse('not an id').success ?? false, name).toBe(false);
    }
  });

  it('tokens: length, whitespace and control characters', () => {
    const p = (token: string) =>
      m['hosting.account.connect'].params.safeParse({ providerId: 'github', token }).success;
    expect(p('ghp_abcdefghijklmnop')).toBe(true);
    expect(p('x'.repeat(4096))).toBe(true);
    expect(p('x'.repeat(4097))).toBe(false);
    expect(p('1234567')).toBe(false);
    expect(p('12345678')).toBe(true);
    expect(p('abcd efgh')).toBe(false);
    expect(p('abcdefgh\t')).toBe(false);
    expect(p('abcdefgh\u007f')).toBe(false);
    expect(p(' abcdefgh')).toBe(false);
  });

  it('base URLs: http(s) without credentials', () => {
    const p = (baseUrl: string) =>
      m['hosting.account.connect'].params.safeParse({
        providerId: 'github',
        token: 'ghp_abcdefghijklmnop',
        baseUrl,
      }).success;
    expect(p('https://ghe.example.com/api/v3')).toBe(true);
    expect(p('http://127.0.0.1:8080')).toBe(true);
    expect(p('https://[::1]:3000/x')).toBe(true);
    expect(p('https://u:p@ghe.example.com')).toBe(false);
    expect(p('https://u@ghe.example.com')).toBe(false);
    expect(p('javascript:alert(1)')).toBe(false);
    expect(p('file:///etc/passwd')).toBe(false);
    expect(p('')).toBe(false);
    expect(p(`https://h/${'a'.repeat(2048)}`)).toBe(false);
  });

  it('hosts', () => {
    const p = (host: string) =>
      m['hosting.oauth.start'].params.safeParse({ providerId: 'github', host }).success;
    expect(p('github.com')).toBe(true);
    expect(p('ghe.example.com:8443')).toBe(true);
    expect(p('[::1]:3000')).toBe(true);
    expect(p('a/b')).toBe(false);
    expect(p('a b')).toBe(false);
    expect(p('a@b')).toBe(false);
    expect(p('')).toBe(false);
  });

  it('numbers are positive safe integers', () => {
    const p = (number: unknown) =>
      m['hosting.pull.get'].params.safeParse({ repoId, number }).success;
    expect(p(1)).toBe(true);
    expect(p(Number.MAX_SAFE_INTEGER)).toBe(true);
    for (const bad of [0, -1, 1.1, Number.NaN, Infinity, Number.MAX_SAFE_INTEGER + 2, '1', null]) {
      expect(p(bad), String(bad)).toBe(false);
    }
  });

  it('free text accepts tabs and line breaks but not other control characters', () => {
    const p = (body: string) =>
      m['hosting.issue.create'].params.safeParse({ repoId, title: 't', body }).success;
    expect(p('a\r\nb\tc\n')).toBe(true);
    expect(p('')).toBe(true);
    expect(p('a\u0000b')).toBe(false);
    expect(p('a\u001bb')).toBe(false);
    expect(p('a\u007fb')).toBe(false);
  });

  it('review comments: bounds', () => {
    const p = (comments: unknown[]) =>
      m['hosting.pull.review'].params.safeParse({
        repoId,
        number: 1,
        event: 'comment',
        body: '',
        comments,
      }).success;
    const c = { path: 'a', line: 1, side: 'left', body: '' };
    expect(p([])).toBe(true);
    expect(p(Array.from({ length: 500 }, () => c))).toBe(true);
    expect(p(Array.from({ length: 501 }, () => c))).toBe(false);
  });

  it('review requires the comments array (no accidental default)', () => {
    expect(
      m['hosting.pull.review'].params.safeParse({ repoId, number: 1, event: 'approve', body: '' })
        .success,
    ).toBe(false);
  });

  it('branch-name options are bounded', () => {
    const p = (o: Record<string, unknown>) =>
      m['hosting.issue.branchName'].params.safeParse({ repoId, number: 1, ...o }).success;
    expect(p({ maxLength: 8 })).toBe(true);
    expect(p({ maxLength: 7 })).toBe(false);
    expect(p({ maxLength: 256 })).toBe(false);
    expect(p({ separator: '/' })).toBe(false);
    expect(p({ template: 'a\nb' })).toBe(false);
  });

  it('tracker config is a closed union', () => {
    const p = (config: unknown) => m['hosting.tracker.set'].params.safeParse({ config }).success;
    expect(p({ kind: 'none' })).toBe(true);
    expect(p({ kind: 'remote' })).toBe(true);
    expect(p({ kind: 'remote', remote: 'origin' })).toBe(true);
    expect(
      p({ kind: 'repository', providerId: 'github', host: 'github.com', owner: 'a', name: 'b' }),
    ).toBe(true);
    expect(
      p({ kind: 'repository', providerId: 'github', host: 'github.com', owner: 'a', name: 'a/b' }),
    ).toBe(false);
    expect(p({ kind: 'github' })).toBe(false);
  });

  it('hasControl', () => {
    expect(hasControl('abc')).toBe(false);
    expect(hasControl('')).toBe(false);
    expect(hasControl('a\u0000')).toBe(true);
    expect(hasControl('a\n')).toBe(true);
    expect(hasControl('\u007f')).toBe(true);
    expect(hasControl('ünï🚀')).toBe(false);
  });
});

describe('events', () => {
  it('parse their payloads and refuse extra types', () => {
    expect(e['oauth.completed'].safeParse({ flowId: 'f', accountId: 'a' }).success).toBe(true);
    expect(e['oauth.failed'].safeParse({ flowId: 'f', code: 'Cancelled' }).success).toBe(true);
    expect(e['oauth.failed'].safeParse({ flowId: 'f' }).success).toBe(false);
    expect(
      e['oauth.started'].safeParse({
        info: {
          kind: 'device',
          flowId: 'f',
          providerId: 'p',
          host: 'h',
          userCode: 'U',
          verificationUri: 'v',
          expiresAt: 1,
        },
      }).success,
    ).toBe(true);
    expect(e['oauth.started'].safeParse({ info: { kind: 'telepathy' } }).success).toBe(false);
    expect(e['circuit.closed'].safeParse({ name: 'x' }).success).toBe(true);
    expect(e['circuit.opened'].safeParse({ name: 'x', retryAt: 'soon', reason: 'r' }).success).toBe(
      false,
    );
  });
});
