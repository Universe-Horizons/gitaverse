// Preload (sandboxed, bundled as CommonJS): exposes the typed bridge as `window.gitaverse`.
import { contextBridge, ipcRenderer, webUtils, type IpcRendererEvent } from 'electron';

import {
  channels,
  type CredentialPrompt,
  type GitBridge,
  type InvokeMethod,
} from '../shared/bridge.js';

function invoke<T>(method: InvokeMethod, ...args: unknown[]): Promise<T> {
  // The main process answers each method with the type GitBridge declares for it.
  return ipcRenderer.invoke(channels.invoke, method, ...args) as Promise<T>;
}

function listen(channel: string, deliver: (args: readonly unknown[]) => void): () => void {
  const h = (_e: IpcRendererEvent, ...args: unknown[]): void => {
    deliver(args);
  };
  ipcRenderer.on(channel, h);
  return () => {
    ipcRenderer.removeListener(channel, h);
  };
}

const bridge: GitBridge = {
  launchPaths: () => invoke('launchPaths'),
  pickFolder: () => invoke('pickFolder'),
  recents: () => invoke('recents'),
  open: (path) => invoke('open', path),
  close: (repoId) => invoke('close', repoId),
  refresh: (repoId, limit) => invoke('refresh', repoId, limit),
  details: (repoId, oid) => invoke('details', repoId, oid),
  churn: (repoId, oids) => invoke('churn', repoId, oids),
  diff: (repoId, target, path) => invoke('diff', repoId, target, path),
  run: (repoId, op) => invoke('run', repoId, op),
  respondCredential: (requestId, answer) => invoke('respondCredential', requestId, answer),
  openTerminal: (path) => invoke('openTerminal', path),
  onChanged: (fn) =>
    listen(channels.changed, (a) => {
      fn(String(a[0]));
    }),
  onCredential: (fn) =>
    listen(channels.credential, (a) => {
      // main.ts sends a CredentialPrompt built from the core's credential.requested event.
      fn(a[0] as CredentialPrompt);
    }),
  onProgress: (fn) =>
    listen(channels.progress, (a) => {
      fn(String(a[0]), String(a[1]), Number(a[2]));
    }),
  pathForFile: (file) => webUtils.getPathForFile(file),
};

contextBridge.exposeInMainWorld('gitaverse', bridge);
