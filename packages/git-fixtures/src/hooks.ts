/** Content of a git hook file. */
export interface HookOptions {
  /** Exit status the hook ends with. Default 0. A non-zero status makes git abort the operation. */
  readonly exit?: number;
  /** Target platform; only changes the file mode decision, content is always LF-only `sh`. */
  readonly platform?: NodeJS.Platform;
}

/**
 * Builds a portable hook file: `sh` script with LF line endings (git for Windows runs hooks with
 * its bundled `sh`, which rejects CRLF), a shebang when missing, and a final `exit N`.
 */
export function buildHookScript(script: string, o: HookOptions = {}): string {
  const exit = o.exit ?? 0;
  if (!Number.isInteger(exit) || exit < 0 || exit > 255) {
    throw new RangeError(`hook exit status must be an integer in 0..255, got ${String(exit)}`);
  }
  let body = script.replace(/\r\n?/g, '\n');
  if (!body.startsWith('#!')) body = `#!/bin/sh\n${body}`;
  if (!body.endsWith('\n')) body += '\n';
  return `${body}exit ${String(exit)}\n`;
}

/** Hook file mode: executable on POSIX; Windows has no exec bit and git runs hooks regardless. */
export function hookFileMode(platform: NodeJS.Platform = process.platform): number {
  return platform === 'win32' ? 0o644 : 0o755;
}
