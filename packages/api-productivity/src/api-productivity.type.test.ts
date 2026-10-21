/**
 * Type tests: handler coverage (every schema has a handler, every event an event schema), the
 * client tables derived from the schemas, and the real services satisfying the structural
 * dependencies of the group.
 */
import { describe, expect, expectTypeOf, it } from 'vitest';

import type { ApiEvents, ApiMethods } from '@git-averse/api';
import type {
  AuthorIndex,
  LaunchpadService,
  NotificationService,
  ProfileService,
  SearchIndex,
  SettingsService,
  TerminalService,
  WipService,
  WorkingFileService,
  WorkspaceService,
} from '@git-averse/application';

import { type FakeBlame } from './__fixtures__/fakes.js';
import { eventNames } from './__fixtures__/unit-rig.js';
import {
  productivitySchemas,
  type ProductivityCoreEvents,
  type ProductivityCoreMethods,
  type ProductivityEvents,
  type ProductivityMethodName,
  type ProductivityMethods,
} from './schemas.js';

import {
  productivityEventNames,
  productivityMethodNames,
  productivityMethods,
  type BlameApiPort,
  type ProductivityServices,
} from './index.js';

describe('type tests', () => {
  it('method tables derive from the schemas', () => {
    expectTypeOf<ProductivityMethods['blame.file']['params']['rev']>().toEqualTypeOf<string>();
    expectTypeOf<
      ProductivityMethods['blame.file']['result']['truncated']
    >().toEqualTypeOf<boolean>();
    expectTypeOf<ProductivityMethods['terminal.write']['params']['data']>().toEqualTypeOf<
      string | Uint8Array
    >();
    expectTypeOf<ProductivityMethods['terminal.replay']['result']['data']>().toExtend<Uint8Array>();
    expectTypeOf<ProductivityMethods['files.write']['params']['eol']>().toEqualTypeOf<
      'lf' | 'crlf' | 'keep'
    >();
    expectTypeOf<ProductivityMethods['files.write']['params']['expected']>().toEqualTypeOf<
      { mtimeMs: number; size: number } | null | undefined
    >();
    expectTypeOf<ProductivityMethods['settings.get']['result']['origin']>().toEqualTypeOf<
      'default' | 'app' | 'profile' | 'repo'
    >();
    expectTypeOf<ProductivityEvents['terminal.data']['data']>().toExtend<Uint8Array>();
    expectTypeOf<ProductivityEvents['terminal.data']['offset']>().toEqualTypeOf<number>();
    expect(true).toBe(true);
  });

  it('the core tables are the union of the read and productivity tables', () => {
    expectTypeOf<ProductivityCoreMethods['repos.open']>().toEqualTypeOf<ApiMethods['repos.open']>();
    expectTypeOf<ProductivityCoreMethods['blame.file']>().toEqualTypeOf<
      ProductivityMethods['blame.file']
    >();
    expectTypeOf<ProductivityCoreEvents['repo.changed']>().toEqualTypeOf<
      ApiEvents['repo.changed']
    >();
    expect(true).toBe(true);
  });

  it('no method or event name collides with the read group', () => {
    type Clash = Extract<keyof ApiMethods, ProductivityMethodName>;
    expectTypeOf<Clash>().toEqualTypeOf<never>();
    type EventClash = Extract<keyof ApiEvents, keyof ProductivityEvents>;
    expectTypeOf<EventClash>().toEqualTypeOf<never>();
    expect(true).toBe(true);
  });

  it('the group registers a handler for every schema and an event schema for every event', () => {
    const group = productivityMethods({
      services: {},
      sessions: {
        get: () => undefined,
        list: () => [],
        events: { on: () => ({ release: () => undefined }) } as never,
      },
    });
    expect(Object.keys(group.methods).sort()).toEqual([...productivityMethodNames].sort());
    expect(Object.keys(group.events ?? {}).sort()).toEqual([...productivityEventNames].sort());
    for (const [name, spec] of Object.entries(group.methods)) {
      expect(spec.params, name).toBe(
        productivitySchemas.methods[name as ProductivityMethodName].params,
      );
      expect(spec.result, name).toBe(
        productivitySchemas.methods[name as ProductivityMethodName].result,
      );
    }
    expect(group.name).toBe('productivity');
  });

  it('the client helper subscribes to every event of the group', () => {
    expect([...eventNames].sort()).toEqual([...productivityEventNames].sort());
  });

  it('the real services satisfy the structural dependencies', () => {
    expectTypeOf<SearchIndex>().toExtend<NonNullable<ProductivityServices['search']>>();
    expectTypeOf<AuthorIndex>().toExtend<NonNullable<ProductivityServices['authors']>>();
    expectTypeOf<SettingsService>().toExtend<NonNullable<ProductivityServices['settings']>>();
    expectTypeOf<ProfileService>().toExtend<NonNullable<ProductivityServices['profiles']>>();
    expectTypeOf<WorkspaceService>().toExtend<NonNullable<ProductivityServices['workspaces']>>();
    expectTypeOf<LaunchpadService>().toExtend<NonNullable<ProductivityServices['launchpad']>>();
    expectTypeOf<WipService>().toExtend<NonNullable<ProductivityServices['wip']>>();
    expectTypeOf<WorkingFileService>().toExtend<NonNullable<ProductivityServices['files']>>();
    expectTypeOf<TerminalService>().toExtend<NonNullable<ProductivityServices['terminal']>>();
    expectTypeOf<NotificationService>().toExtend<
      NonNullable<ProductivityServices['notifications']>
    >();
    expectTypeOf<FakeBlame>().toExtend<BlameApiPort>();
    expect(true).toBe(true);
  });

  it('every method name is a distinct dotted name in a feature namespace', () => {
    const prefixes = new Set(productivityMethodNames.map((n) => n.split('.')[0]));
    expect([...prefixes].sort()).toEqual([
      'authors',
      'blame',
      'files',
      'keybindings',
      'launchpad',
      'notifications',
      'profiles',
      'search',
      'settings',
      'terminal',
      'themes',
      'wip',
      'workspaces',
    ]);
    expect(new Set(productivityMethodNames).size).toBe(productivityMethodNames.length);
  });
});
