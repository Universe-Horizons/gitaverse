// Global keyboard shortcuts (see the Keyboard shortcuts sheet, Ctrl+/).
import { fuzzyFilter } from '../model/fuzzy';
import { ACTION_KEYS, moveItem } from '../model/rebase';

import { WIP } from './types';

import type { AppStore } from './store';

/** The subset of KeyboardEvent the handler needs (easy to build in tests). */
export interface KeyInput {
  readonly key: string;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly target: EventTarget | null;
  preventDefault(): void;
}

function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  return target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.tagName === 'SELECT';
}

export function paletteResults(store: AppStore): ReturnType<AppStore['paletteItems']> {
  return fuzzyFilter(store.paletteItems(), store.getState().pq, (it) => it.label);
}

export function handleKey(store: AppStore, e: KeyInput): void {
  const s = store.getState();
  const mod = e.metaKey || e.ctrlKey;
  const k = e.key;
  const kl = k.toLowerCase();
  const typing = isTyping(e.target);

  if (mod && kl === 'p' && !e.shiftKey) {
    e.preventDefault();
    store.set({ palette: !s.palette, pq: '', pIdx: 0 });
    return;
  }
  if (mod && k === '/') {
    e.preventDefault();
    store.openShortcuts();
    return;
  }
  if (mod && kl === 'f' && !e.shiftKey) {
    e.preventDefault();
    store.focusSearch();
    return;
  }
  if (mod && kl === 'j') {
    e.preventDefault();
    store.set({ leftOpen: !s.leftOpen });
    return;
  }
  if (mod && kl === 'k') {
    e.preventDefault();
    store.set({ rightOpen: !s.rightOpen });
    return;
  }
  if (mod && kl === 'b') {
    e.preventDefault();
    store.newBranchHere();
    return;
  }
  if (mod && kl === 'o' && !e.shiftKey) {
    e.preventDefault();
    void store.pickRepository();
    return;
  }
  if (mod && kl === 'o' && e.shiftKey) {
    e.preventDefault();
    store.openModal('clone');
    return;
  }
  if (mod && kl === 't') {
    e.preventDefault();
    store.newTab();
    return;
  }
  if (mod && /^[1-9]$/.test(k)) {
    const i = Number(k) - 1;
    if (i < s.tabs.length) {
      e.preventDefault();
      store.activateTab(i);
    }
    return;
  }
  if (mod && k === 'Enter') {
    e.preventDefault();
    if (e.shiftKey) store.stageAll();
    store.commit(false);
    return;
  }
  if (k === 'Escape') {
    if (store.closeAllOverlays()) return;
    if (typing && e.target instanceof HTMLElement) {
      e.target.blur();
      return;
    }
    if (s.bottom === 'merge') store.set({ bottom: 'diff' });
    return;
  }

  if (s.palette) {
    const items = paletteResults(store);
    if (k === 'ArrowDown') {
      e.preventDefault();
      store.set({ pIdx: Math.min(items.length - 1, s.pIdx + 1) });
    } else if (k === 'ArrowUp') {
      e.preventDefault();
      store.set({ pIdx: Math.max(0, s.pIdx - 1) });
    } else if (k === 'Enter') {
      const it = items[s.pIdx];
      if (it) {
        e.preventDefault();
        store.runPaletteItem(it);
      }
    }
    return;
  }

  if (mod && kl === 'z' && !typing) {
    e.preventDefault();
    if (e.shiftKey) store.redo();
    else store.undo();
    return;
  }

  if (s.modal === 'ir' && !typing) {
    const action = ACTION_KEYS[kl];
    if (action && !mod) {
      e.preventDefault();
      store.set({ ir: s.ir.map((r, i) => (i === s.irFocus ? { ...r, action } : r)) });
      return;
    }
    if (k === 'ArrowDown' || k === 'ArrowUp') {
      e.preventDefault();
      const j = s.irFocus + (k === 'ArrowDown' ? 1 : -1);
      if (j < 0 || j >= s.ir.length) return;
      if (e.altKey) store.set({ ir: moveItem(s.ir, s.irFocus, j), irFocus: j });
      else store.set({ irFocus: j });
      return;
    }
    if (k === 'Enter') {
      e.preventDefault();
      store.runInteractiveRebase();
    }
    return;
  }

  if (typing || s.modal || s.confirm) return;

  if (kl === 'l' || k === 'ArrowRight' || kl === 'h' || k === 'ArrowLeft') {
    e.preventDefault();
    store.stepTime(kl === 'l' || k === 'ArrowRight');
    return;
  }
  if (kl === 'j' || k === 'ArrowDown' || kl === 'k' || k === 'ArrowUp') {
    e.preventDefault();
    store.stepLane(kl === 'j' || k === 'ArrowDown');
    return;
  }
  if ((kl === 's' || kl === 'u') && s.selFile?.src === 'wip') {
    e.preventDefault();
    store.setStage(s.selFile.p, kl === 's' ? 's' : 'u');
    return;
  }
  if (k === 'Enter' && s.sel === WIP) store.commit(false);
}
