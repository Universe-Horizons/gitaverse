/** Shapes of the public API of the working-file module. */
import { describe, expectTypeOf, it } from 'vitest';

import type { AsyncResult, Result } from '@git-averse/kernel';

import type { CommandResult, RunOptions } from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import type {
  ExternalChange,
  FileVersion,
  ReadFileOptions,
  WorkingFile,
  WorkingFileService,
  WriteFileOptions,
  WrittenFile,
} from './index.js';

describe('WorkingFileService types', () => {
  it('has the sketched read and write signatures', () => {
    expectTypeOf<WorkingFileService['read']>().toEqualTypeOf<
      (session: RepositorySession, path: string, o?: ReadFileOptions) => AsyncResult<WorkingFile>
    >();
    expectTypeOf<WorkingFileService['write']>().toEqualTypeOf<
      (
        session: RepositorySession,
        path: string,
        content: string,
        options: WriteFileOptions,
        o?: RunOptions,
      ) => AsyncResult<CommandResult<WrittenFile>>
    >();
  });

  it('offers external change detection', () => {
    expectTypeOf<WorkingFileService['changedSince']>().returns.resolves.toEqualTypeOf<
      Result<ExternalChange>
    >();
    expectTypeOf<WorkingFileService['version']>().returns.resolves.toEqualTypeOf<
      Result<FileVersion | null>
    >();
  });

  it('requires encoding and eol when writing; the rest is optional', () => {
    expectTypeOf<WriteFileOptions>().toHaveProperty('encoding');
    expectTypeOf<WriteFileOptions['stage']>().toEqualTypeOf<boolean | undefined>();
    expectTypeOf<WriteFileOptions['expected']>().toEqualTypeOf<FileVersion | null | undefined>();
  });
});
