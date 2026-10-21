/**
 * A one-shot `SSH_ASKPASS` helper, so that a passphrase reaches `ssh-keygen` without ever being
 * part of argv. The script prints the value of an environment variable of the child and is
 * deleted right after the call.
 */
import { randomBytes } from 'node:crypto';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

import { AppError, err, ok, type Result } from '@git-averse/kernel';

/** Name of the child environment variable the script prints. */
export const PASSPHRASE_VARIABLE = 'GIT_AVERSE_SSH_PASSPHRASE';

/** A created helper; `dispose` removes it (never throws). */
export interface AskpassScript {
  /** Absolute path of the executable script. */
  readonly path: string;
  dispose(): Promise<void>;
}

/** Creates the helper under `tmpDir` for `platform`. Replaceable for tests. */
export type AskpassFactory = (tmpDir: string, platform: string) => Promise<Result<AskpassScript>>;

/** The script text: POSIX `sh`, or a Windows batch file using delayed expansion. */
export function askpassScriptText(platform: string): string {
  return platform === 'win32'
    ? `@echo off\r\nsetlocal enabledelayedexpansion\r\necho(!${PASSPHRASE_VARIABLE}!\r\n`
    : `#!/bin/sh\nprintf '%s\\n' "$${PASSPHRASE_VARIABLE}"\n`;
}

/** Default factory: a private (0700) temporary directory holding one executable script. */
export const createTempAskpass: AskpassFactory = async (tmpDir, platform) => {
  let dir: string | undefined;
  try {
    dir = await mkdtemp(join(tmpDir, `git-averse-askpass-${randomBytes(4).toString('hex')}-`));
    const path = join(dir, platform === 'win32' ? 'askpass.cmd' : 'askpass.sh');
    await writeFile(path, askpassScriptText(platform), { mode: 0o700 });
    const created = dir;
    return ok({
      path,
      dispose: async () => {
        try {
          await rm(created, { recursive: true, force: true });
        } catch {
          // Best effort: the directory is private and holds no secret.
        }
      },
    });
  } catch (e: unknown) {
    if (dir !== undefined) await rm(dir, { recursive: true, force: true }).catch(() => undefined);
    return err(
      AppError.create({
        code: 'Io',
        message: {
          key: 'error.ssh.askpass',
          fallback: 'Could not prepare the passphrase helper for ssh-keygen.',
        },
        cause: e,
      }),
    );
  }
};
