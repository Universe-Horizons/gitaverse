// Integration tests: the whole window rendered with the demo repository, driven like a user.
import { act, fireEvent, render, screen, within } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';

import { App } from './App';
import { sha } from './data/demo';
import { StoreProvider } from './state/context';
import { AppStore } from './state/store';
import { ManualClock } from './test/manualClock';

let clock: ManualClock;
let store: AppStore;

function renderApp(): void {
  // A desktop-sized window: below 1100 px the left panel starts collapsed.
  Object.defineProperty(window, 'innerWidth', { configurable: true, value: 1440 });
  clock = new ManualClock();
  store = new AppStore(clock);
  render(
    <StoreProvider store={store}>
      <App />
    </StoreProvider>,
  );
}

const advance = (ms: number): void => {
  act(() => {
    clock.advance(ms);
  });
};
const press = (key: string, mods: KeyboardEventInit = {}): void => {
  fireEvent.keyDown(window, { key, ...mods });
};
const star = (msg: string): HTMLElement => screen.getByRole('button', { name: new RegExp(msg) });

beforeEach(() => {
  renderApp();
});

describe('window', () => {
  it('shows tabs, toolbar, graph, working changes and the selected diff', () => {
    expect(screen.getByRole('tab', { name: /git-averse-demo/ })).toHaveAttribute(
      'aria-selected',
      'true',
    );
    expect(screen.getByRole('toolbar', { name: 'Repository actions' })).toBeInTheDocument();
    expect(screen.getByText('Working changes', { selector: '.eyebrow' })).toBeInTheDocument();
    expect(
      screen.getByRole('region', { name: 'Changes in src/palette/rank.ts' }),
    ).toBeInTheDocument();
    expect(screen.getByText('Commit 2 files')).toBeInTheDocument();
    expect(document.documentElement.dataset['theme']).toBe('dark');
  });

  it('cycles the theme from the status bar', () => {
    fireEvent.click(screen.getByTitle('Cycle theme'));
    expect(document.documentElement.dataset['theme']).toBe('light');
  });

  it('switches to the loading and start screens', () => {
    fireEvent.click(screen.getByRole('tab', { name: /linux/ }));
    expect(screen.getByText('Reading a big history, progressively')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'New tab' }));
    expect(screen.getByRole('heading', { name: 'Open a repository' })).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('Search recent and favourite repositories'), {
      target: { value: 'dot' },
    });
    expect(screen.getByText('~/dotfiles')).toBeInTheDocument();
    expect(screen.queryByText('~/src/linux')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Clone/ }));
    expect(screen.getByRole('dialog', { name: 'Clone a repository' })).toBeInTheDocument();
  });
});

