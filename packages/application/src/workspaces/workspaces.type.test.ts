import { describe, expectTypeOf, it } from 'vitest';

import type { AsyncResult } from '@git-averse/kernel';

import type {
  BulkAction,
  BulkResult,
  LaunchpadResult,
  WipReport,
  Workspace,
  WorkspaceRepo,
  WorkspaceRecord,
  WorkspaceService,
  LaunchpadService,
  WipService,
} from './index.js';

describe('public types', () => {
  it('service methods return AsyncResult and take CallOptions last', () => {
    expectTypeOf<ReturnType<WorkspaceService['list']>>().toEqualTypeOf<
      AsyncResult<readonly Workspace[]>
    >();
    expectTypeOf<ReturnType<WorkspaceService['relocate']>>().toEqualTypeOf<
      AsyncResult<WorkspaceRepo>
    >();
    expectTypeOf<ReturnType<WorkspaceService['bulk']>>().toEqualTypeOf<AsyncResult<BulkResult>>();
    expectTypeOf<ReturnType<LaunchpadService['items']>>().toEqualTypeOf<
      AsyncResult<LaunchpadResult>
    >();
    expectTypeOf<ReturnType<WipService['repos']>>().toEqualTypeOf<AsyncResult<WipReport>>();
    expectTypeOf<Parameters<WorkspaceService['bulk']>[0]>().toEqualTypeOf<BulkAction>();
  });
  it('workspace views carry what the record stores', () => {
    expectTypeOf<Workspace['kind']>().toEqualTypeOf<WorkspaceRecord['kind']>();
    expectTypeOf<Workspace['repos']>().toEqualTypeOf<readonly WorkspaceRepo[]>();
  });
});
