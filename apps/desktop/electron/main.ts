// Electron main process: one hardened window, the headless core in process, and the IPC bridge
// the preload exposes to the renderer as `window.gitAverse`.
import { spawn } from 'node:child_process';
import { statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { createCore, renderMessage, type Core } from '@git-averse/host-node';
import { app, BrowserWindow, dialog, ipcMain, shell, type IpcMainInvokeEvent } from 'electron';

import { channels, invokeMethods, type InvokeMethod } from '../shared/bridge.js';

import { RepoService, type CoreClient } from './repo/service.js';

const here = dirname(fileURLToPath(import.meta.url));
const devServerUrl = process.env['GIT_AVERSE_DEV_URL'];

let win: BrowserWindow | null = null;
let core: Core | null = null;
let service: RepoService | null = null;
let starting: Promise<RepoService | string> | null = null;

/** Starts the core once; resolves with the service, or with a message saying why it could not start. */
function ensureService(): Promise<RepoService | string> {
  starting ??= (async () => {
    const created = await createCore({ logLevel: 'warn' });
    if (!created.ok) return renderMessage(created.error.message);
    core = created.value;
    // The core serves every group of HostMethods on this client (host-node's `methods.ts`).
    const client = core.client as unknown as CoreClient;
    client.on('repo.changed', (p) => {
      win?.webContents.send(channels.changed, p.repoId);
    });
    client.on('credential.requested', (p) => {
      win?.webContents.send(channels.credential, {
        requestId: p.requestId,
        kind: p.kind,
        prompt: p.prompt,
        ...(p.host === undefined ? {} : { host: p.host }),
        ...(p.username === undefined ? {} : { username: p.username }),
      });
    });
    client.on('network.progress', (p) => {
      if (p.kind !== 'progress' || p.repoId === undefined) return;
      win?.webContents.send(channels.progress, p.repoId, p.title, p.done ? 100 : (p.percent ?? -1));
    });
    service = new RepoService(client);
    return service;
  })();
  return starting;
}

/** Directories given on the command line: `git-averse ~/code/repo`. */
function launchPaths(): string[] {
  const args = process.argv.slice(app.isPackaged ? 1 : 2);
  return args
    .filter((a) => !a.startsWith('-'))
    .map((a) => resolve(a))
    .filter((p) => {
      try {
        return statSync(p).isDirectory() && p !== resolve(here, '..');
      } catch {
        return false;
      }
    });
}

/** Opens the platform's terminal in `cwd`. */
function openTerminal(cwd: string): Promise<boolean> {
  const candidates: (readonly [string, readonly string[]])[] =
    process.platform === 'darwin'
      ? [['open', ['-a', 'Terminal', cwd]]]
      : process.platform === 'win32'
        ? [['cmd.exe', ['/c', 'start', 'cmd.exe']]]
        : [
            ...(process.env['TERMINAL'] ? [[process.env['TERMINAL'], []] as const] : []),
            ['x-terminal-emulator', []],
            ['gnome-terminal', []],
            ['konsole', []],
            ['xfce4-terminal', []],
            ['xterm', []],
          ];
  return new Promise((done) => {
    const attempt = (i: number): void => {
      const c = candidates[i];
      if (!c) {
        done(false);
        return;
      }
      const child = spawn(c[0], [...c[1]], { cwd, detached: true, stdio: 'ignore' });
      child.once('error', () => {
        attempt(i + 1);
      });
      child.once('spawn', () => {
        child.unref();
        done(true);
      });
    };
    attempt(0);
  });
}

const unavailable = (message: string) => ({
  ok: false as const,
  error: { code: 'Unavailable', message },
});

async function handle(method: InvokeMethod, args: readonly unknown[]): Promise<unknown> {
  if (method === 'launchPaths') return launchPaths();
  if (method === 'pickFolder') {
    const r = await dialog.showOpenDialog(win ?? new BrowserWindow({ show: false }), {
      title: 'Open a repository',
      properties: ['openDirectory'],
    });
    return r.canceled ? null : (r.filePaths[0] ?? null);
  }
  if (method === 'openTerminal') {
    const opened = await openTerminal(String(args[0]));
    return opened ? { ok: true, value: null } : unavailable('No terminal program was found.');
  }
  const s = await ensureService();
  if (typeof s === 'string') return unavailable(`The Git engine could not start: ${s}`);
  // Arguments come from our own preload, which passes them through as typed in GitBridge;
  // every value is validated again by the core's schemas.
  const a = args as [never, never, never];
  switch (method) {
    case 'recents':
      return s.recents();
    case 'open':
      return s.open(a[0]);
    case 'close':
      return s.close(a[0]);
    case 'refresh':
      return s.snapshot(a[0], a[1]);
    case 'details':
      return s.details(a[0], a[1]);
    case 'churn':
      return s.churn(a[0], a[1]);
    case 'diff':
      return s.diff(a[0], a[1], a[2]);
    case 'run':
      return s.run(a[0], a[1]);
    case 'respondCredential':
      // The core's ApiClient is typed with HostMethods (see ensureService).
      await (core?.client as unknown as CoreClient | undefined)?.call('credential.respond', {
        requestId: a[0],
        answer: a[1],
      });
      return null;
  }
}

function fromOurWindow(e: IpcMainInvokeEvent): boolean {
  return win !== null && e.sender === win.webContents;
}

function createWindow(): void {
  win = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 960,
    minHeight: 600,
    backgroundColor: '#04050B',
    title: 'Git-Averse',
    autoHideMenuBar: true,
    webPreferences: {
      preload: join(here, 'preload.cjs'),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      webSecurity: true,
    },
  });
  // Links open in the system browser, never inside the app window.
  win.webContents.setWindowOpenHandler(({ url }) => {
    if (url.startsWith('https://')) void shell.openExternal(url);
    return { action: 'deny' };
  });
  win.webContents.on('will-navigate', (event) => {
    event.preventDefault();
  });
  win.on('closed', () => {
    win = null;
  });
  if (devServerUrl !== undefined) void win.loadURL(devServerUrl);
  else void win.loadFile(join(here, '../dist/index.html'));
}

ipcMain.handle(channels.invoke, async (e, method: unknown, ...args: unknown[]) => {
  if (!fromOurWindow(e)) return unavailable('Request from an unknown window.');
  if (typeof method !== 'string' || !(invokeMethods as readonly string[]).includes(method)) {
    return unavailable(`Unknown request: ${String(method)}`);
  }
  try {
    // Checked against `invokeMethods` just above.
    return await handle(method as InvokeMethod, args);
  } catch (error: unknown) {
    return unavailable(error instanceof Error ? error.message : String(error));
  }
});

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') app.quit();
});

let disposed = false;
app.on('before-quit', (event) => {
  if (disposed || core === null) return;
  event.preventDefault();
  disposed = true;
  void core.dispose().finally(() => {
    app.quit();
  });
});

void app.whenReady().then(() => {
  createWindow();
  // Start the Git engine while the window loads.
  void ensureService();
  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});
