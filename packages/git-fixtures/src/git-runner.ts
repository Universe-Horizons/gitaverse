import { spawn } from 'node:child_process';

/** Result of one git invocation. */
export interface GitRun {
  readonly stdout: Uint8Array;
  readonly stderr: string;
  readonly code: number;
}

export interface GitRunOptions {
  readonly cwd?: string;
  readonly env: Readonly<Record<string, string>>;
  readonly stdin?: string | Uint8Array;
  /** Kill the process after this many milliseconds. Default 120 000. */
  readonly timeoutMs?: number;
}

/** Error thrown by fixtures when git exits non-zero where success was required. */
export class GitFixtureError extends Error {
  override readonly name = 'GitFixtureError';
  constructor(
    message: string,
    readonly args: readonly string[],
    readonly code: number,
    readonly stderr: string,
  ) {
    super(message);
  }
}

/** Runs `git <args>` and resolves with its output; never rejects on a non-zero exit status. */
export function runGit(git: string, args: readonly string[], o: GitRunOptions): Promise<GitRun> {
  return new Promise((resolve, reject) => {
    const child = spawn(git, [...args], {
      cwd: o.cwd,
      env: { ...o.env },
      stdio: ['pipe', 'pipe', 'pipe'],
      windowsHide: true,
    });
    const out: Buffer[] = [];
    const errChunks: Buffer[] = [];
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      child.kill('SIGKILL');
    }, o.timeoutMs ?? 120_000);
    child.stdout.on('data', (c: Buffer) => out.push(c));
    child.stderr.on('data', (c: Buffer) => errChunks.push(c));
    child.on('error', (e) => {
      clearTimeout(timer);
      reject(e);
    });
    child.on('close', (code, signal) => {
      clearTimeout(timer);
      const stderr = Buffer.concat(errChunks).toString('utf8');
      if (timedOut) {
        reject(new GitFixtureError(`git ${args.join(' ')} timed out`, args, -1, stderr));
        return;
      }
      const stdout = Buffer.concat(out);
      resolve({
        stdout: new Uint8Array(stdout.buffer, stdout.byteOffset, stdout.byteLength),
        stderr,
        code: code ?? (signal === null ? -1 : 128),
      });
    });
    // A hook or an early exit can close stdin before we finish writing; that is not an error here.
    child.stdin.on('error', () => undefined);
    child.stdin.end(o.stdin === undefined ? undefined : Buffer.from(o.stdin));
  });
}

/** Like {@link runGit} but throws {@link GitFixtureError} on a non-zero exit status. */
export async function runGitOk(
  git: string,
  args: readonly string[],
  o: GitRunOptions,
): Promise<GitRun> {
  const r = await runGit(git, args, o);
  if (r.code !== 0) {
    throw new GitFixtureError(
      `git ${args.join(' ')} failed with exit code ${String(r.code)}: ${r.stderr.trim()}`,
      args,
      r.code,
      r.stderr,
    );
  }
  return r;
}

/** Decodes stdout as UTF-8 and trims the trailing newline. */
export function text(r: GitRun): string {
  return Buffer.from(r.stdout)
    .toString('utf8')
    .replace(/\r?\n$/, '');
}