describe('commit graph', () => {
  it('selecting a star shows its details and diff', () => {
    fireEvent.click(star('Update Electron to 38'));
    const details = screen.getByRole('complementary', { name: 'Details' });
    expect(within(details).getByText('Update Electron to 38')).toBeInTheDocument();
    expect(within(details).getByText('Lena Fischer')).toBeInTheDocument();
    expect(within(details).getByText(sha('c24'))).toBeInTheDocument();
    expect(screen.getByText(`in ${sha('c24')}`)).toBeInTheDocument();
    fireEvent.click(within(details).getByRole('button', { name: /List/ }));
    expect(within(details).getByRole('button', { name: /Tree/ })).toBeInTheDocument();
  });

  it('hovering a star shows a floating tooltip after a short pause', async () => {
    fireEvent.mouseEnter(star('Update Electron to 38'));
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
    await act(async () => {
      await new Promise((r) => setTimeout(r, 300));
    });
    const tip = screen.getByRole('tooltip');
    expect(tip).toHaveTextContent('Lena Fischer');
    expect(tip).toHaveTextContent('+1,900');
    // Rendered on the page body, so no panel can clip it.
    expect(tip.parentElement).toBe(document.body);
    expect(tip.style.position).toBe('fixed');
    fireEvent.mouseLeave(star('Update Electron to 38'));
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
  });

  it('leaving before the pause shows no tooltip', async () => {
    fireEvent.mouseEnter(star('Update Electron to 38'));
    fireEvent.mouseLeave(star('Update Electron to 38'));
    await act(async () => {
      await new Promise((r) => setTimeout(r, 300));
    });
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
  });

  it('search counts matches', () => {
    fireEvent.change(screen.getByLabelText('Search commits'), { target: { value: 'oauth' } });
    expect(screen.getByText('4 found')).toBeInTheDocument();
  });

  it('zoom buttons change the zoom level', () => {
    fireEvent.click(screen.getByRole('button', { name: 'Zoom in' }));
    expect(screen.getByText('120%')).toBeInTheDocument();
    fireEvent.click(screen.getByText('120%'));
    expect(screen.getByText('100%')).toBeInTheDocument();
  });

  it('right-click on a star opens the commit menu; reset asks for a mode', () => {
    fireEvent.contextMenu(star('Staging: hunk and line selection'));
    const menu = screen.getByRole('menu');
    fireEvent.click(within(menu).getByRole('menuitem', { name: /Reset develop to here/ }));
    const dlg = screen.getByRole('dialog', { name: /Reset develop to/ });
    fireEvent.click(within(dlg).getByRole('radio', { name: /Hard/ }));
    expect(within(dlg).getByText('Commits leaving the branch')).toBeInTheDocument();
    fireEvent.click(within(dlg).getByRole('button', { name: 'Hard reset' }));
    expect(screen.getByText(/Hard reset develop to/)).toBeInTheDocument();
    expect(screen.getByText('Working copy is clean.', { exact: false })).toBeInTheDocument();
  });

  it('dropping a lane on another offers merge, rebase and PR', () => {
    const rows = document.querySelectorAll<HTMLElement>('.lane-row');
    const dataTransfer = { setData: () => undefined, effectAllowed: '' };
    fireEvent.dragStart(rows[3]!, { dataTransfer });
    fireEvent.dragOver(rows[2]!, { dataTransfer });
    fireEvent.drop(rows[2]!, { dataTransfer, clientX: 10, clientY: 10 });
    const menu = screen.getByRole('menu', { name: 'feature/graph-minimap → develop' });
    fireEvent.click(
      within(menu).getByRole('menuitem', { name: /^Merge feature\/graph-minimap into develop/ }),
    );
    expect(screen.getByText('Merged feature/graph-minimap into develop')).toBeInTheDocument();
  });
});

