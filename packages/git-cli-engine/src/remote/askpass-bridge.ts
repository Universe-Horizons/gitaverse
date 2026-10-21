/**
 * `AskpassBridge` (Bridge pattern): git and ssh call back into our process for credentials.
 *
 * `start(handler)` creates a private directory with a tiny helper program and a local listener
 * (a Unix socket inside that 0700 directory, a named pipe on Windows, or loopback TCP when the
 * socket path would be too long). The returned environment points `GIT_ASKPASS` and
 * `SSH_ASKPASS` (with `SSH_ASKPASS_REQUIRE=force`) at the helper. When git needs a user name,
 * password or passphrase it runs the helper with the prompt; the helper sends the prompt and a
 * random session token to the listener, our handler answers, and the helper prints the answer
 * on stdout for git. The answer travels only through that private channel and git's pipe; it is
 * never logged, put in argv, in the environment or in an error.
 */
import { randomBytes as nodeRandomBytes, timingSafeEqual } from 'node:crypto';
import { chmod, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer, type AddressInfo, type Server, type Socket } from 'node:net';
import { posix, win32 } from 'node:path';

import {
  AppError,
  err,
  ok,
  redact,
  type AsyncResult,
  type Logger,
  type Release,
  type Secret,
} from '@git-averse/kernel';
import type { ClockPort, Platform } from '@git-averse/ports';

import type { AskpassHandler, AskpassKind, AskpassRequest, AskpassSession } from './types.js';

/** Dependencies of {@link AskpassBridge}. */
export interface AskpassBridgeDeps {
  /** Parent of the private helper directory (the host's temporary directory). */
  readonly tmpDir: string;
  /**
   * A Node.js-compatible executable that runs the helper script: the host's `process.execPath`
   * (Electron works too: the launcher sets `ELECTRON_RUN_AS_NODE=1`).
   */
  readonly runtime: { readonly executable: string };
  readonly platform: Platform;
  readonly clock: ClockPort;
  readonly logger: Logger;
  /** How long one prompt may wait for the handler (default 5 minutes); then it is declined. */
  readonly requestTimeoutMs?: number;
  /** Randomness for the directory suffix and the session token (default `node:crypto`). */
  readonly randomBytes?: (n: number) => Uint8Array;
}

/** Longest request line accepted from a helper. */
const maxRequestBytes = 64 * 1024;
/** Longest prompt kept (UTF-16 units). */
const maxPromptChars = 4096;
/** Unix socket paths longer than this fall back to loopback TCP (sun_path is 104–108 bytes). */
const maxSocketPathBytes = 100;
const defaultRequestTimeoutMs = 5 * 60_000;

function hex(bytes: Uint8Array): string {
  let s = '';
  for (const b of bytes) s += b.toString(16).padStart(2, '0');
  return s;
}

function redactedText(s: string): string {
  const r = redact(s);
  return typeof r === 'string' ? r : '';
}

