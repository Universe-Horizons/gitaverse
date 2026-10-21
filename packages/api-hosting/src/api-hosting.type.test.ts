/**
 * Type tests: handler coverage (every schema has a handler), the client tables derived from the
 * schemas, and that the real integration services satisfy the group's structural dependency.
 */
import { describe, expect, expectTypeOf, it } from 'vitest';

import type { ApiEvents, ApiMethods } from '@git-averse/api';
import type { IntegrationServices } from '@git-averse/application';

import { annToken } from './__fixtures__/unit-rig.js';
import {
  hostingEventNames,
  hostingMethodNames,
  hostingMethods,
  type HostingApiServices,
} from './methods.js';
import {
  hostingSchemas,
  type HostingCoreEvents,
  type HostingCoreMethods,
  type HostingEvents,
  type HostingMethods,
} from './schemas.js';

describe('type tests', () => {
  it('method tables derive from the schemas', () => {
    expectTypeOf<
      HostingMethods['hosting.account.connect']['params']['token']
    >().toEqualTypeOf<string>();
    expectTypeOf<HostingMethods['hosting.pull.list']['params']['state']>().toEqualTypeOf<
      'open' | 'closed' | 'merged' | 'all' | undefined
    >();
    expectTypeOf<
      HostingMethods['hosting.pull.get']['result']['pullRequest']['state']
    >().toEqualTypeOf<'open' | 'closed' | 'merged'>();
    expectTypeOf<HostingMethods['hosting.account.disconnect']['result']>().toEqualTypeOf<null>();
    expectTypeOf<HostingEvents['oauth.completed']['flowId']>().toEqualTypeOf<string>();
    expect(true).toBe(true);
  });

  it('the core tables are the union of the read and hosting tables', () => {
    expectTypeOf<HostingCoreMethods['repos.open']>().toEqualTypeOf<ApiMethods['repos.open']>();
    expectTypeOf<HostingCoreMethods['hosting.pull.merge']>().toEqualTypeOf<
      HostingMethods['hosting.pull.merge']
    >();
    expectTypeOf<HostingCoreEvents['repo.changed']>().toEqualTypeOf<ApiEvents['repo.changed']>();
    expect(true).toBe(true);
  });

  it('the integration services satisfy the dependency (compile time)', () => {
    expectTypeOf<IntegrationServices>().toExtend<HostingApiServices>();
    expect(true).toBe(true);
  });

  it('every schema has a handler and every handler a schema; events are declared', () => {
    const group = hostingMethods({
      services: {} as HostingApiServices,
      sessions: { get: () => undefined },
    });
    expect(Object.keys(group.methods).sort()).toEqual([...hostingMethodNames].sort());
    expect(Object.keys(group.events ?? {}).sort()).toEqual([...hostingEventNames].sort());
    expect(group.name).toBe('hosting');
    for (const [name, spec] of Object.entries(group.methods)) {
      expect(spec.params, name).toBe(
        hostingSchemas.methods[name as keyof typeof hostingSchemas.methods].params,
      );
    }
    expect(annToken.length).toBeGreaterThan(0);
  });
});
