import { useEffect } from 'react';

import { MergeTool } from './components/diff/MergeTool';
import { DiffView } from './components/diff/DiffView';
import { Universe } from './components/graph/Universe';
import { Modals } from './components/modals/Modals';
import { CommandPalette } from './components/overlays/CommandPalette';
import { ContextMenu, DropMenu } from './components/overlays/Menus';
import { LoadingScreen, StartScreen } from './components/overlays/Screens';
import { Toasts } from './components/overlays/Toasts';
import { LeftPanel } from './components/panels/LeftPanel';
import { RightPanel } from './components/panels/RightPanel';
import { RebaseBanner } from './components/RebaseBanner';
import { StatusBar } from './components/StatusBar';
import { TitleBar } from './components/TitleBar';
import { Toolbar } from './components/Toolbar';
import { useAppState, useStore } from './state/context';
import { handleKey } from './state/keyboard';

export function App() {
  const s = useAppState();
  const store = useStore();

  useEffect(() => {
    document.documentElement.dataset['theme'] = s.theme;
  }, [s.theme]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      handleKey(store, e);
    };
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('keydown', onKey);
    };
  }, [store]);

  // Collapse the left panel on narrow windows at startup; in the desktop app, load recent
  // repositories and open the ones named on the command line.
  useEffect(() => {
    if (window.innerWidth < 1100) store.set({ leftOpen: false });
    void store.start();
  }, [store]);

  const tab = s.tabs[s.active] ?? s.tabs[0];
  const cols =
    (s.leftOpen ? 'clamp(180px,19vw,256px) ' : '') +
    'minmax(0,1fr)' +
    (s.rightOpen ? ' clamp(270px,27vw,352px)' : '');
  const bottom = s.bottom === 'merge' ? s.rebase ? <MergeTool /> : null : <DiffView />;

  return (
    <div
      className="app"
      onClick={store.closeMenus}
      onDragOver={(e) => {
        // Folders dragged from the file manager (lanes drag text, not files).
        if (store.hasBridge && e.dataTransfer.types.includes('Files')) e.preventDefault();
      }}
      onDrop={(e) => {
        if (!store.hasBridge || !e.dataTransfer.types.includes('Files')) return;
        e.preventDefault();
        void store.openDropped([...e.dataTransfer.files]);
      }}
    >
      <TitleBar />
      <Toolbar />
      <RebaseBanner />
      <div className="workspace" style={{ gridTemplateColumns: cols }}>
        {s.leftOpen ? <LeftPanel /> : null}
        <main className="main">
          <Universe />
          <div className="bottom">{bottom}</div>
        </main>
        {s.rightOpen ? <RightPanel /> : null}
      </div>
      <StatusBar />
      {tab?.kind === 'loading' ? <LoadingScreen /> : null}
      {tab?.kind === 'start' ? <StartScreen /> : null}
      <ContextMenu />
      <DropMenu />
      {s.palette ? <CommandPalette /> : null}
      <Modals />
      <Toasts />
    </div>
  );
}
