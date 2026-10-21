/**
 * `CredentialStorePort` over `git credential fill|approve|reject`, so the user's own helpers
 * (git-credential-manager, osxkeychain, libsecret, store, cache, ...) do the storing.
 */
import {
  AppError,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Result,
  type TimerSource,
} from '@git-averse/kernel';
import type { DocumentStorePort, EnvPort, ProcessSpawnerPort } from '@git-averse/ports';

import { abortedErr, invalidApprove } from './abort.js';
import { gitChildEnv } from './git-env.js';
import {
  credentialFromUrl,
  encodeCredential,
  hostKey,
  parseCredentialOutput,
  validateCredential,
} from './protocol.js';
import { RememberedHosts, type RememberedHost } from './remembered-hosts.js';
import { runToCompletion, type Captured } from './run.js';
import type { CredentialStorePort, GitCredential } from './types.js';

/** What {@link GitCredentialStore} is built from. */
export interface GitCredentialStoreDeps {
  readonly spawner: ProcessSpawnerPort;
  readonly env: EnvPort;
  /** Holds the remembered-hosts list. */
  readonly documents: DocumentStorePort;
  /** Enforces `o.timeoutMs` (failing with `Timeout`); without it the spawner enforces it. */
  readonly clock?: TimerSource;
}

/** Options of {@link GitCredentialStore}. */
export interface GitCredentialStoreOptions {
  /** git executable; default `git`. */
  readonly program?: string;
  /** Working directory, so that a repository's own `credential.*` config applies. */
  readonly cwd?: string;
  /**
   * Explicit extras of the child environment (e.g. the `GIT_ASKPASS` of the core's askpass
   * bridge so that helpers can ask the user). They replace inherited variables of the same name
   * but not the pinned `GIT_TERMINAL_PROMPT=0` / `LC_ALL=C`. Do not put secrets here.
   */
  readonly env?: Readonly<Record<string, string>>;
}

/** `git credential` says this when no helper had an answer and prompting is impossible. */
const NO_ANSWER =
  /could not read (?:Username|Password)|terminal prompts disabled|No such device or address|Authentication failed|askpass/i;

/**
 * Talks to the credential helpers through git. Secrets travel on stdin only; the child
 * environment is the ADR-0002 allowlist of inherited variables (see `git-env.ts`; `GIT_DIR`,
 * `GIT_CONFIG*` and the like never reach git), the caller's extras, and the pinned
 * `GIT_TERMINAL_PROMPT=0` (git must never block on a terminal prompt) and `LC_ALL=C`.
 *
 * Every credential that is `approve`d is also noted in a persisted remembered-hosts list (host,
 * user and path, never a secret); {@link GitCredentialStore.forgetAll} rejects exactly those
 * entries. Credentials stored by other tools are not remembered and not touched.
 */
export class GitCredentialStore implements CredentialStorePort {
  readonly #deps: GitCredentialStoreDeps;
  readonly #opts: GitCredentialStoreOptions;
  readonly #remembered: RememberedHosts;
  /** Serialises approve/reject/forgetAll so the helper and the list never disagree. */
  #queue: Promise<unknown> = Promise.resolve();

  constructor(deps: GitCredentialStoreDeps, opts: GitCredentialStoreOptions = {}) {
    this.#deps = deps;
    this.#opts = opts;
    this.#remembered = new RememberedHosts(deps.documents);
  }

  /** The persisted remembered-hosts list (read access for settings screens). */
  get rememberedHosts(): RememberedHosts {
    return this.#remembered;
  }

  async fill(url: string, o?: CallOptions): AsyncResult<GitCredential | null> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const wanted = credentialFromUrl(url);
    if (!wanted.ok) return wanted;
    const run = await this.#git('fill', wanted.value, o);
    if (!run.ok) return run;
    if (run.value.code === 0) return ok(parseCredentialOutput(run.value.stdout, wanted.value));
    if (run.value.code !== null && NO_ANSWER.test(run.value.stderr)) return ok(null);
    return err(this.#failure('fill', run.value));
  }

