/** DTO mappers: shapes, optional members, redaction, binary stage content, schema conformance. */
import { describe, expect, it } from 'vitest';

import { RebasePlan, type ConflictStages, type OperationBanner } from '@git-averse/application';
import { parseConflicts } from '@git-averse/domain';
import { secret } from '@git-averse/kernel';

import {
  noBanner,
  oid,
  rebaseBanner,
  sampleConflict,
  sampleOutcome,
} from './__fixtures__/fake-services.js';
import { redactedText, rewriteDto } from './dto.js';
import { rewriteSchemas } from './schemas.js';

const s = rewriteSchemas;

describe('redactedText', () => {
  it('masks URL credentials and registered secrets', () => {
    expect(redactedText('see https://me:hunter2pass@h.test/r.git now')).not.toContain(
      'hunter2pass',
    );
    secret('very-fake-token-123');
    expect(redactedText('x very-fake-token-123 y')).not.toContain('very-fake-token-123');
    expect(redactedText('plain text')).toBe('plain text');
  });
});

describe('banner', () => {
  it('maps a rebase banner and conforms to the event schema', () => {
    const dto = rewriteDto.banner(rebaseBanner);
    expect(dto).toMatchObject({
      kind: 'rebase',
      operation: { kind: 'rebase', interactive: true, current: 1, total: 3 },
      progress: { current: 1, total: 3 },
      remaining: 2,
      stoppedAt: oid('d'),
      sides: { ours: 'main', theirs: 'topic' },
      actions: { continue: false, skip: true, abort: true },
    });
    expect(dto.conflicts[0]).toMatchObject({ path: 'a.txt', kind: 'bothModified', type: 'file' });
    expect(s.events['operation.changed'].safeParse({ repoId: 'r-1', banner: dto }).success).toBe(
      true,
    );
  });

  it('omits absent members and maps every operation kind', () => {
    expect(rewriteDto.banner(noBanner)).toEqual({
      operation: { kind: 'none' },
      kind: 'none',
      conflicts: [],
      sides: { ours: 'main', theirs: '' },
      actions: { continue: false, skip: false, abort: false },
    });
    const ops = [
      { kind: 'none' },
      { kind: 'merge', heads: [oid('b')] },
      { kind: 'rebase', interactive: false },
      { kind: 'cherryPick', head: oid('c') },
      { kind: 'revert', head: oid('d') },
      { kind: 'bisect' },
    ] as const;
    for (const operation of ops) {
      const banner = { ...noBanner, operation, kind: operation.kind } as OperationBanner;
      const dto = rewriteDto.banner(banner);
      expect(dto.operation).toEqual(operation);
      expect(s.events['operation.changed'].safeParse({ repoId: 'r', banner: dto }).success).toBe(
        true,
      );
    }
  });

  it('redacts branch names that carry credentials', () => {
    const dto = rewriteDto.banner({
      ...noBanner,
      sides: { ours: 'https://u:topsecretpw@h.test/x', theirs: 't' },
    });
    expect(JSON.stringify(dto)).not.toContain('topsecretpw');
  });
});

