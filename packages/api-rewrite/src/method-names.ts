import type { RewriteCommandKind } from '@git-averse/application';

import type { RewriteMethodName } from './schemas.js';

/**
 * The dedicated method that runs each rewrite command kind that the group exposes, or `null`
 * for the kinds another group owns (Gitflow belongs to the productivity group). Exhaustive over
 * `RewriteCommandKind`: adding a kind to the application module without deciding here is a type
 * error.
 *
 * `rewrite.continue` / `rewrite.skip` / `rewrite.abort` are reachable through the `operation.*`
 * methods; `merge.fastForward` and `merge.squash` have their own.
 */
export const rewriteCommandKindMethods = {
  merge: 'merge.run',
  'merge.fastForward': 'merge.fastForward',
  'merge.squash': 'merge.squash',
  rebase: 'rebase.run',
  cherryPick: 'cherryPick.run',
  'rewrite.continue': 'operation.continue',
  'rewrite.skip': 'operation.skip',
  'rewrite.abort': 'operation.abort',
  'conflict.takeSide': 'conflicts.takeSide',
  'conflict.resolve': 'conflicts.resolve',
  'conflict.markResolved': 'conflicts.markResolved',
  'gitflow.init': null,
  'gitflow.start': null,
  'gitflow.finish': null,
} as const satisfies Record<RewriteCommandKind, RewriteMethodName | null>;
