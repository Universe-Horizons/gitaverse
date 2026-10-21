/**
 * Worker entry of `serve --message-port`: creates the core and serves it on the port the host
 * transferred, reporting readiness (or the startup error) on the parent port.
 */
import { parentPort, workerData } from 'node:worker_threads';

import { dto } from '@git-averse/api';

import { serveOnPort, type WorkerReport, type WorkerStartData } from './serve.js';

async function main(): Promise<void> {
  if (parentPort === null) return;
  // workerData is what startCoreWorker passed (structured clone of WorkerStartData).
  const data = workerData as WorkerStartData;
  const report = (r: WorkerReport): void => {
    parentPort?.postMessage(r);
  };
  const served = await serveOnPort(data.port, data.options);
  if (!served.ok) {
    report({ type: 'error', error: dto.error(served.error) });
    data.port.close();
    return;
  }
  const info = await served.value.client.call('app.version', {});
  report(
    info.ok
      ? { type: 'ready', version: info.value.version, protocol: info.value.protocol }
      : { type: 'error', error: info.error },
  );
}

void main();
