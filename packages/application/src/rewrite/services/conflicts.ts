/**
 * `ConflictService` (F-090 to F-093): the conflicted paths with branch-named sides, their
 * stages, the parsed conflict model of a file, and resolutions (take a side, a merged result
 * from the conflict model or free text, a deletion, mark resolved, an external merge tool).
 */
import {
  assembleResult,
  joinRepoPath,
  parseConflicts,
  parseRepoRelativePath,
  sideLabels,
  type ConflictFile,
  type RepositoryOperationState,
  type SideLabels,
} from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { RunOptions } from '../../commands/index.js';
import type { RepositorySession } from '../../session/index.js';
import { readSides, type ConflictSides } from '../internal/sides.js';
import { rewriteFail, toRepoRelative, toRepoRelativeList } from '../internal/support.js';
import type {
  ConflictEntry,
  ConflictStages,
  ConflictTakeSide,
  MergeToolCommand,
  MergeToolResult,
} from '../ports.js';

import { RewriteFacade, type RewriteServiceDeps } from './facade.js';

/** The conflicted paths of the repository and what the sides are. */
export interface ConflictList {
  readonly operation: RepositoryOperationState;
  readonly entries: readonly ConflictEntry[];
  readonly sides: ConflictSides;
}

/** A conflicted text file parsed into regions (the 3-pane merge tool's model, F-092). */
export interface ConflictFileView {
  readonly path: string;
  readonly file: ConflictFile;
  /** Marker labels, with the branch names of the operation as display names. */
  readonly labels: SideLabels;
}

/** How to resolve one conflicted path. */
export type ConflictResolution =
  /** The whole current (`ours`) or incoming (`theirs`) version (F-091). */
  | { readonly kind: 'ours' }
  | { readonly kind: 'theirs' }
  /** The merged result of a conflict model whose every region is resolved (F-092). */
  | { readonly kind: 'file'; readonly file: ConflictFile }
  /** Free text, e.g. the edited output pane (F-093); written as UTF-8 exactly as given. */
  | { readonly kind: 'text'; readonly text: string }
  /** The path is deleted. */
  | { readonly kind: 'delete' };

/** Largest conflicted file {@link ConflictService.parse} reads. */
export const conflictParseMaxBytes = 32 * 1024 * 1024;

/** Conflicted paths and their resolution. */
export class ConflictService extends RewriteFacade {
  readonly #fs: FileSystemPort | undefined;

  constructor(deps: RewriteServiceDeps) {
    super(deps);
    this.#fs = deps.fs;
  }

  /** The conflicted paths (sorted as git lists them) and the side names. */
  async list(session: RepositorySession, o?: CallOptions): AsyncResult<ConflictList> {
    const ports = this.ports(session);
    if (!ports.ok) return ports;
    const state = await ports.value.sequencer.state(session.info, o);
    if (!state.ok) return state;
    const sides = await readSides(session, state.value.operation, o);
    if (!sides.ok) return sides;
    return ok({
      operation: state.value.operation,
      entries: state.value.conflicts,
      sides: sides.value,
    });
  }

  /** The base, ours and theirs stages of one path with their contents. */
  async stages(
    session: RepositorySession,
    path: string,
    o?: CallOptions & { readonly maxBytes?: number },
  ): AsyncResult<ConflictStages> {
    const ports = this.ports(session);
    if (!ports.ok) return ports;
    const rel = toRepoRelative(session.info, path);
    if (!rel.ok) return rel;
    const parsed = parseRepoRelativePath(rel.value);
    if (!parsed.ok) return parsed;
    return ports.value.conflicts.stages(session.info, parsed.value, o);
  }