describe('command results', () => {
  it('maps the outcome and keeps the journal entry id and warnings', () => {
    const dto = rewriteDto.commandResult(
      {
        opId: 'op-9',
        value: sampleOutcome,
        warnings: [
          {
            code: 'published',
            message: {
              key: 'k',
              fallback: 'pushed to https://u:pw12345@h.test/x',
              params: { n: 1 },
            },
            details: { n: 1 },
          },
        ],
        journalEntryId: 'j-7',
      },
      rewriteDto.outcome,
    );
    expect(dto.opId).toBe('op-9');
    expect(dto.journalEntryId).toBe('j-7');
    expect(JSON.stringify(dto.warnings)).not.toContain('pw12345');
    expect(dto.warnings[0]?.message.params).toEqual({ n: 1 });
    expect(s.methods['merge.run'].result.safeParse(dto).success).toBe(true);
  });

  it('stopped outcomes carry reason, operation, conflicts, autostash and staged', () => {
    const dto = rewriteDto.outcome({
      ...sampleOutcome,
      status: 'stopped',
      reason: 'conflicts',
      operation: 'rebase',
      conflicts: [{ path: 'a.txt', kind: 'bothAdded', type: 'file' }],
      autostash: 'conflicted',
      staged: { index: null },
      indexBefore: null,
    });
    expect(dto).toMatchObject({
      reason: 'conflicts',
      operation: 'rebase',
      conflicts: [{ path: 'a.txt', kind: 'bothAdded', type: 'file' }],
      autostash: 'conflicted',
      staged: { index: null },
      indexBefore: null,
    });
    expect(s.methods['merge.run'].result.shape.value.safeParse(dto).success).toBe(true);
  });

  it('maps the cherry-pick, sequence, abort and resolved results', () => {
    expect(rewriteDto.cherryPickResult({ ...sampleOutcome, picked: 3 }).picked).toBe(3);
    expect(
      rewriteDto.sequenceResult({
        status: 'stopped',
        reason: 'edit',
        operation: 'rebase',
        conflicts: [],
        head: null,
      }),
    ).toEqual({
      status: 'stopped',
      reason: 'edit',
      operation: 'rebase',
      conflicts: [],
      head: null,
    });
    expect(rewriteDto.abortResult({ aborted: 'merge', head: oid('a') })).toEqual({
      aborted: 'merge',
      head: oid('a'),
    });
    expect(rewriteDto.resolvedResult({ paths: ['a'], remaining: 2 })).toEqual({
      paths: ['a'],
      remaining: 2,
    });
  });
});

