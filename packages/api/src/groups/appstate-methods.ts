/**
 * The app-state method group: `appstate.get` / `appstate.set` per key (recents, favourites,
 * open tabs, per-repository UI state) and the `appstate.changed` event.
 */
import type { AppStateService, PerRepoUiState } from '@git-averse/application';
import { ok, type Release } from '@git-averse/kernel';

import { defineMethod, type EventSink, type TypedMethodGroup } from '../method-group.js';
import { schemas, type ApiMethods } from '../schemas/methods.js';

import { toFilters } from './conversions.js';

/** Collaborators of {@link appStateMethods}. */
export interface AppStateDeps {
  readonly appState: Pick<AppStateService, 'events' | 'recents' | 'favourites' | 'tabs' | 'repoUi'>;
}

/** Names of the app-state group's methods. */
export const appStateMethodNames = ['appstate.get', 'appstate.set'] as const;
export type AppStateMethodName = (typeof appStateMethodNames)[number];

type RepoUiDto = Extract<ApiMethods['appstate.get']['result'], { key: 'repoUi' }>['value'];

function repoUiDto(s: PerRepoUiState): RepoUiDto {
  return {
    graphColumns: s.graphColumns.map((c) => ({ ...c })),
    hiddenRefs: s.hiddenRefs.slice(),
    soloedRefs: s.soloedRefs.slice(),
    filters: {
      ...s.filters,
      hidden: s.filters.hidden.slice(),
      soloed: s.filters.soloed.slice(),
      authors: s.filters.authors?.slice(),
    },
    initialCommitLimit: s.initialCommitLimit,
  };
}

/** The app-state method group (writes go through `AppStateService`, which validates). */
export function appStateMethods(deps: AppStateDeps): TypedMethodGroup<AppStateMethodName> {
  const { appState } = deps;
  const m = schemas.methods;
  const methods = {
    'appstate.get': defineMethod(m['appstate.get'], (_ctx, p) => {
      switch (p.key) {
        case 'recents':
          return Promise.resolve(
            ok({ key: 'recents' as const, value: appState.recents.list().map((r) => ({ ...r })) }),
          );
        case 'favourites':
          return Promise.resolve(
            ok({
              key: 'favourites' as const,
              value: appState.favourites.list().map((f) => ({ ...f })),
            }),
          );
        case 'tabs':
          return Promise.resolve(
            ok({ key: 'tabs' as const, value: appState.tabs.list().map((t) => ({ ...t })) }),
          );
        case 'repoUi':
          return Promise.resolve(
            ok({
              key: 'repoUi' as const,
              repoKey: p.repoKey,
              value: repoUiDto(appState.repoUi.get(p.repoKey)),
            }),
          );
      }
    }),

    'appstate.set': defineMethod(m['appstate.set'], async (ctx, p) => {
      const o = ctx.options;
      let r;
      if (p.key === 'recents') {
        if (p.op === 'touch') r = await appState.recents.touch(p.path, p.alias, o);
        else if (p.op === 'remove') r = await appState.recents.remove(p.path, o);
        else r = await appState.recents.markMissing(p.path, o);
      } else if (p.key === 'favourites') {
        r =
          p.op === 'add'
            ? await appState.favourites.add(p.path, o)
            : await appState.favourites.remove(p.path, o);
      } else if (p.key === 'tabs') {
        r = await appState.tabs.set(p.tabs, o);
      } else {
        const { filters, ...rest } = p.patch;
        const patch: { -readonly [K in keyof PerRepoUiState]?: PerRepoUiState[K] } = {};
        if (rest.graphColumns !== undefined) patch.graphColumns = rest.graphColumns;
        if (rest.hiddenRefs !== undefined) patch.hiddenRefs = rest.hiddenRefs;
        if (rest.soloedRefs !== undefined) patch.soloedRefs = rest.soloedRefs;
        if (rest.initialCommitLimit !== undefined) {
          patch.initialCommitLimit = rest.initialCommitLimit;
        }
        if (filters !== undefined) {
          const f = toFilters(filters);
          if (!f.ok) return f;
          patch.filters = f.value;
        }
        r = await appState.repoUi.update(p.repoKey, patch, o);
      }
      return r.ok ? ok(null) : r;
    }),
  };

  const start = (sink: EventSink): Release =>
    appState.events.on('appstate.changed', (e) => {
      sink.emit('appstate.changed', { keys: [...e.keys] });
    });

  return {
    name: 'appstate',
    methods,
    events: { 'appstate.changed': schemas.events['appstate.changed'] },
    start,
  };
}
