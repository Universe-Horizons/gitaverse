/** `MergeToolPort` with real processes: a scripted "merge tool" stands in for Meld, KDiff3, … */
import { existsSync } from 'node:fs';
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { unsafeRepoRelativePath, type RepositoryInfo } from '@git-averse/domain';
import { CatFileBatchPool } from '@git-averse/git-cli-exec';
import {
  RepoFixture,
  isOs,
  makeIsolatedGitEnv,
  type IsolatedGitEnv,
  type Repo,
} from '@git-averse/git-fixtures';

import { conflictScenarios, type ConflictScenarioName } from './__fixtures__/conflict-scenarios.js';
import { infoOf, rewriteIntStack, unwrap, type RewriteIntStack } from './__fixtures__/int-stack.js';
import { createGitCliRewriteEngine } from './engine.js';
import type { MergeToolCommand } from './types.js';

let env: IsolatedGitEnv;
let stack: RewriteIntStack;
let toolDir: string;
const repos: Repo[] = [];

beforeAll(async () => {
  env = await makeIsolatedGitEnv();
  stack = await rewriteIntStack(env);
  toolDir = join(env.home, 'tools');
  await mkdir(toolDir, { recursive: true });
  // args: <log> <exit> BASE LOCAL REMOTE MERGED
  await writeFile(
    join(toolDir, 'merge.sh'),
    [
      'log="$1"; code="$2"; shift 2',
      'printf "%s\\n" "$@" > "$log"',
      'ls "$(dirname "$1")" >> "$log"',
      'cat "$1" > "$log.base"',
      'if [ "$code" = keep ]; then exit 0; fi',
      'if [ "$code" = sleep ]; then sleep 30; exit 0; fi',
      'cat "$2" "$3" > "$4"',
      'exit "$code"',
      '',
    ].join('\n'),
  );
});

afterAll(async () => {
  await stack.engine.dispose();
  for (const r of repos) await r.dispose();
  await env.dispose();
});

async function build(name: ConflictScenarioName): Promise<{ repo: Repo; info: RepositoryInfo }> {
  const repo = await conflictScenarios[name](RepoFixture.in(env)).build();
  repos.push(repo);
  await repo.git(['merge', 'theirs'], { expectFail: true });
  return { repo, info: infoOf(repo, `tool-${String(repos.length)}`) };
}

function tool(log: string, code: string, trustExitCode?: boolean): MergeToolCommand {
  return {
    executable: '/bin/sh',
    args: [join(toolDir, 'merge.sh'), log, code, '$BASE', '${LOCAL}', '$REMOTE', '--out=$MERGED'],
    ...(trustExitCode === undefined ? {} : { trustExitCode }),
  };
}

