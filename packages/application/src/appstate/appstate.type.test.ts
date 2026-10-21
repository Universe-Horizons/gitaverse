/** Type-level tests (T layer): the zod-inferred types are the exported public types. */
import { describe, expectTypeOf, it } from 'vitest';
import type { z } from 'zod';

import type { GraphFilters } from '@git-averse/domain';

import type {
  FavouriteRepo,
  GraphColumn,
  OpenTab,
  PerRepoUiState,
  RecentRepo,
  favouriteRepoSchema,
  graphColumnSchema,
  openTabSchema,
  perRepoUiStateSchema,
  recentRepoSchema,
  appStateSchemas,
  AppStateService,
} from './index.js';

describe('app-state types', () => {
  it('z.infer of the entity schemas equals the exported types', () => {
    expectTypeOf<z.infer<typeof recentRepoSchema>>().toEqualTypeOf<RecentRepo>();
    expectTypeOf<z.infer<typeof favouriteRepoSchema>>().toEqualTypeOf<FavouriteRepo>();
    expectTypeOf<z.infer<typeof openTabSchema>>().toEqualTypeOf<OpenTab>();
    expectTypeOf<z.infer<typeof graphColumnSchema>>().toEqualTypeOf<GraphColumn>();
    expectTypeOf<z.infer<typeof perRepoUiStateSchema>>().toEqualTypeOf<PerRepoUiState>();
  });
  it('document schemas contain the entity types', () => {
    expectTypeOf<z.infer<typeof appStateSchemas.recents>['items']>().toEqualTypeOf<
      readonly RecentRepo[]
    >();
    expectTypeOf<z.infer<typeof appStateSchemas.tabs>['items']>().toEqualTypeOf<
      readonly OpenTab[]
    >();
    expectTypeOf<z.infer<typeof appStateSchemas.favourites>['items']>().toEqualTypeOf<
      readonly FavouriteRepo[]
    >();
  });
  it('PerRepoUiState uses the domain GraphFilters and readonly lists', () => {
    expectTypeOf<PerRepoUiState['filters']>().toEqualTypeOf<GraphFilters>();
    expectTypeOf<PerRepoUiState['graphColumns']>().toEqualTypeOf<readonly GraphColumn[]>();
    expectTypeOf<PerRepoUiState['hiddenRefs']>().toEqualTypeOf<readonly string[]>();
    expectTypeOf<PerRepoUiState['soloedRefs']>().toEqualTypeOf<readonly string[]>();
    expectTypeOf<PerRepoUiState['initialCommitLimit']>().toEqualTypeOf<number>();
  });
  it('OpenTab has the specified fields', () => {
    expectTypeOf<OpenTab>().toHaveProperty('repoPath').toEqualTypeOf<string>();
    expectTypeOf<OpenTab>().toHaveProperty('order').toEqualTypeOf<number>();
    expectTypeOf<OpenTab['alias']>().toEqualTypeOf<string | undefined>();
    expectTypeOf<OpenTab['worktreeGroup']>().toEqualTypeOf<string | undefined>();
  });
  it('the service exposes the specified surface', () => {
    expectTypeOf<AppStateService['events']>().toHaveProperty('on');
    expectTypeOf<AppStateService['repoUi']['update']>()
      .parameter(1)
      .toEqualTypeOf<Partial<PerRepoUiState>>();
    expectTypeOf<AppStateService['tabs']['set']>().parameter(0).toEqualTypeOf<readonly OpenTab[]>();
    expectTypeOf<ReturnType<AppStateService['recents']['list']>>().toEqualTypeOf<
      readonly RecentRepo[]
    >();
  });
});
