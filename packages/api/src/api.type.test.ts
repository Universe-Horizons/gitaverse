/**
 * Type tests: every `ApiMethods` key has a schema and a handler in exactly one group, and the
 * DTO types are `z.infer` of the schemas.
 */
import { describe, expect, expectTypeOf, it } from 'vitest';
import type { z } from 'zod';

import type { AppStateService, RepositoryRegistry } from '@git-averse/application';
import type { Result } from '@git-averse/kernel';
import { EventBus } from '@git-averse/kernel';
import { RecordingLogger } from '@git-averse/testing';

import type { ApiClient } from './client.js';
import { dto } from './dto.js';
import {
  appStateMethods,
  appStateMethodNames,
  type AppStateMethodName,
} from './groups/appstate-methods.js';
import {
  type readEventNames,
  readMethods,
  readMethodNames,
  type ReadMethodName,
} from './groups/read-methods.js';
import type {
  blobSchema,
  commitDetailsSchema,
  commitSchema,
  diffSchema,
  errorDtoSchema,
  fileDiffSchema,
  graphHandleSchema,
  graphRowsSchema,
  refSchema,
  refsViewSchema,
  statusSchema,
  BlobDto,
  CommitDetailsDto,
  CommitDto,
  DiffDto,
  ErrorDto,
  FileDiffDto,
  GraphHandleDto,
  GraphRowsDto,
  RefDto,
  RefsViewDto,
  StatusDto,
} from './schemas/common.js';
import {
  schemas,
  type ApiEventName,
  type ApiEvents,
  type ApiMethodName,
  type ApiMethods,
} from './schemas/methods.js';

describe('schema / handler coverage', () => {
  it('the groups together implement exactly the ApiMethods keys (compile time)', () => {
    expectTypeOf<ReadMethodName | AppStateMethodName>().toEqualTypeOf<ApiMethodName>();
    expectTypeOf<Extract<ReadMethodName, AppStateMethodName>>().toBeNever();
    expectTypeOf<
      (typeof readEventNames)[number] | 'appstate.changed'
    >().toEqualTypeOf<ApiEventName>();
  });

  it('the groups together implement exactly the schema keys (run time) with the same schemas', () => {
    const registry = {
      events: new EventBus(),
      open: () => Promise.reject(new Error('unused')),
      get: () => undefined,
      close: () => Promise.resolve(),
      list: () => [],
    } as unknown as RepositoryRegistry;
    // The type tests never call the app-state service.
    const appState = { events: new EventBus() } as unknown as AppStateService;
    const clock = { now: () => 0, setTimeout: () => ({ release: () => undefined }) };
    const read = readMethods({
      registry,
      clock,
      logger: new RecordingLogger(),
      app: { version: '1' },
    });
    const app = appStateMethods({ appState });
    const names = [...Object.keys(read.methods), ...Object.keys(app.methods)].sort();
    expect(names).toEqual(Object.keys(schemas.methods).sort());
    expect(names).toEqual([...readMethodNames, ...appStateMethodNames].sort());
    for (const group of [read, app]) {
      for (const [name, spec] of Object.entries(group.methods)) {
        const schema = schemas.methods[name as ApiMethodName];
        expect(spec.params, name).toBe(schema.params);
        expect(spec.result, name).toBe(schema.result);
      }
    }
    const events = [...Object.keys(read.events ?? {}), ...Object.keys(app.events ?? {})].sort();
    expect(events).toEqual(Object.keys(schemas.events).sort());
  });
});

