/** Public types of the blame module: the port, its options and the per-hunk attribution model. */
import type { Oid, RepoRelativePath, RepositoryInfo, Revspec, Signature } from '@git-averse/domain';
import type { CallOptions, ResultStream } from '@git-averse/kernel';

/** Options of {@link BlamePort.blame}. All default to `false`. */
export interface BlameOptions {
  /** Ignore whitespace-only changes when attributing lines (`-w`). */
  readonly ignoreWhitespace?: boolean;
  /** Detect lines moved within a file (`-M`). */
  readonly moves?: boolean;
  /** Detect lines moved or copied from other files (`-C`). */
  readonly copies?: boolean;
}

/** The commit a run of consecutive lines is attributed to. */
export interface BlameHunk {
  /** The commit that last changed these lines (the root commit for `boundary` hunks). */
  readonly oid: Oid;
  /** 1-based line number of the first line in the blamed revision's file. */
  readonly finalStart: number;
  /** Number of lines of the hunk (at least 1; always `lines.length`). */
  readonly lineCount: number;
  /** 1-based line number of the first line in the file as it was at `oid`. */
  readonly origStart: number;
  /** The file's name at `oid` (differs from the requested path after a rename). */
  readonly path: RepoRelativePath;
  readonly author: Signature;
  readonly committer: Signature;
  /** Subject line of the commit. */
  readonly summary: string;
  /** The parent version of the file this commit changed (absent for root/boundary commits). */
  readonly previous?: { readonly oid: Oid; readonly path: RepoRelativePath };
  /** The blame stopped here because history ended (root commit or shallow boundary). */
  readonly boundary: boolean;
  /**
   * The content of each line, decoded as UTF-8 (lossy), without the LF that ends it. A CR of a
   * CRLF line ending is kept.
   */
  readonly lines: readonly string[];
}

/** Per-line attribution (`git blame`) of a file at a revision. */
export interface BlamePort {
  /**
   * Streams the hunks of `path` at `rev` in file order, covering every line exactly once. An
   * empty file yields no hunk. A path that does not exist at `rev` fails with git's classified
   * error; renames are followed, so `hunk.path` may differ from `path`.
   */
  blame(
    repo: RepositoryInfo,
    rev: Revspec,
    path: RepoRelativePath,
    opts: BlameOptions,
    o?: CallOptions,
  ): ResultStream<BlameHunk>;
}
