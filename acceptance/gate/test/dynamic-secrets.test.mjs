import assert from 'node:assert/strict';
import { chmodSync, linkSync, mkdtempSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { registerRunSecret } from '../../identity/support/run-secrets.ts';
import { registerSecret } from '../../org-tree/support/run-secrets.ts';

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

// Spec p9/14 C8, R8: the org-tree suite registers the secrets its cases make (Keycloak client
// secrets, signed links, the module fixture's delegated tokens) with the same private inventory.
test('org-tree registers every secret its helpers make', () => {
  const directory = mkdtempSync(path.join(tmpdir(), 'kn-dynamic-secrets-'));
  const before = process.env.KN_GATE_SECRETS;
  process.env.KN_GATE_SECRETS = path.join(directory, 'fixtures.env');
  const inventory = `${process.env.KN_GATE_SECRETS}.minted`;
  try {
    assert.equal(registerSecret('org-tree-canary-secret'), 'org-tree-canary-secret');
    registerSecret('org-tree-canary-secret');
    const lines = readFileSync(inventory, 'utf8').split('\n').filter(Boolean);
    assert.ok(lines.includes('org-tree-canary-secret'));
    assert.equal(lines.filter((l) => l === 'org-tree-canary-secret').length, 1, 'registered once');
    assert.equal(statSync(inventory).mode & 0o777, 0o600);
  } finally {
    if (before === undefined) delete process.env.KN_GATE_SECRETS;
    else process.env.KN_GATE_SECRETS = before;
    rmSync(directory, { recursive: true, force: true });
  }
  // The helpers that make a secret the shared capture does not see each register it.
  const support = path.join(import.meta.dirname, '..', '..', 'org-tree', 'support');
  for (const [file, what] of [
    ['node-identity.ts', 'the Keycloak client secret'],
    ['async.ts', "kn-files' signed links"],
    ['module-node.ts', "the module fixture's delegated tokens"],
    ['billing-node.ts', "kn-billing's tokens"],
  ]) {
    assert.match(readFileSync(path.join(support, file), 'utf8'), /\bregisterSecret\(/, `${file} registers ${what}`);
  }
});
