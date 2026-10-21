/** Default shell per platform. */
import { isAbsolute as posixAbsolute } from 'node:path/posix';

import type { EnvPort } from '@git-averse/ports';

import type { ShellSpec } from './pty-port.js';

const winAbsolute = (p: string): boolean => /^(?:[A-Za-z]:[\\/]|\\\\)/.test(p);

/**
 * The user's shell: `$SHELL` when it is an absolute path (POSIX), `%COMSPEC%` on Windows, else
 * `/bin/zsh` (macOS), `/bin/bash` (Linux) or `powershell.exe` (Windows). Interactive and login
 * behaviour is left to the shell's own defaults, so no arguments are passed.
 */
export function selectShell(env: EnvPort): ShellSpec {
  switch (env.platform) {
    case 'win32': {
      const comspec = usable(env.get('COMSPEC'), winAbsolute);
      return { executable: comspec ?? 'powershell.exe', args: [] };
    }
    case 'darwin':
      return { executable: usable(env.get('SHELL'), posixAbsolute) ?? '/bin/zsh', args: [] };
    case 'linux':
      return { executable: usable(env.get('SHELL'), posixAbsolute) ?? '/bin/bash', args: [] };
  }
}

function usable(v: string | undefined, isAbsolute: (p: string) => boolean): string | undefined {
  if (v === undefined || v === '' || v.includes('\0') || !isAbsolute(v)) return undefined;
  return v;
}
