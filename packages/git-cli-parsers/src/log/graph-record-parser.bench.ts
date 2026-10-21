/**
 * Benchmark (B): parse 1M graph records (target < 2 s) with flat memory: input is streamed in
 * ~64 KiB chunks and every emitted batch is dropped, as the graph source does after appending it
 * to the store.
 */
import { bench, describe } from 'vitest';

import { GraphRecordParser } from './graph-record-parser.js';

const RECORDS_PER_CHUNK = 500;
const CHUNKS = 2000;

function chunkOfRecords(): Uint8Array {
  const enc = new TextEncoder();
  let s = '';
  for (let i = 0; i < RECORDS_PER_CHUNK; i++) {
    const oid = i.toString(16).padStart(40, '0');
    const parent = (i + 1).toString(16).padStart(40, '0');
    const parents = i % 10 === 0 ? `${parent} ${'f'.repeat(40)}` : parent;
    s += `\x1e${oid}\0${parents}\0${String(1700000000 + i)}\0Author ${String(i % 50)}\0a${String(i % 50)}@example.com\0Commit subject number ${String(i)} ✓\0`;
  }
  return enc.encode(s);
}

const chunk = chunkOfRecords();

describe('GraphRecordParser', () => {
  bench(
    `parse ${String(RECORDS_PER_CHUNK * CHUNKS)} records in ${String(chunk.length)}-byte chunks`,
    () => {
      const p = new GraphRecordParser({ oidLen: 20 });
      let count = 0;
      for (let i = 0; i < CHUNKS; i++) for (const b of p.push(chunk)) count += b.count;
      const tail = p.end();
      if (!tail.ok) throw new Error('parse failed');
      for (const b of tail.value) count += b.count;
      if (count !== RECORDS_PER_CHUNK * CHUNKS) throw new Error(`parsed ${String(count)} records`);
    },
    { iterations: 3, warmupIterations: 1 },
  );
});
