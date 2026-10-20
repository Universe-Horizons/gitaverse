import { bench, describe } from 'vitest';

import { wordDiff } from './index.js';

const lines = Array.from(
  { length: 20_000 },
  (_, i) => `export function handler${i}(request, response) { return ${i}; }`,
);
const edited = lines.slice();
for (let i = 0; i < 20_000; i += 400) edited[i] = `// edited ${i}: ${lines[i] ?? ''} /* changed */`;
const a = lines.join('\n');
const b = edited.join('\n');

describe('wordDiff 20k-line file (target < 100 ms)', () => {
  bench('word tokenizer, 50 scattered edits', () => {
    wordDiff(a, b);
  });
});
