import type { GitBridge } from '../../shared/bridge';

declare global {
  interface Window {
    /** Set by the Electron preload; absent in a plain browser (demo only). */
    readonly gitaverse?: GitBridge;
  }
}

/** The Electron bridge, or null when the renderer runs in a browser. */
export function detectBridge(): GitBridge | null {
  return typeof window !== 'undefined' ? (window.gitaverse ?? null) : null;
}
