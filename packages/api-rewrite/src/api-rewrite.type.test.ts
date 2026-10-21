/**
 * Type tests: handler coverage (every schema has a handler, every rewrite command kind is
 * accounted for) and the client tables derived from the schemas.
 */
import { describe, expect, expectTypeOf, it } from 'vitest';

import type { ApiEvents, ApiMethods } from '@git-averse/api';
import {
  rewriteCommandKinds,
  type createRewriteServices,
  type RewriteCommandKind,
} from '@git-averse/application';

import { fakeRewriteServices } from './__fixtures__/fake-services.js';
import { rewriteCommandKindMethods } from './method-names.js';
import {
  rewriteEventNames,
  rewriteMethodNames,
  rewriteMethods,
  type RewriteApiServices,
} from './methods.js';
import {
  rewriteSchemas,
  type RewriteCoreEvents,
  type RewriteCoreMethods,
  type RewriteEvents,
  type RewriteMethodName,
  type RewriteMethods,
} from './schemas.js';

describe('type tests', () => {
  it('method tables derive from the schemas', () => {
    expectTypeOf<RewriteMethods['merge.run']['params']['source']>().toEqualTypeOf<string>();
    expectTypeOf<RewriteMethods['merge.run']['params']['ff']>().toEqualTypeOf<
      'auto' | 'only' | 'no' | undefined
    >();
    expectTypeOf<RewriteMethods['merge.run']['result']['value']['status']>().toEqualTypeOf<
      'completed' | 'fastForward' | 'merged' | 'upToDate' | 'squashed' | 'stopped'
    >();
    expectTypeOf<RewriteMethods['operation.abort']['result']['value']['aborted']>().toEqualTypeOf<
      'merge' | 'rebase' | 'cherryPick' | 'revert' | 'bisect'
    >();
    expectTypeOf<RewriteMethods['rebase.plan']['result']['plain']>().toEqualTypeOf<boolean>();
    expectTypeOf<RewriteEvents['operation.changed']['repoId']>().toEqualTypeOf<string>();
    expect(true).toBe(true);
  });

  it('the core tables are the union of the read and rewrite tables', () => {
    expectTypeOf<RewriteCoreMethods['repos.open']>().toEqualTypeOf<ApiMethods['repos.open']>();
    expectTypeOf<RewriteCoreMethods['merge.run']>().toEqualTypeOf<RewriteMethods['merge.run']>();
    expectTypeOf<RewriteCoreEvents['repo.changed']>().toEqualTypeOf<ApiEvents['repo.changed']>();
    expect(true).toBe(true);
  });

  it('every rewrite command kind is mapped (exhaustive at compile time) to a method of the table', () => {
    expectTypeOf<keyof typeof rewriteCommandKindMethods>().toEqualTypeOf<RewriteCommandKind>();
    for (const kind of rewriteCommandKinds) {
      const method = rewriteCommandKindMethods[kind];
      if (method !== null) expect(rewriteMethodNames).toContain(method);
    }
  });

  it('only the Gitflow kinds are left to another group', () => {
    const unmapped = rewriteCommandKinds.filter((k) => rewriteCommandKindMethods[k] === null);
    expect(unmapped).toEqual(['gitflow.init', 'gitflow.start', 'gitflow.finish']);
  });

  it('the group registers a handler for every schema and an event schema for every event', () => {
    const fake = fakeRewriteServices();
    const group = rewriteMethods({
      services: fake.services,
      sessions: {
        get: () => undefined,
        list: () => [],
        events: { on: () => ({ release: () => undefined }) } as never,
      },
    });
    expect(Object.keys(group.methods).sort()).toEqual([...rewriteMethodNames].sort());
    expect(Object.keys(group.events ?? {}).sort()).toEqual([...rewriteEventNames].sort());
    for (const [name, spec] of Object.entries(group.methods)) {
      expect(spec.params, name).toBe(rewriteSchemas.methods[name as RewriteMethodName].params);
      expect(spec.result, name).toBe(rewriteSchemas.methods[name as RewriteMethodName].result);
    }
  });

  it('the real services satisfy the structural dependency', () => {
    expectTypeOf<ReturnType<typeof createRewriteServices>>().toExtend<RewriteApiServices>();
    expect(true).toBe(true);
  });
});
