/** `createLocalServices`: every local facade wired to one executor (for the API method group). */
import type { EnvPort, FileSystemPort } from '@git-averse/ports';

import type { CommandExecutor } from '../commands/index.js';

import { InitService, type InitServiceDeps } from './init-service.js';
import {
  BranchService,
  CommitService,
  HistorySafetyService,
  HooksService,
  IgnoreService,
  StagingService,
  StashService,
  SubmoduleService,
  TagService,
  WorktreeService,
} from './services.js';

/** The local facades. */
export interface LocalServices {
  readonly staging: StagingService;
  readonly commit: CommitService;
  readonly branch: BranchService;
  readonly tag: TagService;
  readonly stash: StashService;
  readonly history: HistorySafetyService;
  readonly worktree: WorktreeService;
  readonly submodule: SubmoduleService;
  readonly ignore: IgnoreService;
  readonly init: InitService;
  readonly hooks: HooksService;
}

/** Dependencies of {@link createLocalServices}. */
export interface LocalServicesDeps {
  readonly executor: CommandExecutor;
  readonly fs: FileSystemPort;
  readonly env?: EnvPort;
  readonly init: Omit<InitServiceDeps, 'fs'>;
}

/** Builds every local facade over one executor. */
export function createLocalServices(deps: LocalServicesDeps): LocalServices {
  const base = { executor: deps.executor };
  return {
    staging: new StagingService(base),
    commit: new CommitService({
      ...base,
      fs: deps.fs,
      ...(deps.env === undefined ? {} : { env: deps.env }),
    }),
    branch: new BranchService(base),
    tag: new TagService(base),
    stash: new StashService(base),
    history: new HistorySafetyService(base),
    worktree: new WorktreeService(base),
    submodule: new SubmoduleService(base),
    ignore: new IgnoreService(base),
    init: new InitService({ ...deps.init, fs: deps.fs }),
    hooks: new HooksService(base),
  };
}
