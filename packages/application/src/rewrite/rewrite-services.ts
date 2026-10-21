/** Wiring of every rewrite service to one executor (what `api-rewrite` takes). */
import type { TimerSource } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { CommandExecutor, UndoJournal } from '../commands/index.js';

import type { RewritePortsSource } from './ports.js';
import { ConflictPreventionService } from './services/conflict-prevention.js';
import { ConflictService } from './services/conflicts.js';
import { GitflowService } from './services/gitflow.js';
import { MergeService, SquashMergeService } from './services/merge.js';
import { OperationStateService } from './services/operation-state.js';
import { CherryPickService, RebaseService } from './services/rebase.js';
import { RewriteUndoService } from './services/undo.js';

/** Collaborators of {@link createRewriteServices}. */
export interface RewriteServicesDeps {
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  /** Where the rewrite ports come from for reads (default: the session's engine). */
  readonly ports?: RewritePortsSource;
  /** Reads conflicted files (`ConflictService.parse`). */
  readonly fs?: FileSystemPort;
  /** Debounce timers of `ConflictPreventionService.attach`. */
  readonly clock?: TimerSource;
}

/** Every rewrite service. */
export interface RewriteServices {
  readonly merge: MergeService;
  readonly squashMerge: SquashMergeService;
  readonly rebase: RebaseService;
  readonly cherryPick: CherryPickService;
  readonly conflicts: ConflictService;
  readonly operationState: OperationStateService;
  readonly conflictPrevention: ConflictPreventionService;
  readonly gitflow: GitflowService;
  readonly undo: RewriteUndoService;
}

/** Builds every rewrite service over one executor (register `createRewriteHandlers` in it). */
export function createRewriteServices(deps: RewriteServicesDeps): RewriteServices {
  const base = {
    executor: deps.executor,
    ...(deps.ports === undefined ? {} : { ports: deps.ports }),
    ...(deps.fs === undefined ? {} : { fs: deps.fs }),
  };
  return {
    merge: new MergeService(base),
    squashMerge: new SquashMergeService(base),
    rebase: new RebaseService(base),
    cherryPick: new CherryPickService(base),
    conflicts: new ConflictService(base),
    operationState: new OperationStateService(base),
    conflictPrevention: new ConflictPreventionService({
      ...base,
      ...(deps.clock === undefined ? {} : { clock: deps.clock }),
    }),
    gitflow: new GitflowService(base),
    undo: new RewriteUndoService({ executor: deps.executor, journal: deps.journal }),
  };
}
