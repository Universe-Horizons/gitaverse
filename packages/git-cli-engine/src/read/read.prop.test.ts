/**
 * Properties of the read engine's argument handling: argv safety of every built walk, regex
 * escaping of fixed search text, and key/pattern validation.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import type { Revspec } from '@git-averse/domain';
import { FormatSpec } from '@git-averse/git-cli-parsers';
import type { GraphQuery, PathspecMagic } from '@git-averse/ports';
import { arb } from '@git-averse/testing';

import { fakeInstallation, fakeRepo, stripPrefix, unitEngine } from './__fixtures__/helpers.js';
import { fileHistoryCommand } from './file-history.js';
import { graphCommand } from './graph-source.js';
import { escapeEre, hasControlChar, validConfigKey, validPattern } from './internal/args.js';
import type { ReadContext } from './internal/context.js';

function ctx(): ReadContext {
  const u = unitEngine();
  return {
    installation: u.installation,
    caps: u.engine.capabilities,
    executor: u.executor,
    fs: u.fs,
    clock: u.clock,
    logger: u.logger,
    pool: () => {
      throw new Error('unused');
    },
  };
}

const arbRev: fc.Arbitrary<Revspec> = fc.oneof(
  arb.refName,
  arb.oid('sha1'),
  fc.constantFrom('HEAD', 'HEAD~3', 'main^2', 'v1.0^{commit}', 'HEAD@{2 days ago}'),
) as fc.Arbitrary<Revspec>;

const arbMagic: fc.Arbitrary<PathspecMagic | undefined> = fc.constantFrom(
  undefined,
  'literal',
  'glob',
  'exclude',
  'top',
  'icase',
);

const arbQuery: fc.Arbitrary<GraphQuery> = fc.record(
  {
    include: fc.array(arbRev, { minLength: 1, maxLength: 4 }),
    exclude: fc.array(arbRev, { maxLength: 3 }),
    order: fc.constantFrom('topo' as const, 'date' as const),
    limit: fc.nat(10_000),
    skip: fc.nat(100),
    since: fc.integer({ min: 0, max: 2 ** 32 }),
    until: fc.integer({ min: 0, max: 2 ** 32 }),
    firstParent: fc.boolean(),
    authors: fc.array(
      fc.string({ minLength: 1 }).filter((s) => !s.includes('\0')),
      { maxLength: 2 },
    ),
    paths: fc.array(
      fc
        .record({ path: arb.repoRelativePath(), magic: arbMagic })
        .map((p) => (p.magic === undefined ? { path: p.path } : { path: p.path, magic: p.magic })),
      { maxLength: 3 },
    ),
  },
  { requiredKeys: ['include', 'exclude', 'order'] },
);

describe('argv safety of graph walks', () => {
  it('revisions follow --end-of-options, pathspecs follow --, options never come from data', () => {
    const c = ctx();
    fc.assert(
      fc.property(arbQuery, (q) => {
        const built = graphCommand(c, fakeRepo(), q).tryBuild();
        expect(built.ok).toBe(true);
        if (!built.ok) return;
        const args = stripPrefix(built.value.args);
        expect(args[0]).toBe('log');
        const eoo = args.indexOf('--end-of-options');
        const dashdash = args.indexOf('--');
        expect(eoo).toBeGreaterThan(0);
        expect(dashdash).toBeGreaterThan(eoo);
        // Before the marker: only options built by the engine.
        for (const a of args.slice(1, eoo)) expect(a.startsWith('-')).toBe(true);
        expect(args.slice(eoo + 1, dashdash)).toEqual([
          ...q.include,
          ...q.exclude.map((r) => `^${r}`),
        ]);
        expect(args.slice(dashdash + 1)).toHaveLength(q.paths?.length ?? 0);
        expect(args).toContain(
          `--format=${FormatSpec.graph(fakeInstallation().capabilities).format}`,
        );
        const magic = (q.paths ?? []).some((p) => p.magic !== undefined && p.magic !== 'literal');
        expect(built.value.args.includes('--literal-pathspecs')).toBe(!magic);
        expect(built.value.env['GIT_OPTIONAL_LOCKS']).toBe('0');
      }),
    );
  });

  it('file history: the path is always the single pathspec after --', () => {
    const c = ctx();
    fc.assert(
      fc.property(
        arb.repoRelativePath(),
        fc.boolean(),
        fc.option(fc.nat(50), { nil: undefined }),
        (path, follow, limit) => {
          const built = fileHistoryCommand(c, fakeRepo(), path, {
            follow,
            ...(limit === undefined ? {} : { limit }),
          }).tryBuild();
          expect(built.ok).toBe(true);
          if (!built.ok) return;
          const args = built.value.args;
          expect(args.slice(args.indexOf('--') + 1)).toEqual([path]);
          expect(args.includes('--follow')).toBe(follow);
        },
      ),
    );
  });
});

describe('escapeEre', () => {
  it('an escaped string matches exactly itself as a regular expression', () => {
    fc.assert(
      fc.property(fc.string({ unit: 'binary' }), fc.string(), (s, other) => {
        const re = new RegExp(`^${escapeEre(s)}$`, 'u');
        expect(re.test(s)).toBe(true);
        if (other !== s) expect(re.test(other)).toBe(false);
      }),
    );
  });

  it('escapes every ERE metacharacter', () => {
    expect(escapeEre('a.b*c+d?e(f)g[h]i{j}k|l^m$n\\o')).toBe(
      'a\\.b\\*c\\+d\\?e\\(f\\)g\\[h\\]i\\{j\\}k\\|l\\^m\\$n\\\\o',
    );
  });
});

describe('validation', () => {
  const arbName = fc.stringMatching(/^[A-Za-z][A-Za-z0-9-]{0,10}$/);
  const arbSection = fc.stringMatching(/^[A-Za-z0-9-]{1,10}$/).filter((s) => !s.startsWith('-'));
  const arbSub = fc.string({ maxLength: 10 }).filter((s) => !hasControlChar(s));

  it('accepts section[.subsection].name keys', () => {
    fc.assert(
      fc.property(
        arbSection,
        fc.option(arbSub, { nil: undefined }),
        arbName,
        (section, sub, name) => {
          const key = sub === undefined ? `${section}.${name}` : `${section}.${sub}.${name}`;
          expect(validConfigKey(key)).toBeUndefined();
        },
      ),
    );
  });

  it('refuses keys and patterns with a leading "-" or control characters', () => {
    fc.assert(
      fc.property(fc.string(), fc.integer({ min: 0, max: 0x1f }), (s, c) => {
        const ctl = `${s}${String.fromCharCode(c)}.x`;
        expect(validConfigKey(`-${s}.x`)).toBeDefined();
        expect(validConfigKey(ctl)).toBeDefined();
        expect(validPattern('p', `-${s}`)).toBeDefined();
        expect(validPattern('p', `refs/${s}${String.fromCharCode(c)}`)).toBeDefined();
      }),
    );
  });

  it('accepts ordinary ref patterns', () => {
    fc.assert(
      fc.property(arb.refName, (r) => {
        expect(validPattern('p', r)).toBeUndefined();
      }),
    );
  });
});
