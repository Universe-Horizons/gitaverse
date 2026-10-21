/**
 * `StderrClassifier`: maps a failed git invocation (exit code or signal plus stderr) to an
 * `AppError` through an ordered chain of matchers (architecture.md §10.5). Anything unmatched is
 * `GitFailed` with the redacted stderr tail kept for diagnostics.
 */
import { AppError, STDERR_TAIL_MAX, type ErrorCode, type Message } from '@git-averse/kernel';

import type { GitCommand } from '../command/git-command.js';
import { subcommandRoot } from '../command/subcommands.js';

/** What a matcher sees. */
export interface StderrInput {
  readonly cmd: GitCommand;
  readonly exitCode: number | null;
  readonly signal: string | null;
  readonly stderr: string;
  /** Tail of stdout (some porcelain commands report failures there, e.g. `nothing to commit`). */
  readonly stdout: string;
}

/** One link of the chain: when `test` matches, the classifier builds an error with `code`. */
export interface StderrMatcher {
  /** Stable identifier (tests, diagnostics). */
  readonly id: string;
  readonly code: ErrorCode;
  readonly message: Message;
  /** Overrides the default retryability of `code`. */
  readonly retryable?: boolean;
  /** Extra, fixed details (e.g. `{ reason: 'noUpstream' }`). */
  readonly details?: Readonly<Record<string, string>>;
  /** Patterns tested against stderr; any match selects the matcher. */
  readonly stderr?: readonly RegExp[];
  /** Patterns tested against the stdout tail (only when listed). */
  readonly stdout?: readonly RegExp[];
  /** Restricts the matcher to these subcommand roots. */
  readonly subcommands?: readonly string[];
  /** Custom predicate (instead of, or in addition to, the patterns). */
  readonly when?: (input: StderrInput) => boolean;
}

function m(
  id: string,
  code: ErrorCode,
  fallback: string,
  rest: Omit<StderrMatcher, 'id' | 'code' | 'message'>,
): StderrMatcher {
  return Object.freeze({ id, code, message: { key: `error.git.${id}`, fallback }, ...rest });
}

/**
 * The default chain, most specific first. Patterns follow git 2.39–2.47 message texts
 * (`LC_ALL=C`); every one is anchored to a git-specific phrase so hook output or commit text
 * that merely contains a word like "conflict" or "rejected" does not match (asserted by the
 * benign corpus).
 */
