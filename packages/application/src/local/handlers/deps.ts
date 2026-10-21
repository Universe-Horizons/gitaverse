/** Collaborators the local command handlers need besides the command context. */
import type { FileSystemPort } from '@git-averse/ports';

import type { PublishedStateService } from '../../queries/index.js';

/** Dependencies of {@link localHandlers}. */
export interface LocalHandlerDeps {
  /** Reads and writes ignore files (`.gitignore`, `.git/info/exclude`). */
  readonly fs: FileSystemPort;
  /** Published-commit check for the amend/reset warnings (default: a new service). */
  readonly published?: PublishedStateService;
}
