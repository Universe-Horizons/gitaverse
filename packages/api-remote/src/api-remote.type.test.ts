/**
 * Type tests: handler coverage (every schema has a handler and every remote command kind has a
 * method), and the client tables derived from the schemas.
 */
import { describe, expect, expectTypeOf, it } from 'vitest';

import type { ApiEvents, ApiMethods } from '@git-averse/api';
import {
  type createRemoteServices,
  remoteCommandKinds,
  type RemoteCommandKind,
} from '@git-averse/application';
import { FakeClock } from '@git-averse/testing';

import { fakeRemoteServices } from './__fixtures__/fake-services.js';
import { remoteCommandKindMethods } from './method-names.js';
import {
  remoteEventNames,
  remoteMethodNames,
  remoteMethods,
  type RemoteApiServices,
} from './methods.js';
import {
  remoteSchemas,
  type RemoteCoreEvents,
  type RemoteCoreMethods,
  type RemoteEvents,
  type RemoteMethodName,
  type RemoteMethods,
} from './schemas.js';

describe('type tests', () => {
  it('method tables derive from the schemas', () => {
    expectTypeOf<RemoteMethods['remote.add']['params']['name']>().toEqualTypeOf<string>();
    expectTypeOf<RemoteMethods['fetch.run']['params']['depth']>().toEqualTypeOf<
      number | undefined
    >();
    expectTypeOf<
      RemoteMethods['fetch.run']['result']['value']['updates'][number]['kind']
    >().toEqualTypeOf<'created' | 'updated' | 'deleted'>();
    expectTypeOf<RemoteMethods['pull.run']['result']['value']['status']>().toEqualTypeOf<
      'upToDate' | 'fastForward' | 'merged' | 'rebased' | 'conflicts'
    >();
    expectTypeOf<RemoteMethods['credential.respond']['result']>().toEqualTypeOf<null>();
    expectTypeOf<RemoteEvents['credential.requested']['requestId']>().toEqualTypeOf<string>();
    expect(true).toBe(true);
  });

  it('the core tables are the union of the read and remote tables', () => {
    expectTypeOf<RemoteCoreMethods['repos.open']>().toEqualTypeOf<ApiMethods['repos.open']>();
    expectTypeOf<RemoteCoreMethods['push.run']>().toEqualTypeOf<RemoteMethods['push.run']>();
    expectTypeOf<RemoteCoreEvents['repo.changed']>().toEqualTypeOf<ApiEvents['repo.changed']>();
    expect(true).toBe(true);
  });

  it('every remote command kind maps to a method of the table (exhaustive at compile time)', () => {
    expectTypeOf(remoteCommandKindMethods).toExtend<Record<RemoteCommandKind, RemoteMethodName>>();
    expectTypeOf<keyof typeof remoteCommandKindMethods>().toEqualTypeOf<RemoteCommandKind>();
    for (const kind of remoteCommandKinds)
      expect(remoteMethodNames).toContain(remoteCommandKindMethods[kind]);
  });

  it('the group registers a handler for every schema and an event schema for every event', () => {
    const fake = fakeRemoteServices(new FakeClock());
    const group = remoteMethods({
      services: fake.services,
      sessions: { get: () => undefined },
      clock: new FakeClock(),
    });
    expect(Object.keys(group.methods).sort()).toEqual([...remoteMethodNames].sort());
    expect(Object.keys(group.events ?? {}).sort()).toEqual([...remoteEventNames].sort());
    for (const [name, spec] of Object.entries(group.methods)) {
      expect(spec.params, name).toBe(remoteSchemas.methods[name as RemoteMethodName].params);
      expect(spec.result, name).toBe(remoteSchemas.methods[name as RemoteMethodName].result);
    }
  });

  it('the real services satisfy the structural dependency', () => {
    expectTypeOf<ReturnType<typeof createRemoteServices>>().toExtend<RemoteApiServices>();
    expect(true).toBe(true);
  });
});
