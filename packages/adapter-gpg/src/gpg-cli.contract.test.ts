import { FakeEnv, FakeProcessSpawner } from '@git-averse/testing';

import { gpgPortContract } from './gpg-port.contract.js';

import { GpgCli } from './index.js';

const FPR = '1C63DF6FD75DB0E8F8C79480DF3335369248B2D5';
const LISTING = [
  'sec:u:255:22:DF3335369248B2D5:1792555600:::u:::scSC:::+::ed25519:::0:',
  `fpr:::::::::${FPR}:`,
  'uid:u::::1792555600::H::Contract User <contract@example.org>::::::::::0:',
  '',
].join('\n');

gpgPortContract('scripted gpg', () => {
  const spawner = new FakeProcessSpawner();
  spawner
    .on((s) => s.args[0] === '--version')
    .stdout('gpg (GnuPG) 2.4.4\n')
    .persist();
  spawner
    .on((s) => s.args.includes('--gen-key'))
    .stdout(`[GNUPG:] KEY_CREATED B ${FPR}\n`)
    .persist();
  spawner
    .on((s) => s.args.includes('--list-secret-keys'))
    .stdout(LISTING)
    .persist();
  return Promise.resolve({ port: new GpgCli(spawner, new FakeEnv()), available: true });
});

gpgPortContract('gpg not installed', () => {
  const spawner = new FakeProcessSpawner();
  spawner
    .on(() => true)
    .spawnError('NotFound')
    .persist();
  return Promise.resolve({ port: new GpgCli(spawner, new FakeEnv()), available: false });
});