describe('staging and committing', () => {
  it('stages a file and undoes it from the toast', () => {
    fireEvent.click(screen.getByRole('button', { name: 'Stage src/graph/lanes.ts' }));
    expect(screen.getByText('Commit 3 files')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Undo' }));
    expect(screen.getByText('Commit 2 files')).toBeInTheDocument();
  });

  it('selects diff lines and stages them', () => {
    fireEvent.click(screen.getByText('Palette.tsx'));
    const lines = document.querySelectorAll<HTMLElement>('.dl.selectable');
    fireEvent.click(lines[0]!);
    fireEvent.click(lines[1]!);
    expect(screen.getByText('2 lines selected')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Stage lines' }));
    expect(screen.getByText('Staged 2 lines of Palette.tsx')).toBeInTheDocument();
  });

  it('shows the split diff', () => {
    fireEvent.click(screen.getByRole('button', { name: 'Split' }));
    expect(document.querySelectorAll('.split-row').length).toBeGreaterThan(0);
  });

  it('commit runs the hook, shows the failure, then commits with --no-verify', () => {
    fireEvent.change(screen.getByLabelText('Commit summary'), {
      target: { value: 'Rank palette results' },
    });
    expect(screen.getByText('20 / 72')).toBeInTheDocument();
    fireEvent.click(screen.getByText('Commit 2 files'));
    expect(screen.getByText(/Running pre-commit hook/)).toBeInTheDocument();
    advance(1100);
    expect(screen.getByRole('alert')).toHaveTextContent('pre-commit hook failed');
    fireEvent.click(screen.getByRole('button', { name: 'Commit with --no-verify' }));
    expect(screen.getByText('Committed "Rank palette results"')).toBeInTheDocument();
  });

  it('discarding a file asks for confirmation', () => {
    fireEvent.click(screen.getByRole('button', { name: 'Discard changes to src/graph/lanes.ts' }));
    const dlg = screen.getByRole('dialog', { name: 'Discard changes to lanes.ts?' });
    fireEvent.click(within(dlg).getByRole('button', { name: 'Discard changes' }));
    expect(
      screen.queryByRole('button', { name: 'Stage src/graph/lanes.ts' }),
    ).not.toBeInTheDocument();
  });
});

describe('remotes', () => {
  it('push is rejected and offers force push with lease', () => {
    fireEvent.click(screen.getByRole('button', { name: 'Push' }));
    const alert = screen.getByRole('alert');
    expect(alert).toHaveTextContent('Push rejected');
    fireEvent.click(within(alert).getByRole('button', { name: 'Force push with lease…' }));
    const dlg = screen.getByRole('dialog', { name: /Force push develop with lease/ });
    fireEvent.click(within(dlg).getByRole('button', { name: 'Force push with lease' }));
    expect(screen.getByText(/Force pushing develop/)).toBeInTheDocument();
    advance(1600);
    expect(screen.getByText(/Force-pushed develop with lease/)).toBeInTheDocument();
  });

  it('fetch shows progress in the status bar and can be cancelled', () => {
    fireEvent.click(screen.getByRole('button', { name: 'Fetch' }));
    advance(800);
    expect(screen.getByText('Fetching origin, upstream')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.getByText('Operation cancelled — nothing changed')).toBeInTheDocument();
  });

  it('pull options menu sets the default mode', () => {
    fireEvent.click(screen.getByRole('button', { name: 'Pull options' }));
    fireEvent.click(screen.getByRole('menuitemradio', { name: /Fast-forward only/ }));
    expect(screen.getByText('Default pull: Fast-forward only')).toBeInTheDocument();
  });
});

describe('conflicted rebase', () => {
  it('resolves in the merge tool and continues', () => {
    fireEvent.click(screen.getByRole('button', { name: /1 conflict/ }));
    advance(1000);
    expect(screen.getByText(/Rebasing/)).toBeInTheDocument();
    expect(screen.getByText('2 of 2 conflicts unresolved')).toBeInTheDocument();
    expect(screen.getByText('Conflicted files')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Continue' })).toHaveAttribute(
      'aria-disabled',
      'true',
    );
    fireEvent.click(screen.getByRole('button', { name: 'Show base' }));
    expect(screen.getByText('Base')).toBeInTheDocument();
    // The merge-tool header comes before the conflict panel's quick action of the same name.
    fireEvent.click(screen.getAllByRole('button', { name: 'Take fix/crlf-diff' })[0]!);
    expect(screen.getByText('All conflicts resolved')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Mark resolved/ }));
    expect(screen.getByText('All conflicts resolved — continue to finish')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Continue' }));
    expect(screen.queryByText(/Rebasing/)).not.toBeInTheDocument();
    expect(
      screen.getByText('Rebased fix/crlf-diff onto main — 3 commits replayed'),
    ).toBeInTheDocument();
  });

  it('ticking individual conflicts writes the output', () => {
    fireEvent.click(screen.getByRole('button', { name: /1 conflict/ }));
    advance(1000);
    const boxes = screen.getAllByRole('checkbox', { name: /conflict 1 of 2/ });
    fireEvent.click(boxes[0]!);
    expect(screen.getByText('1 of 2 conflicts unresolved')).toBeInTheDocument();
  });

  it('abort puts the branch back', () => {
    fireEvent.click(screen.getByRole('button', { name: /1 conflict/ }));
    advance(1000);
    fireEvent.click(screen.getByRole('button', { name: 'Abort' }));
    expect(
      screen.getByText('Rebase aborted — fix/crlf-diff is back where it was'),
    ).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /1 conflict/ })).toBeInTheDocument();
  });
});