export const defaultStderrMatchers: readonly StderrMatcher[] = Object.freeze([
  m(
    'dubiousOwnership',
    'NotARepository',
    'Git refuses to use this repository because it is owned by another user.',
    {
      details: { reason: 'dubiousOwnership' },
      stderr: [/detected dubious ownership in repository/, /^fatal: unsafe repository/m],
    },
  ),
  m('notARepository', 'NotARepository', 'This folder is not a git repository.', {
    stderr: [/^fatal: not a git repository/m, /^fatal: this operation must be run in a work tree/m],
  }),
  m('casFailed', 'PreconditionFailed', 'A reference changed since it was read.', {
    details: { reason: 'refChanged' },
    stderr: [
      /cannot lock ref '[^']*': is at [0-9a-f]+ but expected [0-9a-f]+/,
      /cannot lock ref '[^']*': reference already exists/,
      /cannot lock ref '[^']*': reference is missing but expected/,
    ],
  }),
  m('lockHeld', 'IndexLocked', 'Another git process holds a lock in this repository.', {
    stderr: [
      /Unable to create '[^']*\.lock': File exists/,
      /^fatal: Unable to create .*\.lock.*File exists/m,
      /Another git process seems to be running in this repository/,
      /could not lock config file .*: File exists/,
      /cannot lock ref '[^']*': Unable to create '[^']*\.lock': File exists/,
    ],
  }),
  m('operationInProgress', 'OperationInProgress', 'Another git operation is in progress.', {
    stderr: [
      /You have not concluded your (?:merge|cherry-pick|revert)/,
      /^fatal: It seems that there is already a rebase-(?:merge|apply) directory/m,
      /^error: (?:cherry-pick|revert) is already in progress/m,
      /You are in the middle of an am session/,
      /^fatal: You are in the middle of a (?:merge|cherry-pick|revert)/m,
      /^fatal: There is no merge to abort \(MERGE_HEAD missing\)/m,
    ],
  }),
  m('unrelatedHistories', 'UnrelatedHistories', 'The branches have no common history.', {
    stderr: [/^fatal: refusing to merge unrelated histories/m],
  }),
  m('staleInfo', 'StaleInfo', 'The remote branch changed since it was last fetched.', {
    stderr: [/^ ! \[rejected\] .*\(stale info\)/m],
  }),
  m('protectedBranch', 'HookRejected', 'The remote refused the update of a protected branch.', {
    details: { reason: 'protectedBranch' },
    stderr: [
      /^remote: error: GH006: Protected branch update failed/m,
      /You are not allowed to (?:push code to|force push code to) (?:a )?protected branch/,
      /\(protected branch hook declined\)/,
    ],
  }),
  m('hookRejected', 'HookRejected', 'A git hook rejected the operation.', {
    stderr: [
      /\[remote rejected\] .*\(.*hook declined\)/,
      /^error: failed to push some refs[\s\S]*hook declined/m,
      /^The pre-rebase hook refused to rebase\./m,
      /^error: failed to run (?:pre-push|post-checkout|pre-commit|commit-msg|pre-merge-commit) hook/m,
      /^error: could not run hook /m,
    ],
  }),
  m('nonFastForward', 'NonFastForward', 'The update is not a fast-forward.', {
    stderr: [
      /^ ! \[rejected\] .*\((?:non-fast-forward|fetch first|already exists)\)/m,
      /Updates were rejected because the (?:tip of your current branch is behind|remote contains work)/,
      /^fatal: Not possible to fast-forward, aborting\./m,
      /^hint: Diverging branches can't be fast-forwarded/m,
    ],
  }),
  m('authFailed', 'AuthFailed', 'Authentication with the remote failed.', {
    stderr: [
      /^fatal: Authentication failed for /m,
      /Permission denied \((?:publickey|password|keyboard-interactive)[^)]*\)/,
      /^fatal: could not read (?:Username|Password) for /m,
      /terminal prompts disabled/,
      /^remote: (?:Invalid username or password|HTTP Basic: Access denied)/m,
      /The requested URL returned error: 40[13]/,
      /^Host key verification failed\./m,
    ],
  }),
  m('wouldOverwrite', 'WouldOverwrite', 'Local changes would be overwritten.', {
    stderr: [
      /^error: Your local changes to the following files would be overwritten by/m,
      /^error: The following untracked working tree files would be (?:overwritten|removed) by/m,
      /^error: Your local changes would be overwritten by (?:cherry-pick|revert)/m,
      /^error: [^\n]*: already exists in working directory/m,
      / already exists, no checkout$/m,
    ],
  }),
  m('unstagedChanges', 'UnstagedChanges', 'There are unstaged changes.', {
    stderr: [
      /^error: cannot (?:pull with rebase|rebase): You have unstaged changes\./m,
      /^error: cannot (?:pull with rebase|rebase): Your index contains uncommitted changes\./m,
      /^error: Cannot (?:pull with rebase|rebase): You have unstaged changes/m,
    ],
  }),
  m('conflict', 'Conflict', 'The operation stopped with conflicts.', {
    stderr: [
      /^CONFLICT \(/m,
      /(?:^|\r)error: could not apply [0-9a-f]+/m,
      /^Could not apply [0-9a-f]+\.\.\./m,
      /^error: Committing is not possible because you have unmerged files\./m,
      /^error: (?:Pulling|Merging|Reverting|Cherry-picking|Committing) is not possible because you have unmerged files/m,
      /you need to resolve your current index first/,
      /^error: patch failed: /m,
      /^error: [^\n]*: patch does not apply/m,
      /: needs merge$/m,
      /^Automatic merge failed; fix conflicts/m,
    ],
  }),
  m('conflictReport', 'Conflict', 'The operation stopped with conflicts.', {
    // Merge-like porcelain reports conflicts on stdout; restricted so that arbitrary output
    // (a log subject starting with "CONFLICT (") is never read as a conflict.
    subcommands: [
      'merge',
      'pull',
      'stash',
      'cherry-pick',
      'revert',
      'rebase',
      'checkout',
      'switch',
    ],
    stdout: [/^CONFLICT \(/m, /^Automatic merge failed; fix conflicts/m, /: needs merge$/m],
  }),
  m('nothingToCommit', 'NothingToCommit', 'There is nothing to commit.', {
    subcommands: ['commit', 'stash', 'merge', 'cherry-pick', 'revert'],
    stderr: [/^nothing to commit/m, /^nothing added to commit/m, /^No local changes to save/m],
    stdout: [
      /^nothing to commit/m,
      /^nothing added to commit but untracked files present/m,
      /^no changes added to commit/m,
      /^No local changes to save/m,
    ],
  }),
  m('detachedHead', 'DetachedHead', 'HEAD is not on a branch.', {
    stderr: [
      /^(?:fatal: )?You are not currently on a branch\./m,
      /when it does not point to any branch/,
      /^fatal: ref HEAD is not a symbolic ref/m,
      /^fatal: HEAD does not point to a branch/m,
    ],
  }),
  m('unbornBranch', 'PreconditionFailed', 'The current branch has no commits yet.', {
    details: { reason: 'unbornBranch' },
    stderr: [
      /^fatal: You are on a branch yet to be born/m,
      /^fatal: your current branch '[^']*' does not have any commits yet/m,
    ],
  }),
  m('noUpstream', 'PreconditionFailed', 'The branch has no upstream branch.', {
    details: { reason: 'noUpstream' },
    stderr: [
      /^fatal: The current branch \S+ has no upstream branch\./m,
      /^There is no tracking information for the current branch\./m,
      /^fatal: no upstream configured for branch/m,
    ],
  }),
  m('notFullyMerged', 'PreconditionFailed', 'The branch is not fully merged.', {
    details: { reason: 'notFullyMerged' },
    stderr: [/^error: [Tt]he branch '[^']*' is not fully merged\./m],
  }),
  m('branchCheckedOut', 'PreconditionFailed', 'The branch is checked out in a worktree.', {
    details: { reason: 'branchCheckedOut' },
    stderr: [
      /^error: Cannot delete branch '[^']*' checked out at/m,
      /^error: cannot delete branch '[^']*' used by worktree at/m,
      /^fatal: '[^']*' is already (?:checked out|used by worktree) at/m,
      /^fatal: refusing to fetch into branch '[^']*' checked out at/m,
    ],
  }),
  m('alreadyExists', 'PreconditionFailed', 'The name already exists.', {
    details: { reason: 'alreadyExists' },
    stderr: [
      /^fatal: a branch named '[^']*' already exists/m,
      /^fatal: tag '[^']*' already exists/m,
      /^fatal: '[^']*' already exists/m,
      /^error: remote \S+ already exists\./m,
    ],
  }),
  m('localModifications', 'PreconditionFailed', 'The file has local modifications.', {
    details: { reason: 'localModifications' },
    stderr: [
      /^error: the following files? (?:has|have) (?:local modifications|staged content different from both the file and the HEAD|changes staged in the index)/m,
    ],
  }),
  m('identityUnknown', 'PreconditionFailed', 'The commit author identity is not configured.', {
    details: { reason: 'identityUnknown' },
    stderr: [
      /^\*\*\* Please tell me who you are\./m,
      /^fatal: empty ident name/m,
      /^fatal: unable to auto-detect email address/m,
    ],
  }),
  m('signingFailed', 'PreconditionFailed', 'Signing failed.', {
    details: { reason: 'signingFailed' },
    stderr: [/^error: gpg failed to sign the data/m, /^error: (?:ssh|x509) failed to sign/m],
  }),
  m('unknownRevision', 'UnknownRevision', 'The revision does not exist.', {
    stderr: [
      /^fatal: ambiguous argument '[^']*': unknown revision or path not in the working tree/m,
      /^fatal: bad revision '/m,
      /^fatal: invalid reference: /m,
      /^fatal: Needed a single revision/m,
      /^fatal: [Nn]ot a valid object name/m,
      /^fatal: invalid object name /m,
      /^fatal: bad object /m,
      /^fatal: not a valid ref/m,
      /^fatal: unable to read tree /m,
      /^error: [^\n]* is not a valid reference/m,
      / - not something we can merge$/m,
      /^fatal: no such ref: /m,
      /^fatal: [^\n]*: not a valid SHA1/m,
    ],
  }),
  m('notFound', 'NotFound', 'The item does not exist.', {
    stderr: [
      /^error: pathspec '[^']*' did not match any file\(s\) known to git/m,
      /^fatal: pathspec '[^']*' did not match any files/m,
      /^fatal: path '[^']*' does not exist in '[^']*'/m,
      /^fatal: path '[^']*' exists on disk, but not in '[^']*'/m,
      /^error: branch '[^']*' not found\.?$/m,
      /^error: tag '[^']*' not found\.?$/m,
      /^(?:error|fatal): No such remote/m,
      /^No stash entries found\./m,
      /^error: [^\n]* is not a stash-like commit/m,
      /^fatal: '[^']*' does not appear to be a git repository/m,
      /^fatal: couldn't find remote ref /m,
      /^fatal: '[^']*' is not a working tree/m,
      /^fatal: Path '[^']*' does not exist/m,
      /^fatal: no such path /m,
    ],
  }),
  m('invalidArgument', 'InvalidArgument', 'Git rejected an argument.', {
    stderr: [
      /^error: unknown (?:option|switch) /m,
      /^fatal: unrecognized argument: /m,
      /^fatal: '[^']*' is not a valid branch name/m,
      /^fatal: '[^']*' is not a valid tag name/m,
      /^error: invalid key: /m,
      /^error: key does not contain a section: /m,
      /^fatal: option '[^']*' must come before non-option arguments/m,
      /^usage: git /m,
    ],
  }),
  m('unsupported', 'Unsupported', 'This git does not support the operation.', {
    stderr: [/^git: '[^']*' is not a git command\./m, /^fatal: unknown value for config '[^']*'/m],
  }),
  m('network', 'Io', 'The remote could not be reached.', {
    retryable: true,
    details: { reason: 'network' },
    stderr: [
      /Could not resolve host/,
      /^fatal: unable to access '[^']*': /m,
      /Connection (?:timed out|refused|reset by peer)/,
      /^fatal: the remote end hung up unexpectedly/m,
      /^error: RPC failed/m,
      /^fatal: Could not read from remote repository\./m,
    ],
  }),
  m('io', 'Io', 'A file system error occurred.', {
    stderr: [
      /No space left on device/,
      /Read-only file system/,
      /^(?:error|fatal): unable to (?:write|create|unlink|open) /m,
      /^error: unable to unlink old /m,
      /^fatal: (?:loose|packed) object [0-9a-f]+ .*is corrupt/m,
      /^error: object file .* is empty/m,
      /^fatal: index file (?:smaller than expected|corrupt)/m,
      /^fatal: [^\n]*: Permission denied$/m,
      /^error: [^\n]*: Permission denied$/m,
      /^fatal: Out of memory/m,
    ],
  }),
]);

