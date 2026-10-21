/**
 * Type tests: the client tables derived from the schemas have the expected shapes, and the maps
 * from command kinds to methods and schemas are exhaustive.
 */
import { describe, expect, expectTypeOf, it } from 'vitest';
import type { z } from 'zod';

import type { ApiMethods } from '@git-averse/api';
import { commandKinds, type CommandKind } from '@git-averse/application';

import { commandKindMethods } from './method-names.js';
import { localMethodNames } from './methods.js';
import {
  localSchemas,
  type CommandResultDto,
  type CoreEvents,
  type CoreMethods,
  type LocalEvents,
  type LocalMethodName,
  type LocalMethods,
} from './schemas.js';

describe('type tests', () => {
  it('method tables derive from the schemas', () => {
    expectTypeOf<LocalMethods['commit.create']['params']['message']>().toEqualTypeOf<string>();
    expectTypeOf<LocalMethods['commit.create']['result']>().toEqualTypeOf<CommandResultDto>();
    expectTypeOf<
      LocalMethods['stash.list']['result']['stashes'][number]['index']
    >().toEqualTypeOf<number>();
    expectTypeOf<LocalMethods['branch.checkout']['params']['policy']>().toEqualTypeOf<
      'refuse' | 'autostash' | 'force' | undefined
    >();
    expectTypeOf<LocalMethods['commands.cancel']['result']>().toEqualTypeOf<null>();
    expectTypeOf<LocalMethods['signing.status']['result']['format']>().toEqualTypeOf<
      'openpgp' | 'ssh' | 'x509' | 'unknown'
    >();
    expect(true).toBe(true);
  });

  it('the core tables are the union of the read and local tables', () => {
    expectTypeOf<CoreMethods['repos.open']>().toEqualTypeOf<ApiMethods['repos.open']>();
    expectTypeOf<CoreMethods['undo.undo']>().toEqualTypeOf<LocalMethods['undo.undo']>();
    expectTypeOf<CoreEvents['op.started']['opId']>().toEqualTypeOf<string>();
    expectTypeOf<LocalEvents['op.finished']['result']>().toEqualTypeOf<
      'ok' | 'error' | 'cancelled'
    >();
    expect(true).toBe(true);
  });

  it('every command kind maps to a method of the table (exhaustive at compile time)', () => {
    expectTypeOf(commandKindMethods).toExtend<Record<CommandKind, LocalMethodName>>();
    expectTypeOf<keyof typeof commandKindMethods>().toEqualTypeOf<CommandKind>();
    for (const kind of commandKinds) expect(localMethodNames).toContain(commandKindMethods[kind]);
  });

  it('a command schema exists for every kind', () => {
    expectTypeOf(localSchemas.commands).toExtend<Readonly<Record<CommandKind, z.ZodTypeAny>>>();
    expect(Object.keys(localSchemas.commands)).toHaveLength(commandKinds.length);
  });
});
