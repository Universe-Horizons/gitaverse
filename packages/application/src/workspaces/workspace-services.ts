/** Wires the workspace services over their shared collaborators. */
import type { CallOptions } from '@git-averse/kernel';

import { StatusService } from '../queries/index.js';

import { InboxService, type InboxServiceDeps } from './inbox-service.js';
import { WipService, type WipServiceDeps } from './wip-service.js';
import { WorkspaceService, type WorkspaceServiceDeps } from './workspace-service.js';

/** Collaborators of {@link createWorkspaceServices}. */
export interface WorkspaceServicesDeps extends WorkspaceServiceDeps {
  readonly sessions: NonNullable<WorkspaceServiceDeps['sessions']>;
  /** Shared status reader (default: a new `StatusService`). */
  readonly status?: WipServiceDeps['status'];
  readonly pullRequests: InboxServiceDeps['pullRequests'];
  readonly issues: InboxServiceDeps['issues'];
}

/** The bound services. */
export interface WorkspaceServices {
  readonly workspaces: WorkspaceService;
  readonly inbox: InboxService;
  readonly wip: WipService;
  /** Loads the stored workspaces. */
  load(o?: CallOptions): ReturnType<WorkspaceService['load']>;
  dispose(): void;
}

/** Builds the workspace, inbox and WIP services. */
export function createWorkspaceServices(deps: WorkspaceServicesDeps): WorkspaceServices {
  const status = deps.status ?? new StatusService();
  const workspaces = new WorkspaceService(deps);
  const common = {
    workspaces,
    sessions: deps.sessions,
    fs: deps.fs,
    status,
    ...(deps.concurrency === undefined ? {} : { concurrency: deps.concurrency }),
  };
  return {
    workspaces,
    wip: new WipService(common),
    inbox: new InboxService({
      ...common,
      pullRequests: deps.pullRequests,
      issues: deps.issues,
    }),
    load: (o) => workspaces.load(o),
    dispose: () => {
      workspaces.dispose();
    },
  };
}