function tail(text: string, max: number): string {
  return text.length <= max ? text : text.slice(text.length - max);
}

/**
 * Classifies a failed git invocation. Matchers are tried in order; the first match wins.
 *
 * Usage: the executor calls `classify` only when the exit code is not expected (or the process
 * died by a signal it did not send). Benign stderr (warnings, hints, progress, hook chatter)
 * never matches a matcher, so such failures are `GitFailed`.
 */
export class StderrClassifier {
  readonly #matchers: readonly StderrMatcher[];

  /** `matchers` replaces the default chain (prepend custom ones to `defaultStderrMatchers`). */
  constructor(matchers: readonly StderrMatcher[] = defaultStderrMatchers) {
    this.#matchers = matchers;
  }

  /** The chain in evaluation order. */
  get matchers(): readonly StderrMatcher[] {
    return this.#matchers;
  }

  /** The first matcher accepting the input, if any. */
  match(input: StderrInput): StderrMatcher | undefined {
    const root = subcommandRoot(input.cmd.subcommand);
    return this.#matchers.find((matcher) => {
      if (matcher.subcommands !== undefined && !matcher.subcommands.includes(root)) return false;
      if (matcher.when?.(input) === false) return false;
      const patterns = matcher.stderr ?? [];
      const outPatterns = matcher.stdout ?? [];
      if (patterns.length === 0 && outPatterns.length === 0) return matcher.when !== undefined;
      return (
        patterns.some((p) => test(p, input.stderr)) ||
        outPatterns.some((p) => test(p, input.stdout))
      );
    });
  }

  /**
   * The `AppError` for a failed invocation: the matched code, or `GitFailed` (with the exit
   * code or signal in the message). Details carry the exit code, signal, redacted argv, git
   * version and the redacted stderr tail (≤ 4 KB).
   */
  classify(
    cmd: GitCommand,
    exitCode: number | null,
    signal: string | null,
    stderr: string,
    stdout = '',
  ): AppError {
    const input: StderrInput = {
      cmd,
      exitCode,
      signal,
      stderr,
      stdout: tail(stdout, STDERR_TAIL_MAX),
    };
    const matcher = signal === null ? this.match(input) : undefined;
    const details = {
      ...(exitCode === null ? {} : { exitCode }),
      ...(signal === null ? {} : { signal }),
      command: cmd.redactedArgv,
      ...(cmd.gitVersion === undefined ? {} : { gitVersion: cmd.gitVersion }),
      stderrTail: tail(stderr, STDERR_TAIL_MAX),
      ...(matcher === undefined ? {} : { matcher: matcher.id, ...matcher.details }),
    };
    if (matcher !== undefined) {
      return AppError.create({
        code: matcher.code,
        message: matcher.message,
        ...(matcher.retryable === undefined ? {} : { retryable: matcher.retryable }),
        details,
      });
    }
    return AppError.create({
      code: 'GitFailed',
      message:
        signal === null
          ? {
              key: 'error.git.failed',
              fallback: 'git {subcommand} failed with exit code {exitCode}.',
              params: { subcommand: cmd.subcommand, exitCode: exitCode ?? -1 },
            }
          : {
              key: 'error.git.killed',
              fallback: 'git {subcommand} was terminated by {signal}.',
              params: { subcommand: cmd.subcommand, signal },
            },
      details,
    });
  }
}

function test(p: RegExp, text: string): boolean {
  p.lastIndex = 0;
  return p.test(text);
}