  /**
   * The worktree file of a conflicted path parsed into regions (`merge`, `diff3` and `zdiff3`
   * markers), with side labels named after the operation's branches.
   *
   * @returns Err with `NotFound` when the path is not conflicted or the file is missing,
   * `PreconditionFailed` for a binary, non-UTF-8, symbolic link or submodule conflict or a file
   * above 32 MiB, `Unsupported` without a file system.
   */
  async parse(
    session: RepositorySession,
    path: string,
    o?: CallOptions,
  ): AsyncResult<ConflictFileView> {
    const fs = this.#fs;
    if (fs === undefined) {
      return rewriteFail('Unsupported', 'conflict.noFileSystem', 'Reading files is not available.');
    }
    const root = session.info.worktree;
    if (root === null) {
      return rewriteFail('PreconditionFailed', 'bareRepository', 'This needs a working tree.');
    }
    const rel = toRepoRelative(session.info, path);
    if (!rel.ok) return rel;
    const parsed = parseRepoRelativePath(rel.value);
    if (!parsed.ok) return parsed;
    const listed = await this.list(session, o);
    if (!listed.ok) return listed;
    const entry = listed.value.entries.find((e) => e.path === parsed.value);
    if (entry === undefined) {
      return rewriteFail('NotFound', 'conflict.notConflicted', 'The path is not conflicted.', {
        path: rel.value,
      });
    }
    if (entry.type !== 'file') {
      return rewriteFail(
        'PreconditionFailed',
        'conflict.notText',
        'Only file conflicts have text.',
        {
          path: rel.value,
          type: entry.type,
        },
      );
    }
    const abs = joinRepoPath(root, parsed.value);
    const st = await fs.stat(abs, o);
    if (!st.ok) return st;
    if (st.value === null) {
      return rewriteFail('NotFound', 'conflict.fileMissing', 'The conflicted file is missing.', {
        path: rel.value,
      });
    }
    if (st.value.size > conflictParseMaxBytes) {
      return rewriteFail(
        'PreconditionFailed',
        'conflict.tooLarge',
        'The file is too large to merge here.',
        {
          path: rel.value,
        },
      );
    }
    const bytes = await fs.readFile(abs, o);
    if (!bytes.ok) return bytes;
    let text: string;
    try {
      text = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes.value);
    } catch {
      // Not UTF-8: an expected input, not a defect.
      return rewriteFail('PreconditionFailed', 'conflict.notText', 'The file is not UTF-8 text.', {
        path: rel.value,
      });
    }
    if (text.includes('\0')) {
      return rewriteFail('PreconditionFailed', 'conflict.binary', 'The file is binary.', {
        path: rel.value,
      });
    }
    const file = parseConflicts(text);
    if (!file.ok) return file;
    const sides = listed.value.sides;
    const labels = sideLabels(file.value, {
      ...(sides.ours === '' ? {} : { oursBranch: sides.ours }),
      ...(sides.theirs === '' ? {} : { theirsBranch: sides.theirs }),
      paths: [rel.value],
    });
    return ok({ path: rel.value, file: file.value, labels });
  }

  /**
   * Resolves one path (see {@link ConflictResolution}); a conflict model must have every region
   * resolved (`Conflict` otherwise, nothing written).
   */
  resolve(
    session: RepositorySession,
    path: string,
    resolution: ConflictResolution,
    o?: RunOptions,
  ) {
    const rel = toRepoRelative(session.info, path);
    if (resolution.kind === 'ours' || resolution.kind === 'theirs') {
      const side = resolution.kind;
      return this.commandWith(rel, session, 'conflict.takeSide', (p) => ({ paths: [p], side }), o);
    }
    if (resolution.kind === 'delete') {
      return this.commandWith(
        rel,
        session,
        'conflict.resolve',
        (p) => ({ path: p, content: { kind: 'delete' } }),
        o,
      );
    }
    const text = resolution.kind === 'text' ? ok(resolution.text) : assembleResult(resolution.file);
    const both = !rel.ok ? rel : !text.ok ? text : ok({ path: rel.value, text: text.value });
    return this.commandWith(
      both,
      session,
      'conflict.resolve',
      (v) => ({ path: v.path, content: { kind: 'text', text: v.text } }),
      o,
    );
  }

  /** Takes one side for several paths (F-091 bulk). */
  takeSide(
    session: RepositorySession,
    paths: readonly string[],
    side: ConflictTakeSide,
    o?: RunOptions,
  ) {
    return this.commandWith(
      toRepoRelativeList(session.info, paths),
      session,
      'conflict.takeSide',
      (p) => ({ paths: p, side }),
      o,
    );
  }

  /** Stages the worktree state of the paths (warns when conflict markers remain). */
  markResolved(session: RepositorySession, paths: readonly string[], o?: RunOptions) {
    return this.commandWith(
      toRepoRelativeList(session.info, paths),
      session,
      'conflict.markResolved',
      (p) => ({ paths: p }),
      o,
    );
  }

  /**
   * Runs an external merge tool on one conflicted file and waits for it (F-097); the path stays
   * conflicted until {@link markResolved}.
   *
   * @returns Err with `Unsupported` when the engine cannot launch tools.
   */
  async launchTool(
    session: RepositorySession,
    path: string,
    tool: MergeToolCommand,
    o?: CallOptions,
  ): AsyncResult<MergeToolResult> {
    const ports = this.ports(session);
    if (!ports.ok) return ports;
    const mergeTool = ports.value.mergeTool;
    if (mergeTool === undefined) {
      return rewriteFail(
        'Unsupported',
        'conflict.noMergeTool',
        'External merge tools are not available.',
      );
    }
    const rel = toRepoRelative(session.info, path);
    if (!rel.ok) return rel;
    const parsed = parseRepoRelativePath(rel.value);
    if (!parsed.ok) return parsed;
    return mergeTool.launch(session.info, parsed.value, tool, o);
  }
}
