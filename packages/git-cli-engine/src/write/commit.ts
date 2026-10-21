/**
 * `CommitCli`: `git commit -F -` (message on stdin, never in argv) and `git verify-commit --raw`
 * (F-043, F-044, F-047).
 */
import {
  formatIdentity,
  type Oid,
  type RepositoryInfo,
  type SignatureStatus,
} from '@git-averse/domain';
import { err, ok, type AppError, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { CommitOptions, CommitPort } from '@git-averse/ports';

import type { HooksCli } from './hooks.js';
import {
  engineError,
  invalidArgument,
  oidRev,
  recode,
  stderrOf,
  type Refinement,
  type WriteContext,
} from './internal/context.js';

const commitRules: readonly Refinement[] = [
  {
    id: 'amendWouldBeEmpty',
    pattern: /You asked to amend the most recent commit, but doing so would make\s+it empty/,
    code: 'NothingToCommit',
    fallback: 'Amending would leave the commit empty.',
  },
  {
    id: 'emptyMessage',
    pattern: /^Aborting commit due to empty commit message/m,
    code: 'InvalidArgument',
    fallback: 'The commit message is empty.',
  },
];

/** Hooks that can refuse `git commit` (skipped by `--no-verify`, except `prepare-commit-msg`). */
const commitHooks: ReadonlySet<string> = new Set([
  'pre-commit',
  'prepare-commit-msg',
  'commit-msg',
]);
const verifiedHooks: ReadonlySet<string> = new Set(['pre-commit', 'commit-msg']);

const gpgStatus = /^\[GNUPG:\] ([A-Z_]+)(?: (.*))?$/;

/** `verify-commit` output when the object itself is missing (not a signature problem). */
const verifyMissingObject =
  /unable to read file|Failed to resolve|bad object|Not a valid object name|missing object/;

/**
 * Interprets `git verify-commit --raw` (or `verify-tag --raw`): GnuPG/gpgsm status lines
 * (`[GNUPG:] GOODSIG ...`) or the text of `ssh-keygen -Y verify`.
 *
 * @returns the status, or `undefined` when the output is not recognised (and the exit code is
 *   not 0): e.g. the signing program is missing.
 */
export function parseVerifyOutput(exitCode: number, stderr: string): SignatureStatus | undefined {
  const lines = stderr.split(/\r?\n/);
  const status = new Map<string, string>();
  for (const line of lines) {
    const m = gpgStatus.exec(line);
    if (m?.[1] !== undefined && !status.has(m[1])) status.set(m[1], m[2] ?? '');
  }
  if (status.size > 0) return fromGpgStatus(status);
  const ssh = fromSshText(stderr);
  if (ssh !== undefined) return ssh;
  if (exitCode === 0) return { state: 'good' };
  if (stderr.trim() === '') return { state: 'none' };
  return undefined;
}

/** `<keyid> <user id...>` of GOODSIG/BADSIG/EXPKEYSIG/... */
function keyAndUser(rest: string | undefined): { key?: string; signer?: string } {
  if (rest === undefined || rest === '') return {};
  const sp = rest.indexOf(' ');
  const key = sp < 0 ? rest : rest.slice(0, sp);
  const signer = sp < 0 ? '' : rest.slice(sp + 1).trim();
  return { ...(key === '' ? {} : { key }), ...(signer === '' ? {} : { signer }) };
}

function fromGpgStatus(s: ReadonlyMap<string, string>): SignatureStatus {
  const fingerprint = s.get('VALIDSIG')?.split(' ')[0];
  const withFingerprint = (base: {
    key?: string;
    signer?: string;
  }): {
    key?: string;
    signer?: string;
  } => (fingerprint === undefined || fingerprint === '' ? base : { ...base, key: fingerprint });
  if (s.has('BADSIG')) return { state: 'bad', ...keyAndUser(s.get('BADSIG')) };
  if (s.has('ERRSIG') || s.has('NO_PUBKEY')) {
    const key = s.get('NO_PUBKEY') ?? s.get('ERRSIG')?.split(' ')[0];
    return { state: 'missingKey', ...(key === undefined || key === '' ? {} : { key }) };
  }
  if (s.has('REVKEYSIG'))
    return { state: 'revoked', ...withFingerprint(keyAndUser(s.get('REVKEYSIG'))) };
  if (s.has('EXPKEYSIG')) {
    return { state: 'expiredKey', ...withFingerprint(keyAndUser(s.get('EXPKEYSIG'))) };
  }
  if (s.has('EXPSIG')) return { state: 'expired', ...withFingerprint(keyAndUser(s.get('EXPSIG'))) };
  if (s.has('GOODSIG')) {
    const who = withFingerprint(keyAndUser(s.get('GOODSIG')));
    const untrusted = s.has('TRUST_UNDEFINED') || s.has('TRUST_NEVER');
    return { state: untrusted ? 'untrusted' : 'good', ...who };
  }
  return { state: 'bad' };
}

const sshGood = /^Good "git" signature for (.+) with (\S+) key (\S+)$/m;
const sshGoodNoPrincipal = /^Good "git" signature with (\S+) key (\S+)$/m;

function fromSshText(stderr: string): SignatureStatus | undefined {
  const good = sshGood.exec(stderr);
  if (good !== null) {
    return {
      state: 'good',
      ...(good[1] === undefined ? {} : { signer: good[1] }),
      ...(good[3] === undefined ? {} : { key: good[3] }),
    };
  }
  const anon = sshGoodNoPrincipal.exec(stderr);
  if (anon !== null)
    return { state: 'untrusted', ...(anon[2] === undefined ? {} : { key: anon[2] }) };
  if (stderr.includes('No principal matched')) return { state: 'untrusted' };
  if (stderr.includes('gpg.ssh.allowedSignersFile needs to be configured')) {
    return { state: 'missingKey' };
  }
  if (
    /^Could not verify signature|Signature verification failed|^ssh-keygen: .*incorrect signature/m.test(
      stderr,
    )
  ) {
    return { state: 'bad' };
  }
  return undefined;
}

/** Git CLI implementation of {@link CommitPort}. */
export class CommitCli implements CommitPort {
  readonly #ctx: WriteContext;
  readonly #hooks: HooksCli;

  constructor(ctx: WriteContext, hooks: HooksCli) {
    this.#ctx = ctx;
    this.#hooks = hooks;
  }

  /**
   * `git commit -F - [--amend] [--no-verify] [-S|--no-gpg-sign] [--allow-empty]
   * [--author=...] [--reset-author] [--date=...]`, then `rev-parse HEAD`.
   *
   * A failure that git does not explain while a `pre-commit`, `prepare-commit-msg` or
   * `commit-msg` hook is enabled is `HookRejected`, with the hook output (git forwards it to
   * stderr) in `details.hookOutput` and the candidate hooks in `details.hooks`. A signing
   * failure is `AuthFailed`.
   */
  async commit(repo: RepositoryInfo, opts: CommitOptions, o?: CallOptions): AsyncResult<Oid> {
    if (typeof opts.message !== 'string' || opts.message.trim() === '') {
      return err(invalidArgument('commitMessageEmpty', 'The commit message is empty.'));
    }
    if (opts.message.includes('\0')) {
      return err(invalidArgument('commitMessageNul', 'A commit message must not contain NUL.'));
    }
    if (opts.resetAuthor === true && opts.amend !== true) {
      return err(invalidArgument('resetAuthorWithoutAmend', 'Resetting the author needs amend.'));
    }
    let b = this.#ctx.git(repo).sub('commit').opt('-F', '-');
    if (opts.amend === true) b = b.flag('--amend');
    if (opts.noVerify === true) b = b.flag('--no-verify');
    if (opts.sign === true) b = b.flag('-S');
    else if (opts.sign === false) b = b.flag('--no-gpg-sign');
    if (opts.allowEmpty === true) b = b.flag('--allow-empty');
    if (opts.author !== undefined) b = b.opt('--author', formatIdentity(opts.author));
    if (opts.resetAuthor === true) b = b.flag('--reset-author');
    if (opts.date !== undefined) b = b.opt('--date', opts.date);
    b = b.stdin(opts.message);
    const r = await this.#ctx.run(b, o, commitRules);
    if (!r.ok) return err(await this.#explain(repo, r.error, opts, o));
    const head = await this.#ctx.headOid(repo, o);
    if (!head.ok) return head;
    if (head.value === null) {
      return err(engineError('Internal', 'commitNoHead', 'HEAD has no commit after committing.'));
    }
    return ok(head.value);
  }

  async #explain(
    repo: RepositoryInfo,
    error: AppError,
    opts: CommitOptions,
    o?: CallOptions,
  ): Promise<AppError> {
    if (error.details['reason'] === 'signingFailed') {
      return recode(error, 'AuthFailed', 'signingFailed', 'Signing the commit failed.');
    }
    if (error.code !== 'GitFailed') return error;
    const hooks = await this.#hooks.list(repo, o);
    if (!hooks.ok) return error;
    const candidates = hooks.value
      .filter((h) => h.enabled && commitHooks.has(h.name))
      .filter((h) => opts.noVerify !== true || !verifiedHooks.has(h.name))
      .map((h) => h.name);
    if (candidates.length === 0) return error;
    return recode(
      error,
      'HookRejected',
      'commitHookRejected',
      'A commit hook rejected the commit.',
      {
        hooks: candidates,
        hookOutput: stderrOf(error),
      },
    );
  }

  /**
   * `git verify-commit --raw <oid>`; `state: 'none'` for an unsigned commit.
   *
   * @returns Err with `NotFound` when the commit does not exist, `GitFailed` when the output
   *   cannot be interpreted (e.g. the signing program is missing).
   */
  async verify(repo: RepositoryInfo, oid: Oid, o?: CallOptions): AsyncResult<SignatureStatus> {
    const r = await this.#ctx.run(
      this.#ctx.git(repo).sub('verify-commit').flag('--raw').rev(oidRev(oid)).expectExit(0, 1),
      o,
    );
    if (!r.ok) return r;
    const status = parseVerifyOutput(r.value.exitCode, r.value.stderr);
    if (status !== undefined) return ok(status);
    if (verifyMissingObject.test(r.value.stderr)) {
      return err(
        engineError(
          'NotFound',
          'verifyMissingObject',
          'The commit {oid} does not exist.',
          { stderrTail: r.value.stderr, exitCode: r.value.exitCode },
          { oid },
        ),
      );
    }
    return err(
      engineError(
        'GitFailed',
        'verifyUnreadable',
        'The signature of the commit could not be checked.',
        { stderrTail: r.value.stderr, exitCode: r.value.exitCode },
      ),
    );
  }
}
