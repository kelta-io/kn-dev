// The conformance script against the stand-in itself must produce exactly
// conformance/expected.json (spec p3/15 C17); its transcript holds no value.

import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { EXPECTED_FILE, TOKEN_ENV, differences, selfTest } from '../conformance.mjs';

const SCRIPT = join(dirname(dirname(fileURLToPath(import.meta.url))), 'conformance.mjs');
const expected = JSON.parse(readFileSync(EXPECTED_FILE, 'utf8'));

/** Every leaf of the transcript: step names, statuses, booleans, shapes and counts only. */
function leaves(value, path = '') {
  if (value === null || typeof value !== 'object') return [[path, value]];
  return Object.entries(value).flatMap(([key, child]) => leaves(child, `${path}/${key}`));
}

test('the self-test transcript equals expected.json', async () => {
  const transcript = await selfTest();
  assert.equal(transcript.error, undefined);
  assert.deepEqual(transcript, expected);
});

test('expected.json covers every call of spec §7 and holds no value', () => {
  const names = expected.steps.map((step) => step.step);
  for (const name of [
    'repository.read',
    'base.ref.read',
    'base.commit.read',
    'base.tree.read',
    'base.tree.recursive',
    'tree.create',
    'tree.create.delete',
    'commit.create',
    'ref.create',
    'ref.create.again',
    'ref.move.fast-forward',
    'ref.move.not-fast-forward',
    'ref.read.encoded',
    'ref.move.encoded',
    'pulls.lookup.empty',
    'pulls.create',
    'pulls.create.again',
    'pulls.lookup.one',
    'pull.close',
    'tree.delete.absent',
    'empty.ref.read',
    'foreign.repository.read',
    'cleanup.ref.delete',
  ]) {
    assert.ok(names.includes(name), name);
  }
  const statusOf = (name) => expected.steps.find((step) => step.step === name).status;
  assert.equal(statusOf('ref.create.again'), 422);
  assert.equal(statusOf('ref.move.not-fast-forward'), 422);
  assert.equal(statusOf('pulls.create.again'), 422);
  assert.equal(statusOf('empty.ref.read'), 409);
  assert.equal(statusOf('foreign.repository.read'), 404);
  const shapes = new Set(['sha', 'string', 'boolean', 'array', 'object', 'null', 'absent', 'none', 'mixed', 'positive-integer', 'number']);
  for (const [path, value] of leaves(expected)) {
    if (path.endsWith('/step')) assert.match(value, /^[a-z][a-z.-]+$/, path);
    else if (path.endsWith('/status') || path.endsWith('/items') || path === '/version') assert.equal(typeof value, 'number', path);
    else if (path.includes('/fields/')) assert.ok(shapes.has(value), path);
    else assert.equal(typeof value, 'boolean', path);
  }
});

test('the command line self-test exits 0 and writes the transcript', () => {
  const dir = mkdtempSync(join(tmpdir(), 'conformance-'));
  try {
    const out = join(dir, 'transcript.json');
    const result = spawnSync(process.execPath, [SCRIPT, '--self-test', '--out', out], { encoding: 'utf8', cwd: dir, timeout: 60_000 });
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(JSON.parse(readFileSync(out, 'utf8')), expected);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a mismatch exits 1 and names steps, never values', () => {
  const dir = mkdtempSync(join(tmpdir(), 'conformance-'));
  try {
    const changed = structuredClone(expected);
    changed.steps[0].status = 201;
    changed.steps[0].fields.default_branch = 'absent';
    const file = join(dir, 'expected.json');
    writeFileSync(file, JSON.stringify(changed));
    const result = spawnSync(process.execPath, [SCRIPT, '--self-test', '--out', join(dir, 't.json'), '--expected', file], {
      encoding: 'utf8',
      cwd: dir,
      timeout: 60_000,
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /repository\.read: status expected 201, got 200/);
    assert.match(result.stderr, /repository\.read: fields default_branch expected "absent", got "string"/);
    assert.doesNotMatch(result.stderr, /[0-9a-f]{40}/);
    assert.doesNotMatch(result.stderr, /self-test-/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('differences lists missing steps and changed checks', () => {
  const actual = structuredClone(expected);
  actual.steps.pop();
  actual.steps[1].checks.refNamesBranch = false;
  const lines = differences(expected, actual);
  assert.ok(lines.some((line) => line.startsWith('steps differ')));
  assert.ok(lines.includes('base.ref.read: checks refNamesBranch expected true, got false'));
  assert.deepEqual(differences(expected, structuredClone(expected)), []);
});

test('without the token or with bad arguments it exits 2 before any call', () => {
  const env = { ...process.env };
  delete env[TOKEN_ENV];
  const run = (args) => spawnSync(process.execPath, [SCRIPT, ...args], { encoding: 'utf8', env, timeout: 10_000 });
  assert.equal(run(['--repo', 'acme/config', '--empty', 'acme/empty']).status, 2);
  assert.equal(run(['--repo', 'acme/config']).status, 2);
  assert.equal(run(['--repo', 'not a repo', '--empty', 'acme/empty']).status, 2);
  assert.equal(run(['--repo', 'acme/config', '--empty', 'acme/config']).status, 2);
  assert.equal(run(['--repo', 'acme/config', '--empty', 'acme/empty', '--api', 'http://example.com']).status, 2);
  assert.equal(run(['--token', 'x']).status, 2);
});
