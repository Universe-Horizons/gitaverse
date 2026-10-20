import { runGitOk } from './git-runner.js';
import type { Repo } from './types.js';

/**
 * Chaos helper: simulates another tool (a terminal, an IDE) changing the repository behind the
 * application's back. `fn` receives a function that runs `git <args>` in the repository with the
 * repository's isolated environment and the next counter date, throwing on a non-zero exit.
 */
export async function withExternalGit<T>(
  repo: Repo,
  fn: (git: (args: string[]) => Promise<void>) => Promise<T>,
): Promise<T> {
  const git = async (args: string[]): Promise<void> => {
    const date = repo.nextDate();
    await runGitOk(repo.gitExecutable, args, {
      cwd: repo.path,
      env: { ...repo.env, GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date },
    });
  };
  return fn(git);
}
