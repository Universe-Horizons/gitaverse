/**
 * Maps a changed path reported by the file watcher to the area it invalidates
 * (architecture.md §9.4).
 */
import {
  parseRefName,
  type ChangeArea,
  type RefName,
  type RepositoryInfo,
} from '@git-averse/domain';

import { normalisePath, pathKey, relativeTo } from './internal/paths.js';

/** Result of {@link PathClassifier.classify}; `ref` names the loose ref that changed. */
export interface PathClassification {
  readonly area: ChangeArea;
  readonly ref?: RefName;
}

/** Files directly in a git dir that mark an in-progress operation. */
const opStateFiles: ReadonlySet<string> = new Set([
  'MERGE_HEAD',
  'CHERRY_PICK_HEAD',
  'REVERT_HEAD',
  'REBASE_HEAD',
  'BISECT_LOG',
  'BISECT_START',
  'BISECT_TERMS',
  'BISECT_EXPECTED_REV',
]);

/** Directories of a git dir whose content marks an in-progress operation. */
const opStateDirs: ReadonlySet<string> = new Set(['rebase-merge', 'rebase-apply', 'sequencer']);

/**
 * Classifies watcher paths for one session (one worktree of a repository).
 *
 * Paths are native absolute paths; both separators are accepted and Windows paths (drive or
 * UNC) compare case-insensitively. The worktree's own git dir is checked before the common
 * dir, because a linked worktree's git dir (`<common>/worktrees/<name>`) lies inside it.
 *
 * | Path (relative to) | Area |
 * |---|---|
 * | `HEAD` (git dir) | `head` |
 * | `index` (git dir) | `index` |
 * | `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `REBASE_HEAD`, `BISECT_*`, `rebase-merge/**`, `rebase-apply/**`, `sequencer/**` (git dir) | `opState` |
 * | `config`, `config.worktree` | `config` |
 * | `refs/stash` (common dir) | `stash` (ref `refs/stash`) |
 * | `refs/**` (common dir; `refs/bisect`, `refs/worktree` in the git dir) | `refs` with the ref name |
 * | `packed-refs`, `reftable/**` | `refs` |
 * | `worktrees/<other>/HEAD`, and the main worktree's `HEAD` seen from a linked one (common dir) | `refs` (which branch is checked out where) |
 * | `info/exclude`, `info/sparse-checkout` | `worktree` |
 * | `shallow` | `objects` |
 * | anything in the worktree outside its `.git` | `worktree` |
 * | `objects/**`, `logs/**`, `*.lock`, `hooks/**`, `modules/**`, other files | ignored (`null`) |
 */
export class PathClassifier {
  readonly #gitDir: string;
  readonly #commonDir: string;
  readonly #worktree: string | null;
  readonly #linked: boolean;

  constructor(info: RepositoryInfo) {
    this.#gitDir = pathKey(info.gitDir);
    this.#commonDir = pathKey(info.commonDir);
    this.#worktree = info.worktree === null ? null : pathKey(info.worktree);
    this.#linked = this.#gitDir !== this.#commonDir;
  }

  /**
   * The area `changedPath` invalidates, or `null` when the change is irrelevant (objects,
   * reflogs, lock files, other worktrees' private state, paths outside the repository).
   */
  classify(changedPath: string): PathClassification | null {
    const path = normalisePath(changedPath);
    const inGitDir = relativeTo(this.#gitDir, path);
    if (inGitDir !== undefined) {
      const own = this.#ownGitDirFile(inGitDir);
      if (own !== undefined) return own;
      // In the main worktree the git dir is the common dir: fall through to shared files.
      if (!this.#linked) return this.#commonFile(inGitDir);
      return null;
    }
    const inCommon = relativeTo(this.#commonDir, path);
    if (inCommon !== undefined) return this.#commonFile(inCommon);
    if (this.#worktree !== null) {
      const inWorktree = relativeTo(this.#worktree, path);
      if (inWorktree !== undefined) {
        const first = inWorktree.split('/', 1)[0];
        // The worktree's `.git` (directory or gitfile) is never worktree content.
        if (first === '.git') return null;
        return { area: 'worktree' };
      }
    }
    return null;
  }

  /** Files private to this worktree's git dir; `undefined` when not one of them. */
  #ownGitDirFile(rel: string): PathClassification | null | undefined {
    if (rel === '') return null;
    if (rel.endsWith('.lock')) return null;
    const segments = rel.split('/');
    const first = segments[0] ?? '';
    if (segments.length === 1) {
      if (rel === 'HEAD') return { area: 'head' };
      if (rel === 'index') return { area: 'index' };
      if (rel === 'config.worktree') return { area: 'config' };
      if (opStateFiles.has(rel)) return { area: 'opState' };
      if (opStateDirs.has(rel)) return { area: 'opState' };
    }
    if (opStateDirs.has(first)) return { area: 'opState' };
    if (first === 'logs') return null;
    // Per-worktree refs live in the worktree's own git dir.
    if (first === 'refs' && (segments[1] === 'bisect' || segments[1] === 'worktree')) {
      return refChange(rel);
    }
    return undefined;
  }

  /** Files of the common dir (shared by all worktrees). */
  #commonFile(rel: string): PathClassification | null {
    if (rel === '' || rel.endsWith('.lock')) return null;
    const segments = rel.split('/');
    const first = segments[0] ?? '';
    switch (first) {
      case 'refs':
        if (rel === 'refs/stash') return refChange(rel, 'stash');
        // `refs` and `refs/<kind>` are directory events: something below changed.
        if (segments.length < 3) return { area: 'refs' };
        return refChange(rel);
      case 'packed-refs':
        return segments.length === 1 ? { area: 'refs' } : null;
      case 'reftable':
        return { area: 'refs' };
      case 'config':
        return segments.length === 1 ? { area: 'config' } : null;
      case 'shallow':
        return segments.length === 1 ? { area: 'objects' } : null;
      case 'info':
        return rel === 'info/exclude' || rel === 'info/sparse-checkout'
          ? { area: 'worktree' }
          : null;
      case 'worktrees':
        // Another worktree's HEAD decides which branches are checked out elsewhere.
        return segments.length === 3 && segments[2] === 'HEAD' ? { area: 'refs' } : null;
      case 'HEAD':
        // Only reached from a linked worktree (the main one classified its own HEAD above).
        return segments.length === 1 ? { area: 'refs' } : null;
      default:
        return null;
    }
  }
}

function refChange(rel: string, area: ChangeArea = 'refs'): PathClassification {
  const name = parseRefName(rel);
  return name.ok ? { area, ref: name.value } : { area };
}
