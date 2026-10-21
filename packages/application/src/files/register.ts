/** Registration of the working-file command handlers. */
import type { Release } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { CommandHandler, CommandRegistry } from '../commands/index.js';

import { asCommandHandler, fileWriteHandler } from './handler.js';

/** Dependencies of {@link workingFileHandlers}. */
export interface WorkingFileHandlerDeps {
  readonly fs: FileSystemPort;
  /** Largest file written or overwritten, in bytes (default 16 MiB). */
  readonly maxFileBytes?: number;
}

/** The handlers of this module (`file.write`), ready for a `CommandRegistry`. */
export function workingFileHandlers(deps: WorkingFileHandlerDeps): readonly CommandHandler[] {
  return [asCommandHandler(fileWriteHandler(deps))];
}

/**
 * Registers the handlers; the returned `Release` unregisters them.
 * Registering twice on one registry is a defect (the registry throws).
 */
export function registerWorkingFileHandlers(
  registry: CommandRegistry,
  deps: WorkingFileHandlerDeps,
): Release {
  const releases = workingFileHandlers(deps).map((h) => registry.register(h));
  return {
    release: () => {
      for (const r of releases) r.release();
    },
  };
}
