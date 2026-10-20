/**
 * Specifications passed to the read ports (Specification pattern): plain immutable data that an
 * engine translates into git arguments. Engines validate them and return `InvalidArgument`
 * rather than guessing.
 */
import type { Oid, Revspec } from '@git-averse/domain';

/** Pathspec magic (`:(literal)`, `:(glob)`, `:(exclude)`, `:(top)`, `:(icase)`). */
export type PathspecMagic = 'literal' | 'glob' | 'exclude' | 'top' | 'icase';

/**
 * A pathspec. Without `magic` it is matched literally (engines pass `--literal-pathspecs` or
 * `:(literal)`), so user paths never act as patterns. Engines always place pathspecs after
 * `--`, so a `path` starting with `-` is data, not an option.
 */
export interface Pathspec {
  /** Relative to the worktree root, forward slashes, non-empty (`.` selects everything). */
  readonly path: string;
  readonly magic?: PathspecMagic;
}

/** Commit ordering of a graph walk: `--topo-order` or `--date-order`. */
export type GraphOrder = 'topo' | 'date';

/** Which commits a graph stream yields (`git log` revision walk). */
export interface GraphQuery {
  /** Tips to walk from (empty: nothing). */
  readonly include: readonly Revspec[];
  /** Commits whose ancestors are excluded (`^rev`). */
  readonly exclude: readonly Revspec[];
  readonly order: GraphOrder;
  readonly limit?: number;
  readonly skip?: number;
  readonly paths?: readonly Pathspec[];
  readonly firstParent?: boolean;
  /** Unix seconds, inclusive (`--since`). */
  readonly since?: number;
  /** Unix seconds, inclusive (`--until`). */
  readonly until?: number;
  /** Author patterns (`--author`, ORed). */
  readonly authors?: readonly string[];
}

/** Which commit fields a text search looks in. */
export type CommitTextField = 'message' | 'author' | 'committer';

/** A commit search (`git log`/`rev-list` with `--grep`, `--author`, `-S`, `-G`, paths, dates). */
export interface CommitQuery {
  /** Text to find; fixed string unless `grepRegex`. */
  readonly text?: string;
  /** Fields `text` is matched against (default: message). */
  readonly textIn?: readonly CommitTextField[];
  /** Content search: `-S<text>`, or `-G<text>` when `regex`. */
  readonly pickaxe?: { readonly text: string; readonly regex?: boolean };
  /** Treat `text` as an extended regular expression. */
  readonly grepRegex?: boolean;
  readonly authors?: readonly string[];
  readonly paths?: readonly Pathspec[];
  /** Unix seconds. */
  readonly since?: number;
  /** Unix seconds. */
  readonly until?: number;
  /** Where to search (default: HEAD); `'all'` is `--all`. */
  readonly refs?: readonly Revspec[] | 'all';
  readonly limit?: number;
  readonly skip?: number;
  /** Hexadecimal prefix of an object id (matched against commit ids). */
  readonly shaPrefix?: string;
}

/**
 * What a diff compares.
 *
 * - `worktree`: index → worktree (unstaged changes)
 * - `index`: HEAD → index (staged changes)
 * - `head`: HEAD → worktree
 * - `commit`: a commit against its first parent (default), a given parent, or every parent
 *   (`'all'`, a combined diff for merges)
 * - `range`: `from` → `to`
 * - `stash`: a stash entry against its base
 * - `commitVsWorktree`: a commit → the worktree
 */
export type DiffSpec =
  | { readonly kind: 'worktree' }
  | { readonly kind: 'index' }
  | { readonly kind: 'head' }
  | { readonly kind: 'commit'; readonly oid: Oid; readonly parent?: Oid | 'first' | 'all' }
  | { readonly kind: 'range'; readonly from: Revspec; readonly to: Revspec }
  | { readonly kind: 'stash'; readonly index: number }
  | { readonly kind: 'commitVsWorktree'; readonly oid: Oid };

/** The `kind` of a {@link DiffSpec}. */
export type DiffSpecKind = DiffSpec['kind'];

/** Options of a file history walk (`git log --follow --name-status -- <path>`). */
export interface FileHistoryOptions {
  /** Follow renames (`--follow`). */
  readonly follow: boolean;
  readonly limit?: number;
  readonly skip?: number;
  /** Start from this revision instead of HEAD. */
  readonly since?: Revspec;
}

/** Filter of a status read. */
export interface StatusOptions {
  readonly untracked: 'all' | 'normal' | 'no';
  readonly ignored?: boolean;
  readonly paths?: readonly Pathspec[];
}