  approve(cred: GitCredential, o?: CallOptions): AsyncResult<void> {
    return this.#serial(async () => {
      const aborted = abortedErr(o?.signal);
      if (aborted !== undefined) return aborted;
      const valid = validateCredential(cred);
      if (!valid.ok) return valid;
      if (cred.username === undefined || cred.password === undefined) return err(invalidApprove());
      const run = await this.#git('approve', cred, o);
      if (!run.ok) {
        // Cancelled or timed out: git may already have stored it. Remembering too much is
        // harmless (forgetAll's reject of an absent credential succeeds); too little is not.
        if (run.error.code === 'Cancelled' || run.error.code === 'Timeout') {
          await this.#remembered.add(toEntry(cred));
        }
        return run;
      }
      if (run.value.code !== 0) return err(this.#failure('approve', run.value));
      // git has stored it: record it even if the caller cancels now, or forgetAll would miss it.
      return this.#remembered.add(toEntry(cred));
    });
  }

  reject(cred: GitCredential, o?: CallOptions): AsyncResult<void> {
    return this.#serial(async () => {
      const aborted = abortedErr(o?.signal);
      if (aborted !== undefined) return aborted;
      const valid = validateCredential(cred);
      if (!valid.ok) return valid;
      const run = await this.#git('reject', cred, o);
      if (!run.ok) return run;
      if (run.value.code !== 0) return err(this.#failure('reject', run.value));
      const matches = (e: RememberedHost): boolean =>
        hostKey(e) === hostKey(cred) &&
        (cred.username === undefined || e.username === cred.username) &&
        (cred.path === undefined || e.path === cred.path);
      // git has erased it: drop the entry even if the caller cancels now.
      return this.#remembered.remove(matches);
    });
  }

  /**
   * Rejects every remembered credential and empties the list. Entries whose rejection failed
   * stay in the list (so a later call retries them) and the call fails with `Io` naming them;
   * cancellation stops after the entry in flight.
   */
  forgetAll(o?: CallOptions): AsyncResult<void> {
    return this.#serial(async () => {
      const listed = await this.#remembered.list(o);
      if (!listed.ok) return listed;
      const done = new Set<string>();
      const failed: string[] = [];
      let stop: AppError | undefined;
      let firstCause: AppError | undefined;
      for (const entry of listed.value) {
        const aborted = abortedErr(o?.signal);
        if (aborted !== undefined) {
          stop = aborted.error;
          break;
        }
        const run = await this.#git('reject', entry, o);
        if (run.ok && run.value.code === 0) {
          done.add(entryId(entry));
        } else if (!run.ok && (run.error.code === 'Cancelled' || run.error.code === 'Timeout')) {
          stop = run.error;
          break;
        } else {
          failed.push(hostKey(entry));
          firstCause ??= run.ok ? this.#failure('reject', run.value) : run.error;
        }
      }
      if (done.size > 0) {
        const removed = await this.#remembered.remove((e) => done.has(entryId(e)));
        if (!removed.ok) return removed;
      }
      if (stop !== undefined) return err(stop);
      if (failed.length > 0) {
        return err(
          AppError.create({
            code: 'Io',
            message: {
              key: 'error.credentials.forgetFailed',
              fallback: 'Could not forget the credentials of {count} host(s).',
              params: { count: failed.length },
            },
            details: { hosts: failed },
            ...(firstCause === undefined ? {} : { cause: firstCause }),
          }),
        );
      }
      return ok(undefined);
    });
  }

  #serial<T>(task: () => Promise<Result<T>>): Promise<Result<T>> {
    const run = this.#queue.then(task, task);
    this.#queue = run.catch(() => undefined);
    return run;
  }

  #childEnv(): Record<string, string> {
    return gitChildEnv(this.#deps.env.inherited, this.#opts.env, this.#deps.env.platform);
  }

  async #git(
    verb: 'fill' | 'approve' | 'reject',
    cred: GitCredential,
    o: CallOptions | undefined,
  ): AsyncResult<Captured> {
    return runToCompletion(
      {
        spawner: this.#deps.spawner,
        clock: this.#deps.clock,
        executable: this.#opts.program ?? 'git',
        args: ['credential', verb],
        env: this.#childEnv(),
        cwd: this.#opts.cwd,
        stdin: new TextEncoder().encode(encodeCredential(cred)),
      },
      o,
    );
  }

  #failure(verb: string, run: Captured): AppError {
    return AppError.create({
      code: 'Io',
      message: {
        key: 'error.credentials.helperFailed',
        fallback: 'git credential {verb} failed.',
        params: { verb },
      },
      details: {
        ...(run.code === null ? {} : { exitCode: run.code }),
        ...(run.signal === null ? {} : { signal: run.signal }),
        command: ['credential', verb],
        stderrTail: run.stderr,
      },
    });
  }
}

function toEntry(c: GitCredential): RememberedHost {
  return {
    protocol: c.protocol,
    host: c.host,
    ...(c.path === undefined ? {} : { path: c.path }),
    ...(c.username === undefined ? {} : { username: c.username }),
  };
}

const entryId = (e: RememberedHost): string =>
  JSON.stringify([e.protocol, e.host, e.path ?? null, e.username ?? null]);