describe('DTO types are z.infer of the schemas', () => {
  it('named DTO types', () => {
    expectTypeOf<CommitDto>().toEqualTypeOf<z.infer<typeof commitSchema>>();
    expectTypeOf<RefDto>().toEqualTypeOf<z.infer<typeof refSchema>>();
    expectTypeOf<RefsViewDto>().toEqualTypeOf<z.infer<typeof refsViewSchema>>();
    expectTypeOf<StatusDto>().toEqualTypeOf<z.infer<typeof statusSchema>>();
    expectTypeOf<DiffDto>().toEqualTypeOf<z.infer<typeof diffSchema>>();
    expectTypeOf<FileDiffDto>().toEqualTypeOf<z.infer<typeof fileDiffSchema>>();
    expectTypeOf<BlobDto>().toEqualTypeOf<z.infer<typeof blobSchema>>();
    expectTypeOf<GraphRowsDto>().toEqualTypeOf<z.infer<typeof graphRowsSchema>>();
    expectTypeOf<GraphHandleDto>().toEqualTypeOf<z.infer<typeof graphHandleSchema>>();
    expectTypeOf<CommitDetailsDto>().toEqualTypeOf<z.infer<typeof commitDetailsSchema>>();
    expectTypeOf<ErrorDto>().toEqualTypeOf<z.infer<typeof errorDtoSchema>>();
  });

  it('mappers return the DTO types and methods answer them', () => {
    expectTypeOf(dto.commit).returns.toEqualTypeOf<CommitDto>();
    expectTypeOf(dto.ref).returns.toEqualTypeOf<RefDto>();
    expectTypeOf(dto.status).returns.toEqualTypeOf<StatusDto>();
    expectTypeOf(dto.diff).returns.toEqualTypeOf<DiffDto>();
    expectTypeOf(dto.fileDiff).returns.toEqualTypeOf<FileDiffDto>();
    expectTypeOf(dto.blob).returns.toEqualTypeOf<BlobDto>();
    expectTypeOf(dto.graphRows).returns.toEqualTypeOf<GraphRowsDto>();
    expectTypeOf(dto.error).returns.toEqualTypeOf<ErrorDto>();
    expectTypeOf<ApiMethods['status.get']['result']>().toEqualTypeOf<StatusDto>();
    expectTypeOf<ApiMethods['graph.rows']['result']>().toEqualTypeOf<GraphRowsDto>();
    expectTypeOf<ApiMethods['commit.details']['result']>().toEqualTypeOf<CommitDetailsDto>();
    expectTypeOf<ApiMethods['blob.read']['result']>().toEqualTypeOf<BlobDto>();
    expectTypeOf<ApiMethods['graph.open']['result']>().toEqualTypeOf<GraphHandleDto>();
  });

  it('params and events are inferred from the schemas', () => {
    expectTypeOf<ApiMethods['graph.rows']['params']>().toEqualTypeOf<{
      handle: string;
      from: number;
      to: number;
    }>();
    expectTypeOf<ApiMethods['repos.close']['result']>().toEqualTypeOf<null>();
    expectTypeOf<ApiEvents['repo.changed']>().toEqualTypeOf<
      z.infer<(typeof schemas.events)['repo.changed']>
    >();
  });
});

describe('ApiClient typing', () => {
  it('call is keyed by method name with typed params and result', () => {
    type Call = ApiClient['call'];
    expectTypeOf<Parameters<Call>[0]>().toEqualTypeOf<ApiMethodName>();
    // Compile-time only: the function is never called.
    const call = (() => Promise.resolve()) as unknown as ApiClient['call'];
    if (Math.max(0, 1) < 0) {
      expectTypeOf(call('graph.rows', { handle: 'h', from: 0, to: 1 })).toEqualTypeOf<
        Promise<Result<GraphRowsDto, ErrorDto>>
      >();
      // @ts-expect-error unknown method
      void call('graph.nope', {});
      // @ts-expect-error wrong parameter type
      void call('graph.rows', { handle: 1, from: 0, to: 1 });
    }
  });

  it('on is keyed by event name with typed payloads', () => {
    // Compile-time only: the function is never called.
    const on = (() => undefined) as unknown as ApiClient['on'];
    if (Math.max(0, 1) < 0) {
      on('repo.changed', (e) => {
        expectTypeOf(e.repoId).toBeString();
      });
      // @ts-expect-error unknown event
      on('repo.exploded', () => undefined);
    }
  });
});
