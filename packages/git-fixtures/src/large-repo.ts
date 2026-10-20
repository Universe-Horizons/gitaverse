import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdir, rename, rm, stat } from 'node:fs/promises';
import { join } from 'node:path';

import { seededRandom } from './bytes.js';
import { DateSequence } from './dates.js';
import { envRoot, type IsolatedGitEnv } from './env.js';
import { runGitOk, text } from './git-runner.js';
import { RepoImpl } from './repo.js';
import type { Repo } from './types.js';

export interface LargeRepoOptions {
  readonly commits: number;
  /** Extra branches besides `main`, each pointing at a pseudo-random commit of the main chain. */
  readonly branches: number;
  /** Number of distinct files; the first commit creates all of them. */
  readonly files: number;
  readonly seed: number;
  /** Directory of the cache of generated object databases (for example `.cache/repos`). */
  readonly cacheDir: string;
}

export interface LargeRepoResult {
  readonly repo: Repo;
  readonly cacheHit: boolean;
}

const GENERATOR_VERSION = 1;

/** Per-process counter that makes temporary and clone directory names unique. */
let cloneCounter = 0;

function checkOptions(o: LargeRepoOptions): void {
  const bad = (name: string, v: number, min: number): void => {
    if (!Number.isInteger(v) || v < min)
      throw new RangeError(`${name} must be an integer >= ${String(min)}, got ${String(v)}`);
  };
  bad('commits', o.commits, 1);
  bad('branches', o.branches, 0);
  bad('files', o.files, 1);
  bad('seed', o.seed, 0);
}

/** Cache key: a hash of everything that influences the generated object database. */
export function cacheKey(o: LargeRepoOptions): string {
  const payload = JSON.stringify([GENERATOR_VERSION, o.commits, o.branches, o.files, o.seed]);
  return createHash('sha256').update(payload).digest('hex').slice(0, 16);
}

const author = 'Fixture User <fixture@example.com>';

/** Streams a `git fast-import` script: one linear history plus branch resets, deterministic by seed. */
export function* fastImportStream(o: LargeRepoOptions): Generator<string> {
  const rnd = seededRandom(o.seed);
  const dates = new DateSequence();
  const pathOf = (i: number): string =>
    `dir-${String(i % 64).padStart(2, '0')}/file-${String(i).padStart(6, '0')}.txt`;
  for (let c = 1; c <= o.commits; c++) {
    const when = dates.next();
    const seconds = Math.floor(Date.parse(when.replace('+0000', 'Z')) / 1000);
    const message = `commit ${String(c)}\n`;
    let out = `commit refs/heads/main\nmark :${String(c)}\n`;
    out += `author ${author} ${String(seconds)} +0000\ncommitter ${author} ${String(seconds)} +0000\n`;
    out += `data ${String(Buffer.byteLength(message))}\n${message}`;
    if (c > 1) out += `from :${String(c - 1)}\n`;
    const touched = new Set<number>();
    if (c === 1) for (let i = 0; i < o.files; i++) touched.add(i);
    else
      for (let k = 0; k < 1 + Math.floor(rnd() * 3); k++) touched.add(Math.floor(rnd() * o.files));
    for (const i of touched) {
      const content = `file ${String(i)} at revision ${String(c)}\n`;
      out += `M 100644 inline ${pathOf(i)}\ndata ${String(Buffer.byteLength(content))}\n${content}`;
    }
    yield `${out}\n`;
  }
  for (let b = 0; b < o.branches; b++) {
    const mark = 1 + Math.floor(rnd() * o.commits);
    yield `reset refs/heads/feature-${String(b)}\nfrom :${String(mark)}\n\n`;
  }
}

async function importInto(gitDir: string, fx: IsolatedGitEnv, o: LargeRepoOptions): Promise<void> {
  await runGitOk(fx.git, ['init', '-q', '--bare', gitDir], { env: fx.env });
  await new Promise<void>((resolve, reject) => {
    const child = spawn(fx.git, ['fast-import', '--quiet', '--done'], {
      cwd: gitDir,
      env: { ...fx.env },
      stdio: ['pipe', 'ignore', 'pipe'],
      windowsHide: true,
    });
    let stderr = '';
    child.stderr.on('data', (c: Buffer) => {
      stderr += c.toString('utf8');
    });
    child.on('error', reject);
    child.on('close', (code) => {
      if (code === 0) resolve();
      else reject(new Error(`git fast-import failed (${String(code)}): ${stderr}`));
    });
    child.stdin.on('error', () => undefined); // the close handler reports the failure
    void (async () => {
      let buffer = '';
      for (const chunk of fastImportStream(o)) {
        buffer += chunk;
        if (buffer.length >= 1 << 20) {
          if (!child.stdin.write(buffer)) await new Promise((r) => child.stdin.once('drain', r));
          buffer = '';
        }
      }
      child.stdin.end(`${buffer}done\n`);
    })();
  });
}

async function exists(path: string): Promise<boolean> {
  try {
    await stat(path);
    return true;
  } catch {
    return false;
  }
}

/** Generates large repositories through `git fast-import` and caches them by parameter hash. */
// A class with static methods is the public shape the plan mandates (`LargeRepoGenerator.generate`).
// eslint-disable-next-line @typescript-eslint/no-extraneous-class
export class LargeRepoGenerator {
  /**
   * Returns a fresh, writable clone (all branches, checked out `main`) of the cached repository
   * for these parameters, generating the cache entry first when it does not exist.
   */
  static async generate(opts: LargeRepoOptions, env: IsolatedGitEnv): Promise<Repo> {
    return (await LargeRepoGenerator.generateWithInfo(opts, env)).repo;
  }

  /** Like {@link generate} but also reports whether the cache already had the repository. */
  static async generateWithInfo(
    opts: LargeRepoOptions,
    env: IsolatedGitEnv,
  ): Promise<LargeRepoResult> {
    checkOptions(opts);
    await mkdir(opts.cacheDir, { recursive: true });
    const cached = join(opts.cacheDir, `${cacheKey(opts)}.git`);
    const cacheHit = await exists(join(cached, 'HEAD'));
    cloneCounter += 1;
    const unique = `${String(process.pid)}-${String(cloneCounter)}`;
    if (!cacheHit) {
      const tmp = `${cached}.tmp-${unique}`;
      try {
        await importInto(tmp, env, opts);
        try {
          await rename(tmp, cached);
        } catch (e) {
          // A concurrent process won the race; its entry is equivalent.
          if (!(await exists(join(cached, 'HEAD')))) throw e;
        }
      } finally {
        await rm(tmp, { recursive: true, force: true });
      }
    }
    const parent = join(envRoot(env), 'repos');
    await mkdir(parent, { recursive: true });
    const path = join(parent, `large-${cacheKey(opts)}-${unique}`);
    await runGitOk(env.git, ['clone', '-q', '--local', '--bare', cached, join(path, '.git')], {
      env: env.env,
    });
    const repo = new RepoImpl({
      fixtureEnv: env,
      path,
      bare: false,
      objectFormat: 'sha1',
      labels: new Map(),
      dates: new DateSequence(),
      ownedDirs: [],
      children: [],
      remotes: {},
    });
    await repo.run(['config', 'core.bare', 'false']);
    await repo.run(['reset', '-q', '--hard', 'HEAD']);
    repo.labels.set('first', text(await repo.run(['rev-list', '--max-parents=0', 'main'])));
    repo.labels.set('tip', text(await repo.run(['rev-parse', 'main'])));
    await repo.resolveDirs();
    return { repo, cacheHit };
  }
}
