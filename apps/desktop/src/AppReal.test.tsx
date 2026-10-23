// Integration tests of the window in the desktop app, with real repositories behind a fake bridge.
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';

import { App } from './App';
import { StoreProvider } from './state/context';
import { AppStore } from './state/store';
import { FakeBridge, oid, settle, snapshot } from './test/fakeBridge';
import { ManualClock } from './test/manualClock';

let bridge: FakeBridge;
let store: AppStore;

async function renderApp(): Promise<void> {
  Object.defineProperty(window, 'innerWidth', { configurable: true, value: 1440 });
  bridge = new FakeBridge();
  store = new AppStore(new ManualClock(), {}, bridge);
  render(
    <StoreProvider store={store}>
      <App />
    </StoreProvider>,
  );
  await act(async () => {
    await settle();
  });
}

async function openShop(): Promise<void> {
  fireEvent.click(screen.getByRole('button', { name: /shop/ }));
  await act(async () => {
    await settle(40);
  });
}

beforeEach(async () => {
  await renderApp();
});

describe('desktop app with real repositories', () => {
  it('starts on the start screen with recent repositories and the demo', () => {
    expect(screen.getByRole('heading', { name: 'Open a repository' })).toBeInTheDocument();
    expect(screen.getByText('/home/ana/code/shop')).toBeInTheDocument();
    expect(screen.getByText('Sample repository from the design (in memory)')).toBeInTheDocument();
  });

  it('"Open folder" asks for a folder and opens it', async () => {
    fireEvent.click(screen.getByRole('button', { name: /Open folder/ }));
    await act(async () => {
      await settle(40);
    });
    expect(bridge.pickFolder).toHaveBeenCalled();
    expect(screen.getByRole('tab', { name: /shop/ })).toHaveAttribute('aria-selected', 'true');
  });

  it('a recent repository opens in place of the start tab', async () => {
    await openShop();
    expect(screen.queryByRole('heading', { name: 'Open a repository' })).not.toBeInTheDocument();
    expect(screen.getAllByRole('tab')).toHaveLength(1);
    const tree = screen.getByRole('tree');
    // `main` is listed under Local and under origin.
    expect(within(tree).getAllByText('main')).toHaveLength(2);
    expect(within(tree).getByText('v1.0')).toBeInTheDocument();
    expect(within(tree).getByText('WIP on main: parked')).toBeInTheDocument();
    expect(screen.getByText('remote only')).toBeInTheDocument();
    expect(
      screen.getByText('/home/ana/code/shop', { selector: '.statusbar span' }),
    ).toBeInTheDocument();
    expect(screen.getByText('unstaged · working copy vs index')).toBeInTheDocument();
  });

  it('staging a file goes to the core', async () => {
    await openShop();
    fireEvent.click(screen.getByRole('button', { name: 'Stage src/cart.ts' }));
    await act(async () => {
      await settle();
    });
    expect(bridge.ops).toEqual([{ type: 'stage', paths: ['src/cart.ts'] }]);
  });

  it('selecting a commit shows its loaded details and signature', async () => {
    await openShop();
    fireEvent.click(screen.getByRole('button', { name: /Fix totals/ }));
    await act(async () => {
      await settle(40);
    });
    const details = screen.getByRole('complementary', { name: 'Details' });
    expect(within(details).getByText('Body text')).toBeInTheDocument();
    expect(within(details).getByText('Verified')).toBeInTheDocument();
    expect(within(details).getByTitle('Copy full SHA')).toHaveTextContent(oid(4).slice(0, 7));
    expect(within(details).getByTitle('Co-author: Kenji Mori')).toBeInTheDocument();
  });

  it('a real repository in a merge shows the operation banner', async () => {
    bridge.snap = snapshot({ operation: { kind: 'merge' }, conflicted: ['src/cart.ts'] });
    await openShop();
    expect(screen.getByText(/1 conflicted file/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Continue' })).toHaveAttribute(
      'aria-disabled',
      'true',
    );
    fireEvent.click(screen.getByRole('button', { name: 'Abort' }));
    await act(async () => {
      await settle();
    });
    expect(bridge.ops).toEqual([{ type: 'abort' }]);
  });

  it('the commit menu offers only connected actions', async () => {
    await openShop();
    fireEvent.contextMenu(screen.getByRole('button', { name: /Add cart/ }));
    const menu = screen.getByRole('menu');
    expect(
      within(menu).getByRole('menuitem', { name: /Cherry-pick onto main/ }),
    ).toBeInTheDocument();
    expect(within(menu).queryByRole('menuitem', { name: /Drop commit/ })).not.toBeInTheDocument();
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Checkout this commit' }));
    await act(async () => {
      await settle();
    });
    expect(bridge.ops).toEqual([{ type: 'checkout', target: oid(2), detach: true }]);
  });

  it('a credential prompt asks for a password and sends the answer', async () => {
    await openShop();
    act(() => {
      bridge.emitCredential({
        requestId: 'q1',
        kind: 'password',
        prompt: 'Password for https://ana@git.example.com',
      });
    });
    const dlg = screen.getByRole('dialog', { name: /Sign in/ });
    fireEvent.change(within(dlg).getByLabelText('User name'), { target: { value: 'ana' } });
    fireEvent.change(within(dlg).getByLabelText('Password or token'), { target: { value: 'tok' } });
    fireEvent.click(within(dlg).getByRole('button', { name: 'Continue' }));
    await act(async () => {
      await settle();
    });
    expect(bridge.respondCredential).toHaveBeenCalledWith('q1', {
      username: 'ana',
      password: 'tok',
      remember: 'never',
    });
  });

  it('the demo is still one click away', () => {
    fireEvent.click(screen.getByRole('button', { name: /git-averse-demo/ }));
    expect(screen.getByRole('tab', { name: /git-averse-demo/ })).toHaveAttribute(
      'aria-selected',
      'true',
    );
    expect(screen.getByRole('button', { name: /1 conflict/ })).toBeInTheDocument();
  });
});
