import assert from 'node:assert/strict';
import { chmodSync, linkSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { registerRunSecret } from '../../identity/support/run-secrets.ts';

test('dynamic credentials enter the private scan inventory without replacing previous values', () => {
  const directory = mkdtempSync(path.join(tmpdir(), 'kn-dynamic-secrets-'));
  const before = process.env.KN_GATE_SECRETS;
  process.env.KN_GATE_SECRETS = path.join(directory, 'fixtures.env');
  const inventory = `${process.env.KN_GATE_SECRETS}.minted`;
  try {
    registerRunSecret('canary-password');
    registerRunSecret('canary-action-token');
    assert.equal(readFileSync(inventory, 'utf8'), 'canary-password\ncanary-action-token\n');
    assert.equal(statSync(inventory).mode & 0o777, 0o600);
    assert.throws(() => registerRunSecret('bad\npattern'), /invalid run secret/);
    assert.equal(readFileSync(inventory, 'utf8'), 'canary-password\ncanary-action-token\n');
    chmodSync(inventory, 0o644);
    assert.throws(() => registerRunSecret('must-not-write'), /private owned regular file/);
    rmSync(inventory);
    const target = path.join(directory, 'unrelated');
    writeFileSync(target, 'unchanged', { mode: 0o600 });
    symlinkSync(target, inventory);
    assert.throws(() => registerRunSecret('must-not-follow'));
    assert.equal(readFileSync(target, 'utf8'), 'unchanged');
    rmSync(inventory);
    linkSync(target, inventory);
    assert.throws(() => registerRunSecret('must-not-alias'), /private owned regular file/);
    assert.equal(readFileSync(target, 'utf8'), 'unchanged');
  } finally {
    if (before === undefined) delete process.env.KN_GATE_SECRETS;
    else process.env.KN_GATE_SECRETS = before;
    rmSync(directory, { recursive: true, force: true });
  }
});
