import { beforeEach, describe, expect, it } from 'vitest';

import { LANE } from '../data/demo';
import { ManualClock } from '../test/manualClock';

import { handleKey, paletteResults, type KeyInput } from './keyboard';
import { AppStore } from './store';
import { WIP } from './types';

let store: AppStore;
let prevented = 0;
const st = () => store.getState();

function key(
  k: string,
  mods: Partial<Pick<KeyInput, 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'>> = {},
  target: EventTarget | null = document.body,
): void {
  handleKey(store, {
    key: k,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    target,
    preventDefault: () => {
      prevented++;
    },
    ...mods,
  });
}

beforeEach(() => {
  store = new AppStore(new ManualClock());
  prevented = 0;
});

describe('global shortcuts', () => {
  it('Ctrl+P toggles the palette; ⌘ works too', () => {
    key('p', { ctrlKey: true });
    expect(st().palette).toBe(true);
    key('p', { metaKey: true });
    expect(st().palette).toBe(false);
    expect(prevented).toBe(2);
  });

  it('Ctrl+/ opens shortcuts, Ctrl+J/K toggle panels, Ctrl+B creates a branch, Ctrl+T opens a tab', () => {
    key('/', { ctrlKey: true });
    expect(st().modal).toBe('keys');
    key('Escape');
    expect(st().modal).toBeNull();
    key('j', { ctrlKey: true });
    expect(st().leftOpen).toBe(false);
    key('k', { ctrlKey: true });
    expect(st().rightOpen).toBe(false);
    key('b', { ctrlKey: true });
    expect(st().modal).toBe('branch');
    key('Escape');
    key('t', { ctrlKey: true });
    expect(st().tabs).toHaveLength(3);
  });

  it('Ctrl+1..9 switches tabs that exist', () => {
    key('2', { ctrlKey: true });
    expect(st().active).toBe(1);
    key('9', { ctrlKey: true });
    expect(st().active).toBe(1);
  });

  it('Ctrl+F focuses commit search through the view hook', () => {
    let focused = false;
    store.registerView({
      focusSearch: () => {
        focused = true;
      },
    });
    key('f', { ctrlKey: true });
    expect(focused).toBe(true);
  });

  it('Ctrl+Enter commits; Ctrl+Shift+Enter stages all first', () => {
    store.set({ summary: 'msg', skipHooks: true });
    key('Enter', { ctrlKey: true, shiftKey: true });
    expect(st().commits[st().commits.length - 1]?.msg).toBe('msg');
    expect(st().wip.filter((f) => f.st === 's')).toHaveLength(0);
  });

  it('Ctrl+Z / Ctrl+Shift+Z undo and redo, but not while typing', () => {
    store.stageAll();
    const input = document.createElement('input');
    key('z', { ctrlKey: true }, input);
    expect(st().hist).toHaveLength(1);
    key('z', { ctrlKey: true });
    expect(st().hist).toHaveLength(0);
    key('z', { ctrlKey: true, shiftKey: true });
    expect(st().hist).toHaveLength(1);
  });

  it('Escape blurs inputs, then closes the merge tool', () => {
    const input = document.createElement('input');
    document.body.append(input);
    input.focus();
    key('Escape', {}, input);
    expect(document.activeElement).not.toBe(input);
    store.set({ bottom: 'merge' });
    key('Escape');
    expect(st().bottom).toBe('diff');
    input.remove();
  });
});

describe('palette navigation', () => {
  it('arrows move, Enter runs', () => {
    store.openPalette();
    store.set({ pq: 'theme' });
    expect(paletteResults(store).map((i) => i.label)).toContain('Theme: Light');
    key('ArrowDown');
    expect(st().pIdx).toBe(1);
    key('ArrowUp');
    key('ArrowUp');
    expect(st().pIdx).toBe(0);
    store.set({ pq: 'theme light' });
    key('Enter');
    expect(st().palette).toBe(false);
    expect(st().theme).toBe('light');
  });

  it('Enter with no results does nothing', () => {
    store.openPalette();
    store.set({ pq: 'zzzzzz' });
    key('Enter');
    expect(st().palette).toBe(true);
  });
});

describe('interactive rebase dialog keys', () => {
  beforeEach(() => {
    store.openInteractiveRebase(LANE.minimap, LANE.develop);
  });

  it('letters set the action of the focused row', () => {
    key('ArrowDown');
    key('s');
    expect(st().ir[1]?.action).toBe('squash');
    key('d');
    expect(st().ir[1]?.action).toBe('drop');
    key('ArrowUp');
    key('ArrowUp');
    expect(st().irFocus).toBe(0);
  });

  it('Alt+arrows move the focused row', () => {
    const first = st().ir[0]?.id;
    key('ArrowDown', { altKey: true });
    expect(st().ir[1]?.id).toBe(first);
    expect(st().irFocus).toBe(1);
  });

  it('Enter starts the rebase', () => {
    key('Enter');
    expect(st().modal).toBeNull();
    expect(st().hist).toHaveLength(1);
  });
});

describe('graph navigation', () => {
  it('H/L/J/K and arrows move the selection', () => {
    store.select('c17');
    key('l');
    expect(st().sel).toBe('c22');
    key('ArrowLeft');
    expect(st().sel).toBe('c17');
    key('j');
    expect(st().commits.find((c) => c.id === st().sel)?.lane).toBe(LANE.minimap);
    key('ArrowUp');
    expect(st().commits.find((c) => c.id === st().sel)?.lane).toBe(LANE.develop);
  });

  it('S / U stage and unstage the selected working file; Enter on WIP commits', () => {
    store.set({ selFile: { p: 'src/graph/lanes.ts', s: 'M', src: 'wip' } });
    key('s');
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('s');
    key('u');
    expect(st().wip.find((f) => f.p === 'src/graph/lanes.ts')?.st).toBe('u');
    store.set({ sel: WIP, summary: '' });
    key('Enter');
    expect(st().toasts[st().toasts.length - 1]?.msg).toBe('Write a summary first');
  });

  it('is ignored while a modal is open or while typing', () => {
    store.select('c17');
    store.openModal('keys');
    key('l');
    expect(st().sel).toBe('c17');
    store.closeModal();
    key('l', {}, document.createElement('textarea'));
    expect(st().sel).toBe('c17');
  });
});
