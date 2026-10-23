import '@fontsource-variable/geist';
import '@fontsource-variable/geist-mono';
import 'material-symbols/rounded.css';
import './styles/tokens.css';
import './styles/app.css';

import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import { App } from './App';
import { StoreProvider } from './state/context';
import { AppStore } from './state/store';

const root = document.getElementById('root');
if (!root) throw new Error('index.html is missing #root');

createRoot(root).render(
  <StrictMode>
    <StoreProvider store={new AppStore()}>
      <App />
    </StoreProvider>
  </StrictMode>,
);