describe.skipIf(isOs('win32'))('merge tool launch', () => {
  it('passes the three stages and the worktree file, then removes the temporary files', async () => {
    const { repo, info } = await build('content');
    const log = join(repo.path, '..', 'tool-1.log');
    // The script writes to "$4" which is "--out=<path>": strip the prefix through a wrapper.
    const out = unwrap(
      await stack.engine.mergeTool.launch(info, unsafeRepoRelativePath('f.txt'), {
        executable: '/bin/sh',
        args: [
          '-c',
          'f="$4"; exec sh "$0" "$5" 0 "$1" "$2" "$3" "${f#--out=}"',
          join(toolDir, 'merge.sh'),
          '$BASE',
          '$LOCAL',
          '$REMOTE',
          '--out=$MERGED',
          log,
        ],
      }),
    );
    expect(out).toEqual({ exitCode: 0, resolved: true });
    const lines = (await readFile(log, 'utf8')).split('\n');
    const [base, local, remote, merged] = lines;
    expect(base).toMatch(/f_BASE_\d+\.txt$/);
    expect(local).toMatch(/f_LOCAL_\d+\.txt$/);
    expect(remote).toMatch(/f_REMOTE_\d+\.txt$/);
    expect(merged).toBe(join(repo.path, 'f.txt'));
    expect(
      lines
        .slice(4)
        .filter((l) => l !== '')
        .sort(),
    ).toEqual([base, local, remote].map((p) => p?.slice(p.lastIndexOf('/') + 1)).sort());
    expect(await readFile(`${log}.base`, 'utf8')).toBe('line 1\nline 2\nline 3\nline 4\nline 5\n');
    expect(await readFile(join(repo.path, 'f.txt'), 'utf8')).toBe(
      'line 1\nline 2\nours 3\nline 4\nline 5\nline 1\nline 2\ntheirs 3\nline 4\nline 5\n',
    );
    const tmp = join(repo.gitDir, 'git-averse', 'mergetool');
    expect(existsSync(tmp) ? await readdir(tmp) : []).toEqual([]);
    // Launching does not resolve: the path stays conflicted until markResolved.
    expect(unwrap(await stack.engine.conflicts.list(info)).map((c) => c.path)).toEqual(['f.txt']);
  });

  it('expands ${NAME} and $NAME forms and gives an empty base for add/add', async () => {
    const { repo, info } = await build('add-add');
    const log = join(repo.path, '..', 'tool-2.log');
    const out = unwrap(
      await stack.engine.mergeTool.launch(info, unsafeRepoRelativePath('new.txt'), {
        executable: '/bin/sh',
        args: [join(toolDir, 'merge.sh'), log, '0', '${BASE}', '$LOCAL', '${REMOTE}', '$MERGED'],
      }),
    );
    expect(out.resolved).toBe(true);
    expect(await readFile(`${log}.base`, 'utf8')).toBe('');
    expect(await readFile(join(repo.path, 'new.txt'), 'utf8')).toBe('ours\ntheirs\n');
  });

  it('without trustExitCode, an unchanged file is not resolved; with it, the exit code decides', async () => {
    const { repo, info } = await build('content');
    const path = unsafeRepoRelativePath('f.txt');
    const log = join(repo.path, '..', 'tool-3.log');
    const plain = (code: string, trust?: boolean): MergeToolCommand => ({
      executable: '/bin/sh',
      args: [join(toolDir, 'merge.sh'), log, code, '$BASE', '$LOCAL', '$REMOTE', '$MERGED'],
      ...(trust === undefined ? {} : { trustExitCode: trust }),
    });
    expect(unwrap(await stack.engine.mergeTool.launch(info, path, plain('keep')))).toEqual({
      exitCode: 0,
      resolved: false,
    });
    expect(unwrap(await stack.engine.mergeTool.launch(info, path, plain('keep', true)))).toEqual({
      exitCode: 0,
      resolved: true,
    });
    expect(unwrap(await stack.engine.mergeTool.launch(info, path, plain('1', true)))).toEqual({
      exitCode: 1,
      resolved: false,
    });
  });

  it('cancellation kills the tool and cleans up', async () => {
    const { repo, info } = await build('content');
    const log = join(repo.path, '..', 'tool-4.log');
    const ac = new AbortController();
    const started = Date.now();
    setTimeout(() => {
      ac.abort();
    }, 300);
    const r = await stack.engine.mergeTool.launch(
      info,
      unsafeRepoRelativePath('f.txt'),
      {
        executable: '/bin/sh',
        args: [join(toolDir, 'merge.sh'), log, 'sleep', '$BASE', '$LOCAL', '$REMOTE', '$MERGED'],
      },
      { signal: ac.signal },
    );
    expect(r.ok ? 'ok' : r.error.code).toBe('Cancelled');
    expect(Date.now() - started).toBeLessThan(10_000);
    const tmp = join(repo.gitDir, 'git-averse', 'mergetool');
    expect(existsSync(tmp) ? await readdir(tmp) : []).toEqual([]);
  });

  it('refuses deletions and submodules, and reports a missing tool', async () => {
    const del = await build('delete-modify');
    const r1 = await stack.engine.mergeTool.launch(
      del.info,
      unsafeRepoRelativePath('f.txt'),
      tool('x', '0'),
    );
    expect(r1.ok ? 'ok' : r1.error.details['reason']).toBe('mergeToolUnsupported');
    const sub = await build('submodule');
    const r2 = await stack.engine.mergeTool.launch(
      sub.info,
      unsafeRepoRelativePath('sub'),
      tool('x', '0'),
    );
    expect(r2.ok ? 'ok' : r2.error.code).toBe('PreconditionFailed');
    const content = await build('content');
    const r3 = await stack.engine.mergeTool.launch(content.info, unsafeRepoRelativePath('f.txt'), {
      executable: join(toolDir, 'no-such-tool'),
      args: [],
    });
    expect(r3.ok).toBe(false);
    expect(existsSync(join(content.repo.gitDir, 'git-averse', 'mergetool', '1'))).toBe(false);
  });

  it('is Unsupported without a process spawner', async () => {
    const { info } = await build('content');
    const engine = createGitCliRewriteEngine({
      installation: stack.installation,
      executor: stack.executor,
      fs: stack.fs,
      clock: stack.clock,
      logger: stack.logger,
      pool: (repo) =>
        new CatFileBatchPool(stack.executor, repo, {
          max: 1,
          idleMs: 1000,
          inlineMaxBytes: 1024,
          installation: stack.installation,
          clock: stack.clock,
        }),
    });
    const r = await engine.mergeTool.launch(info, unsafeRepoRelativePath('f.txt'), tool('x', '0'));
    expect(r.ok ? 'ok' : r.error.code).toBe('Unsupported');
    await engine.dispose();
    await engine.dispose();
  });
});