describe('conflicts', () => {
  const stageOf = (bytes: Uint8Array, mode = '100644') => ({
    mode,
    oid: oid('9'),
    size: bytes.length,
    bytes,
    truncated: false,
  });

  it('stage text is UTF-8 or null for binary, invalid UTF-8 and submodules', () => {
    const stages: ConflictStages = {
      path: sampleConflict.path,
      kind: 'bothModified',
      type: 'file',
      base: stageOf(new TextEncoder().encode('ünï\r\ncode\n')),
      ours: stageOf(new Uint8Array([0x61, 0x00, 0x62])),
      theirs: stageOf(new Uint8Array([0xff, 0xfe, 0x41])),
    };
    const dto = rewriteDto.conflictStages(stages);
    expect(dto.base?.text).toBe('ünï\r\ncode\n');
    expect(dto.ours?.text).toBeNull();
    expect(dto.theirs?.text).toBeNull();
    const sub = rewriteDto.conflictStages({
      ...stages,
      type: 'submodule',
      base: stageOf(new TextEncoder().encode('Subproject commit abc'), '160000'),
    });
    expect(sub.base?.text).toBeNull();
    expect(s.methods['conflicts.stages'].result.safeParse(dto).success).toBe(true);
  });

  it('truncated stages keep the flag and an empty stage has empty text', () => {
    const dto = rewriteDto.conflictStages({
      path: sampleConflict.path,
      kind: 'bothAdded',
      type: 'file',
      ours: { ...stageOf(new Uint8Array()), truncated: true },
    });
    expect(dto.ours).toMatchObject({ text: '', size: 0, truncated: true });
    expect(dto.base).toBeUndefined();
  });

  it('a truncated stage cut inside a multi-byte character is text, not binary', () => {
    const full = new TextEncoder().encode('añb');
    const cut = full.subarray(0, 2); // 'a' and the first byte of 'ñ'
    const truncated = rewriteDto.conflictStages({
      path: sampleConflict.path,
      kind: 'bothModified',
      type: 'file',
      ours: { ...stageOf(cut), size: full.length, truncated: true },
      theirs: { ...stageOf(cut), truncated: false },
    });
    expect(truncated.ours?.text).toBe('a');
    // the same bytes, complete, are not valid UTF-8
    expect(truncated.theirs?.text).toBeNull();
    // invalid bytes before the cut are still binary
    const invalid = rewriteDto.conflictStages({
      path: sampleConflict.path,
      kind: 'bothModified',
      type: 'file',
      ours: { ...stageOf(new Uint8Array([0x61, 0xff, 0x62, 0xc3])), truncated: true },
    });
    expect(invalid.ours?.text).toBeNull();
  });

  it('a parsed conflicted file keeps its text byte for byte, CRLF included', () => {
    const text = 'top\r\n<<<<<<< HEAD\r\nours\r\n=======\r\ntheirs\r\n>>>>>>> topic\r\nend\r\n';
    const parsed = parseConflicts(text);
    if (!parsed.ok) throw new Error('parse failed');
    const dto = rewriteDto.conflictFileView({
      path: 'a.txt',
      file: parsed.value,
      labels: {
        ours: { kind: 'head', raw: 'HEAD', ref: 'HEAD', display: 'main' },
        theirs: { kind: 'ref', raw: 'topic', ref: 'topic' },
      },
    });
    expect(dto.eol).toBe('crlf');
    expect(dto.style).toBe('merge');
    const rebuilt = dto.segments
      .map((x) =>
        x.kind === 'context'
          ? x.text
          : `<<<<<<< HEAD\r\n${x.ours}=======\r\n${x.theirs}>>>>>>> topic\r\n`,
      )
      .join('');
    expect(rebuilt).toBe(text);
    expect(dto.segments.filter((x) => x.kind === 'conflict')).toHaveLength(1);
    expect(s.methods['conflicts.parse'].result.safeParse(dto).success).toBe(true);
  });

  it('the merge analysis maps a preview with messages', () => {
    const dto = rewriteDto.mergeAnalysis({
      ours: oid('a'),
      theirs: oid('b'),
      mergeBase: null,
      upToDate: false,
      fastForward: false,
      preview: {
        tree: oid('e'),
        clean: false,
        conflicts: [sampleConflict],
        messages: [{ paths: ['a.txt' as never], type: 'CONFLICT', message: 'both modified' }],
      },
    });
    expect(dto.mergeBase).toBeNull();
    expect(dto.preview?.messages[0]).toEqual({
      paths: ['a.txt'],
      type: 'CONFLICT',
      message: 'both modified',
    });
    expect(s.methods['merge.analyze'].result.safeParse(dto).success).toBe(true);
  });
});

describe('plans', () => {
  it('a plan maps to entries, todo, range and the plain flag', () => {
    const plain = RebasePlan.fromCommits([{ oid: oid('1'), subject: 'one' }], { upstream: 'main' });
    const dto = rewriteDto.plan(plain);
    expect(dto).toMatchObject({
      plain: true,
      range: { upstream: 'main' },
      entries: [{ action: 'pick', oid: oid('1'), subject: 'one' }],
    });
    expect(dto.todo).toBe(`pick ${oid('1')} one\n`);
    const edited = plain.reword(0, 'new message\nbody');
    if (!edited.ok) throw new Error('reword failed');
    const d2 = rewriteDto.plan(edited.value);
    expect(d2.plain).toBe(false);
    expect(d2.entries[0]).toMatchObject({ action: 'reword', message: 'new message\nbody' });
    expect(s.methods['rebase.plan'].result.safeParse(d2).success).toBe(true);
  });

  it('maps every entry kind', () => {
    const entries = [
      { action: 'pick', oid: oid('1') },
      { action: 'fixup', oid: oid('2'), fixupMessage: 'use' },
      { action: 'exec', command: 'make' },
      { action: 'break' },
      { action: 'label', label: 'x' },
      { action: 'reset', label: 'x' },
      { action: 'merge', heads: ['x'], original: oid('3'), message: 'm' },
      { action: 'update-ref', ref: 'refs/heads/x' },
    ] as const;
    for (const e of entries) expect(rewriteDto.planEntry(e as never)).toEqual(e);
  });
});