function hostOf(url: string): string | undefined {
  const m = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/(?:([^/?#@\s]*)@)?([^/?#:\s]+)/.exec(url);
  return m?.[2];
}

function userOf(url: string): string | undefined {
  const m = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/([^/?#@:\s]+)(?::[^/?#@\s]*)?@/.exec(url);
  return m?.[1];
}

/**
 * Classifies a prompt from git (`Username for 'https://host': `, `Password for
 * 'https://user@host': `) or ssh (`Enter passphrase for key '/k': `, `user@host's password: `,
 * host key confirmation). Unknown prompts are `other`. URLs are redacted.
 */
export function classifyPrompt(prompt: string): AskpassRequest {
  const p = prompt.length > maxPromptChars ? prompt.slice(0, maxPromptChars) : prompt;
  const shown = redactedText(p);
  const git = /^(Username|Password) for '([^']*)':\s*$/.exec(p.trim());
  if (git !== null) {
    const kind: AskpassKind = git[1] === 'Username' ? 'username' : 'password';
    const raw = git[2] ?? '';
    const host = hostOf(raw);
    const username = userOf(raw);
    return {
      kind,
      prompt: shown,
      url: redactedText(raw),
      ...(host === undefined ? {} : { host }),
      ...(username === undefined ? {} : { username }),
    };
  }
  const key = /Enter passphrase for (?:key )?'([^']*)'/.exec(p);
  if (key !== null) return { kind: 'passphrase', prompt: shown, keyPath: key[1] ?? '' };
  if (/Enter passphrase/i.test(p)) return { kind: 'passphrase', prompt: shown };
  const ssh = /([^\s@']+)@([^\s']+)'s password:\s*$/.exec(p.trim());
  if (ssh !== null) {
    return { kind: 'password', prompt: shown, username: ssh[1] ?? '', host: ssh[2] ?? '' };
  }
  if (p.includes('continue connecting (yes/no')) return { kind: 'hostKey', prompt: shown };
  if (/password/i.test(p)) return { kind: 'password', prompt: shown };
  return { kind: 'other', prompt: shown };
}

/** The helper program (CommonJS, run by the runtime); exported for tests. */
export function helperScript(timeoutMs: number): string {
  return `'use strict';
const net = require('net');
const address = process.env.GIT_AVERSE_ASKPASS_SOCKET;
const token = process.env.GIT_AVERSE_ASKPASS_TOKEN;
if (!address || !token) process.exit(1);
const prompt = process.argv.slice(2).join(' ');
const fail = () => process.exit(1);
setTimeout(fail, ${String(timeoutMs)}).unref();
const tcp = /^tcp:([^:]+):(\\d+)$/.exec(address);
const socket = tcp ? net.createConnection(Number(tcp[2]), tcp[1]) : net.createConnection(address);
let buffer = '';
socket.setEncoding('utf8');
socket.on('connect', () => {
  socket.write(JSON.stringify({ v: 1, token, prompt }) + '\\n');
});
socket.on('data', (data) => {
  buffer += data;
  const end = buffer.indexOf('\\n');
  if (end < 0) return;
  let reply;
  try {
    reply = JSON.parse(buffer.slice(0, end));
  } catch (e) {
    fail();
    return;
  }
  socket.destroy();
  if (reply && reply.ok === true && typeof reply.answer === 'string') {
    process.stdout.write(reply.answer + '\\n', () => process.exit(0));
  } else {
    fail();
  }
});
socket.on('error', fail);
socket.on('close', () => {
  if (buffer.indexOf('\\n') < 0) fail();
});
`;
}

function shQuote(s: string): string {
  return `'${s.replace(/'/g, `'\\''`)}'`;
}

/**
 * The launcher git runs (`GIT_ASKPASS` must name one executable without arguments).
 *
 * It is a POSIX `sh` script on every platform. On Windows a `.cmd` launcher would have to
 * forward the prompt with `%*`, and cmd.exe expands that before it parses `&`, `|` and quotes,
 * while the prompt carries text a repository controls (URL user names from `.gitmodules`,
 * redirect targets): a prompt containing `"&calc&` would run commands. Git for Windows runs
 * shebang scripts through its bundled `sh` (the same way it runs hooks), and its bundled ssh
 * (an MSYS program) does too; `"$@"` forwards the prompt verbatim without any shell parsing.
 * A non-MSYS ssh (Win32-OpenSSH) cannot run the script and fails closed: no credentials are
 * offered and git reports AuthFailed. MSYS argument conversion is disabled so the prompt and
 * the helper path reach the Windows runtime unchanged.
 */
export function launcherScript(platform: Platform, runtime: string, helper: string): string {
  if (platform === 'win32') {
    const slash = (p: string): string => p.replace(/\\/g, '/');
    return (
      `#!/bin/sh\nMSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL='*' ELECTRON_RUN_AS_NODE=1 ` +
      `exec ${shQuote(slash(runtime))} ${shQuote(slash(helper))} "$@"\n`
    );
  }
  return `#!/bin/sh\nELECTRON_RUN_AS_NODE=1 exec ${shQuote(runtime)} ${shQuote(helper)} "$@"\n`;
}

function ioError(key: string, fallback: string, cause: unknown): AppError {
  return AppError.create({ code: 'Io', message: { key: `error.askpass.${key}`, fallback }, cause });
}

interface Pending {
  readonly controller: AbortController;
  readonly timer: Release;
}

/** One running bridge; see {@link AskpassBridge.start}. */
export class AskpassBridgeSession implements AskpassSession {
  readonly env: Readonly<Record<string, string>>;
  /** Settles once the listener is closed and the helper directory deleted. */
  readonly closed: Promise<void>;
  readonly #server: Server;
  readonly #sockets = new Set<Socket>();
  readonly #pending = new Set<Pending>();
  readonly #closed: () => void;
  readonly #dir: string;
  readonly #token: Uint8Array;
  readonly #handler: AskpassHandler;
  readonly #deps: AskpassBridgeDeps;
  #released = false;

  /** Created by {@link AskpassBridge.start}. */
  constructor(
    env: Readonly<Record<string, string>>,
    server: Server,
    dir: string,
    token: Uint8Array,
    handler: AskpassHandler,
    deps: AskpassBridgeDeps,
  ) {
    this.env = env;
    this.#server = server;
    this.#dir = dir;
    this.#token = token;
    this.#handler = handler;
    this.#deps = deps;
    let resolve: () => void = () => undefined;
    this.closed = new Promise<void>((r) => {
      resolve = r;
    });
    this.#closed = resolve;
    server.on('connection', (socket) => {
      this.#accept(socket);
    });
  }

  get pending(): number {
    return this.#pending.size;
  }

  release(): void {
    if (this.#released) return;
    this.#released = true;
    for (const p of this.#pending) p.controller.abort(AppError.cancelled());
    for (const s of this.#sockets) s.destroy();
    this.#server.close(() => {
      void rm(this.#dir, { recursive: true, force: true }).then(
        () => {
          this.#closed();
        },
        (e: unknown) => {
          this.#deps.logger.warn('askpass.cleanupFailed', { cause: String(e) });
          this.#closed();
        },
      );
    });
  }

  #accept(socket: Socket): void {
    if (this.#released) {
      socket.destroy();
      return;
    }
    this.#sockets.add(socket);
    let buffer = '';
    let handled = false;
    socket.setEncoding('utf8');
    socket.on('error', () => undefined);
    socket.on('close', () => {
      this.#sockets.delete(socket);
    });
    socket.on('data', (chunk: string) => {
      if (handled) return;
      buffer += chunk;
      if (buffer.length > maxRequestBytes) {
        handled = true;
        socket.destroy();
        return;
      }
      const end = buffer.indexOf('\n');
      if (end < 0) return;
      handled = true;
      void this.#serve(socket, buffer.slice(0, end));
    });
  }

  #tokenMatches(candidate: unknown): boolean {
    if (typeof candidate !== 'string' || !/^[0-9a-f]+$/.test(candidate)) return false;
    // Exact length: `new Uint8Array(65 / 2)` truncates, so a token plus one digit would pass.
    if (candidate.length !== this.#token.length * 2) return false;
    const given = new Uint8Array(this.#token.length);
    for (let i = 0; i < given.length; i++)
      given[i] = parseInt(candidate.slice(i * 2, i * 2 + 2), 16);
    return timingSafeEqual(given, this.#token);
  }

  async #serve(socket: Socket, line: string): Promise<void> {
    const reply = (answer: Secret | null): void => {
      const payload = answer === null ? { ok: false } : { ok: true, answer };
      if (!socket.destroyed) socket.end(`${JSON.stringify(payload)}\n`);
    };
    let message: unknown;
    try {
      message = JSON.parse(line);
    } catch {
      // A malformed request is declined (the helper then fails and git reports AuthFailed).
      reply(null);
      return;
    }
    const m = typeof message === 'object' && message !== null ? message : {};
    const token: unknown = Reflect.get(m, 'token');
    const prompt: unknown = Reflect.get(m, 'prompt');
    if (!this.#tokenMatches(token) || typeof prompt !== 'string') {
      this.#deps.logger.warn('askpass.rejected', { reason: 'badRequest' });
      reply(null);
      return;
    }
    const request = classifyPrompt(prompt);
    const controller = new AbortController();
    const timeoutMs = this.#deps.requestTimeoutMs ?? defaultRequestTimeoutMs;
    const timer = this.#deps.clock.setTimeout(() => {
      controller.abort(AppError.timeout(timeoutMs));
    }, timeoutMs);
    const entry: Pending = { controller, timer };
    this.#pending.add(entry);
    const onClose = (): void => {
      controller.abort(AppError.cancelled());
    };
    socket.once('close', onClose);
    this.#deps.logger.debug('askpass.request', { kind: request.kind, host: request.host });
    let answer: Secret | null = null;
    try {
      const r = await this.#handler(request, { signal: controller.signal });
      if (r.ok && r.value !== null && !controller.signal.aborted) {
        answer = /[\r\n\0]/.test(r.value) ? null : r.value;
      }
    } catch (e: unknown) {
      // A throwing handler is a defect in the caller; the prompt is declined, not the process.
      this.#deps.logger.error('askpass.handlerFailed', { cause: String(e) });
    } finally {
      timer.release();
      this.#pending.delete(entry);
      socket.off('close', onClose);
    }
    reply(answer);
  }
}

/**
 * Starts askpass sessions. One session serves any number of git commands; release it when the
 * operation (or the application) ends.
 */
export class AskpassBridge {
  readonly #deps: AskpassBridgeDeps;

  constructor(deps: AskpassBridgeDeps) {
    this.#deps = deps;
  }

  /**
   * Creates the helper files and the listener and returns the session.
   *
   * @returns Err with Io when the directory, the files or the listener cannot be created
   * (nothing is left behind), or InvalidArgument when the runtime path contains control
   * characters (it cannot be written on one launcher line).
   */
  async start(
    handler: AskpassHandler,
  ): AsyncResult<AskpassSession & { readonly closed: Promise<void> }> {
    const d = this.#deps;
    const path = d.platform === 'win32' ? win32 : posix;
    // eslint-disable-next-line no-control-regex -- control characters are what is refused
    if (/[\x00-\x1f\x7f]/.test(d.runtime.executable)) {
      return err(
        AppError.create({
          code: 'InvalidArgument',
          message: {
            key: 'error.askpass.runtime',
            fallback: 'The runtime path cannot be used in the askpass launcher.',
          },
        }),
      );
    }
    const random = d.randomBytes ?? ((n: number) => new Uint8Array(nodeRandomBytes(n)));
    let dir: string;
    try {
      dir = await mkdtemp(path.join(d.tmpDir, 'git-averse-askpass-'));
    } catch (e: unknown) {
      return err(ioError('directory', 'The askpass directory could not be created.', e));
    }
    const token = random(32);
    const helper = path.join(dir, 'askpass.cjs');
    const launcher = path.join(dir, 'askpass.sh');
    const timeoutMs = (d.requestTimeoutMs ?? defaultRequestTimeoutMs) + 10_000;
    const server = createServer();
    try {
      await writeFile(helper, helperScript(timeoutMs), { mode: 0o600 });
      await writeFile(launcher, launcherScript(d.platform, d.runtime.executable, helper), {
        mode: 0o700,
      });
      await chmod(launcher, 0o700);
      const address = await listen(server, d.platform, dir, path, random);
      const env: Record<string, string> = {
        GIT_ASKPASS: launcher,
        SSH_ASKPASS: launcher,
        SSH_ASKPASS_REQUIRE: 'force',
        GIT_AVERSE_ASKPASS_SOCKET: address,
        GIT_AVERSE_ASKPASS_TOKEN: hex(token),
      };
      return ok(new AskpassBridgeSession(Object.freeze(env), server, dir, token, handler, d));
    } catch (e: unknown) {
      server.close();
      await rm(dir, { recursive: true, force: true }).catch(() => undefined);
      return err(ioError('listen', 'The askpass listener could not be started.', e));
    }
  }
}

/** Binds the listener and returns the address the helper connects to. */
async function listen(
  server: Server,
  platform: Platform,
  dir: string,
  path: typeof posix,
  random: (n: number) => Uint8Array,
): Promise<string> {
  const bind = (target: string | { host: string; port: number }): Promise<void> =>
    new Promise((resolve, reject) => {
      server.once('error', reject);
      const done = (): void => {
        server.off('error', reject);
        resolve();
      };
      if (typeof target === 'string') server.listen(target, done);
      else server.listen(target.port, target.host, done);
    });
  if (platform === 'win32') {
    const pipe = `\\\\.\\pipe\\git-averse-askpass-${hex(random(16))}`;
    await bind(pipe);
    return pipe;
  }
  const socketPath = path.join(dir, 's');
  if (new TextEncoder().encode(socketPath).length <= maxSocketPathBytes) {
    await bind(socketPath);
    return socketPath;
  }
  await bind({ host: '127.0.0.1', port: 0 });
  // `listen` on a TCP port reports an AddressInfo object.
  const info = server.address() as AddressInfo;
  return `tcp:127.0.0.1:${String(info.port)}`;
}