describe('palette, dialogs and panels', () => {
  it('Ctrl+P opens the palette and runs the chosen command', () => {
    press('p', { ctrlKey: true });
    const dlg = screen.getByRole('dialog', { name: 'Command palette' });
    fireEvent.change(within(dlg).getByRole('combobox'), { target: { value: 'high contrast' } });
    press('Enter');
    expect(screen.queryByRole('dialog', { name: 'Command palette' })).not.toBeInTheDocument();
    expect(document.documentElement.dataset['theme']).toBe('hc');
  });

  it('palette shows "No matches"', () => {
    press('p', { ctrlKey: true });
    fireEvent.change(screen.getByRole('combobox'), { target: { value: 'qqqqqq' } });
    expect(screen.getByText('No matches')).toBeInTheDocument();
  });

  it('interactive rebase dialog previews the result', () => {
    press('p', { ctrlKey: true });
    fireEvent.change(screen.getByRole('combobox'), { target: { value: 'interactive rebase' } });
    press('Enter');
    const dlg = screen.getByRole('dialog', {
      name: /Interactive rebase feature\/graph-minimap onto develop/,
    });
    const selects = within(dlg).getAllByRole('combobox');
    fireEvent.change(selects[1]!, { target: { value: 'reword' } });
    fireEvent.change(within(dlg).getByRole('textbox'), {
      target: { value: 'Minimap: jump on click' },
    });
    fireEvent.change(selects[2]!, { target: { value: 'fixup' } });
    expect(within(dlg).getByText('×2')).toBeInTheDocument();
    fireEvent.click(within(dlg).getByRole('button', { name: 'Start rebase ↵' }));
    expect(
      screen.getByText(/Rebased feature\/graph-minimap onto develop — 3 commits/),
    ).toBeInTheDocument();
  });

  it('create PR dialog', () => {
    fireEvent.contextMenu(document.querySelectorAll<HTMLElement>('.lane-row')[5]!);
    fireEvent.click(screen.getByRole('menuitem', { name: 'Create pull request…' }));
    const dlg = screen.getByRole('dialog', { name: 'Create pull request' });
    expect(within(dlg).getByText('Conflicts with main in src/diff/eol.ts')).toBeInTheDocument();
    expect(within(dlg).getByLabelText('Title')).toHaveValue('Crlf diff');
    fireEvent.click(within(dlg).getByRole('radio', { name: 'main' }));
    fireEvent.click(within(dlg).getByRole('button', { name: 'Create pull request' }));
    expect(screen.getByText('Opened draft PR #45: fix/crlf-diff')).toBeInTheDocument();
  });

  it('branch dialog creates a ref pill on the graph', () => {
    press('b', { ctrlKey: true });
    const dlg = screen.getByRole('dialog', { name: /Create branch at/ });
    fireEvent.change(within(dlg).getByLabelText('Branch name'), {
      target: { value: 'spike/stars' },
    });
    fireEvent.keyDown(within(dlg).getByLabelText('Branch name'), { key: 'Enter' });
    expect(screen.getByText('spike/stars', { selector: '.ref-pill' })).toBeInTheDocument();
  });

  it('shortcut sheet opens with Ctrl+/ and closes with Escape', () => {
    press('/', { ctrlKey: true });
    expect(screen.getByRole('dialog', { name: 'Keyboard shortcuts' })).toBeInTheDocument();
    press('Escape');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('pull request panel opens from the left panel', () => {
    fireEvent.click(screen.getByText('Add OAuth login for GitHub and GitLab'));
    const details = screen.getByRole('complementary', { name: 'Details' });
    expect(within(details).getByText('test · unit')).toBeInTheDocument();
    fireEvent.change(within(details).getByLabelText('Reply'), { target: { value: 'LGTM' } });
    fireEvent.click(within(details).getByRole('button', { name: 'Comment' }));
    expect(screen.getByText('Comment posted to #42')).toBeInTheDocument();
    fireEvent.click(within(details).getByRole('button', { name: 'Squash and merge' }));
    expect(
      screen.getByRole('dialog', { name: 'Merge PR #42 with a failing check?' }),
    ).toBeInTheDocument();
  });

  it('left panel filters, collapses and hides lanes', () => {
    const tree = screen.getByRole('tree');
    fireEvent.change(screen.getByLabelText('Filter branches, tags and stashes'), {
      target: { value: 'oauth' },
    });
    expect(within(tree).queryByText('graph-minimap')).not.toBeInTheDocument();
    expect(within(tree).getAllByText(/oauth/).length).toBeGreaterThan(0);
    fireEvent.change(screen.getByLabelText('Filter branches, tags and stashes'), {
      target: { value: '' },
    });
    fireEvent.click(within(tree).getByRole('button', { name: /Tags/ }));
    expect(within(tree).queryByText('v0.2.0')).not.toBeInTheDocument();
    const lanesBefore = document.querySelectorAll('.lane-row').length;
    fireEvent.click(within(tree).getByRole('button', { name: 'Hide in graph: main' }));
    expect(document.querySelectorAll('.lane-row')).toHaveLength(lanesBefore - 1);
  });

  it('Ctrl+J and Ctrl+K hide the side panels', () => {
    press('j', { ctrlKey: true });
    press('k', { ctrlKey: true });
    expect(screen.queryByRole('tree')).not.toBeInTheDocument();
    expect(screen.queryByRole('complementary', { name: 'Details' })).not.toBeInTheDocument();
  });
});
