/**
 * Pattern-level tests of the default matcher chain: every single pattern is exercised by a
 * sample (the golden corpus plus the supplemental lines below), and the classification of every
 * sample, of its copy quoted by a hook (`hook: ` before each line), of its copy with trailing
 * noise and of its use as stdout is pinned by a golden map. This keeps the chain free of dead
 * patterns, and every anchor, quantifier and subcommand filter is load-bearing.
 */
import { readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { verifyGolden } from '@git-averse/testing';

import { fakeInstallation, fakeRepo } from '../__fixtures__/helpers.js';
import { GitCommandBuilder } from '../command/builder.js';
import { gitSubcommands } from '../command/subcommands.js';

import { StderrClassifier, defaultStderrMatchers } from './stderr-classifier.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '__golden__', 'stderr');

/** Lines (from git and forges) for patterns the recorded corpus does not reach. */
const supplemental: readonly string[] = [
  "fatal: unsafe repository ('/srv/r' is owned by someone else)",
  'fatal: this operation must be run in a work tree',
  "fatal: cannot lock ref 'refs/heads/x': reference already exists",
  "fatal: cannot lock ref 'refs/heads/x': reference is missing but expected 1234567",
  'error: could not lock config file /r/.git/config: File exists',
  "fatal: Unable to create '/r/.git/shallow.lock' because File exists",
  'fatal: You have not concluded your cherry-pick (CHERRY_PICK_HEAD exists).',
  'fatal: It seems that there is already a rebase-apply directory, and',
  'error: revert is already in progress',
  'You are in the middle of an am session.',
  'fatal: You are in the middle of a merge -- cannot amend.',
  'fatal: There is no merge to abort (MERGE_HEAD missing).',
  'remote: error: GH006: Protected branch update failed for refs/heads/main.',
  'remote: GitLab: You are not allowed to force push code to a protected branch on this project.',
  ' ! [remote rejected] main -> main (protected branch hook declined)',
  " ! [remote rejected] main -> main (pre-receive hook declined)\nerror: failed to push some refs to 'x'",
  "error: failed to push some refs to 'x'\nhint: the pre-receive hook declined",
  'error: failed to run pre-push hook',
  "error: could not run hook 'post-checkout'",
  ' ! [rejected]        v1 -> v1 (already exists)',
  'Updates were rejected because the tip of your current branch is behind',
  "fatal: Authentication failed for 'https://h/r.git/'",
  'git@h: Permission denied (keyboard-interactive,publickey).',
  "fatal: could not read Password for 'https://u@h': terminal prompts disabled",
  'remote: HTTP Basic: Access denied',
  "fatal: unable to access 'https://h/': The requested URL returned error: 401",
  'error: Your local changes would be overwritten by cherry-pick.',
  'error: x.txt: already exists in working directory',
  'error: The following untracked working tree files would be removed by checkout:',
  'error: cannot pull with rebase: Your index contains uncommitted changes.',
  'error: Cannot pull with rebase: You have unstaged changes.',
  'CONFLICT (modify/delete): f.txt deleted in HEAD and modified in topic.',
  'error: Reverting is not possible because you have unmerged files.',
  'src/f.txt: needs merge',
  'error: src/main.c: patch does not apply',
  "error: branch 'feature/x' not found",
  'error: you need to resolve your current index first',
  'Automatic merge failed; fix conflicts and then commit the result.',
  'nothing to commit (create/copy files and use "git add" to track)',
  'nothing added to commit but untracked files present',
  'no changes added to commit (use "git add" and/or "git commit -a")',
  'No local changes to save',
  'fatal: You are not currently on a branch.',
  'fatal: HEAD does not point to a branch',
  'fatal: You are on a branch yet to be born',
  'fatal: The current branch topic has no upstream branch.',
  "error: Cannot delete branch 'topic' checked out at '/w'",
  "fatal: 'topic' is already checked out at '/w'",
  "fatal: refusing to fetch into branch 'refs/heads/main' checked out at '/w'",
  "fatal: 'wt' already exists",
  'error: remote origin already exists.',
  'error: the following files have changes staged in the index:',
  'error: the following file has staged content different from both the file and the HEAD:',
  "fatal: unable to auto-detect email address (got 'u@h.(none)')",
  'error: ssh failed to sign the data',
  "fatal: bad revision 'nope'",
  'fatal: invalid reference: nope',
  "fatal: invalid object name 'nope'.",
  'fatal: not a valid ref: refs/x',
  'fatal: unable to read tree 0123456789abcdef0123456789abcdef01234567',
  'error: stash@{9} is not a valid reference',
  'merge: nope - not something we can merge',
  'fatal: no such ref: refs/x',
  'fatal: abc: not a valid SHA1',
  "error: pathspec 'nope' did not match any file(s) known to git",
  "fatal: path 'docs/a.md' exists on disk, but not in 'HEAD'",
  "error: tag 'nope' not found.",
  "fatal: No such remote 'nope'",
  'error: abc is not a stash-like commit',
  "fatal: Path 'src/x.ts' does not exist (neither on disk nor in the index)",
  "fatal: no such path 'x' in HEAD",
  "fatal: 'a..b' is not a valid tag name.",
  'error: invalid key: nosection',
  'error: key does not contain a section: novalue',
  "fatal: option '--end-of-options' must come before non-option arguments",
  'usage: git branch [<options>]',
  "fatal: unknown value for config 'core.x': y",
  'ssh: connect to host h port 22: Connection refused',
  'read: Connection reset by peer',
  'fatal: unable to write new index file: Read-only file system',
  'error: unable to create file x: No such file or directory',
  'fatal: packed object 0123456789abcdef0123456789abcdef01234567 (stored in p.pack) is corrupt',
  'error: object file .git/objects/01/23 is empty',
  'fatal: index file smaller than expected',
  'fatal: x: Permission denied',
  'fatal: Out of memory, malloc failed (tried to allocate 1 bytes)',
  'error: x509 failed to sign the data',
  'There is no tracking information for the current branch.',
  "fatal: no upstream configured for branch 'main'",
  "hint: Diverging branches can't be fast-forwarded, you need to either:",
  ' ! [rejected]        main -> main (non-fast-forward)',
  'Updates were rejected because the remote contains work that you do not',
  'Host key verification failed.',
  'fatal: Could not read from remote repository.',
  'Rebasing (1/2)\rerror: could not apply 1234567... msg',
  'Could not apply 1234567... msg',
  "error: The branch 'topic' is not fully merged.",
];

function corpusLines(): readonly string[] {
  const out: string[] = [];
  for (const f of readdirSync(root)) {
    if (!f.endsWith('.txt')) continue;
    out.push(readFileSync(join(root, f), 'utf8'));
  }
  return out;
}

const samples = [...corpusLines(), ...supplemental];

/** Every (matcher, pattern, kind) of the default chain. */
const patterns = defaultStderrMatchers.flatMap((m) => [
  ...(m.stderr ?? []).map((p) => ({ id: m.id, p, kind: 'stderr' })),
  ...(m.stdout ?? []).map((p) => ({ id: m.id, p, kind: 'stdout' })),
]);

/** The first sample line (or multi-line sample) a pattern matches, with the match position. */
function firstMatch(p: RegExp): { text: string; index: number; end: number } | undefined {
  for (const text of samples) {
    p.lastIndex = 0;
    const m = p.exec(text);
    if (m !== null) return { text, index: m.index, end: m.index + m[0].length };
  }
  return undefined;
}

describe('default matcher patterns', () => {
  it.each(patterns.map((x) => [`${x.id} ${x.kind} ${x.p.source}`, x.p] as const))(
    '%s matches a sample',
    (_name, p) => {
      expect(firstMatch(p)).toBeDefined();
    },
  );

  it('classifies samples, embedded copies and suffixed copies as recorded (near-miss golden)', () => {
    const classifier = new StderrClassifier();
    const commit = GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub('commit').build();
    const describeOf = (stderr: string, stdout = '', cmd = commit): string => {
      const e = classifier.classify(cmd, 1, null, stderr, stdout);
      const reason = e.details['reason'];
      return [
        e.code,
        e.message.key,
        e.message.fallback,
        typeof reason === 'string' ? reason : '-',
      ].join(' | ');
    };
    const map: Record<string, string> = {};
    samples.forEach((text, i) => {
      map[`${String(i).padStart(3, '0')} plain`] = describeOf(text);
      // The same text quoted by a hook or a remote ("hook: <line>") on every line.
      map[`${String(i).padStart(3, '0')} embedded`] = describeOf(text.replace(/^/gm, 'hook: '));
      // The same text with trailing noise on every line.
      map[`${String(i).padStart(3, '0')} suffixed`] = describeOf(text.replace(/$/gm, ' (noise)'));
      map[`${String(i).padStart(3, '0')} stdout`] = describeOf('', text);
    });
    for (const sub of gitSubcommands) {
      const cmd = GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub(sub).build();
      map[`sub ${sub}`] = describeOf(
        '',
        'CONFLICT (content): Merge conflict in f\nnothing to commit\n',
        cmd,
      );
    }
    // Only the stdout tail is examined.
    map['stdout tail'] = describeOf('', `nothing to commit\n${'x'.repeat(5000)}`);
    verifyGolden('classification-map', map, { dir: join(root, '..'), gitVersion: '2.43.0' });
  });
});
