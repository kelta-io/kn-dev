// Unit canaries only: these controlled modules are not installed-SDK/live acceptance proof.
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, copyFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
const root = fileURLToPath(new URL('../../', import.meta.url));
for (const stage of ['missing fixtures', 'missing wire helper', 'SDK exception', 'browser dependency']) {
  test(`installed Node probe fails closed with redacted output: ${stage}`, () => {
    const directory = mkdtempSync(path.join(tmpdir(), 'kn-node-redaction-'));
    try {
      copyFileSync(path.join(root, 'sdk-node/probe.mjs'), path.join(directory, 'probe.mjs'));
      copyFileSync(path.join(root, 'support/run-secrets.mjs'), path.join(directory, 'run-secrets.ts'));
      if (stage !== 'missing wire helper') copyFileSync(path.join(root, 'support/wire.ts'), path.join(directory, 'wire.ts'));
      writeFileSync(path.join(directory, 'package.json'), JSON.stringify({ private: true, type: 'module' }));
      const sdk = path.join(directory, 'node_modules/@kn/sdk');
      mkdirSync(sdk, { recursive: true });
      writeFileSync(path.join(sdk, 'package.json'), JSON.stringify({ name: '@kn/sdk', type: 'module', exports: { '.': './index.mjs', './codegen': './codegen.mjs' } }));
      writeFileSync(path.join(sdk, 'index.mjs'), stage === 'browser dependency' ? "import 'react';" : `
        export function parseBaseUrl() { return { origin:'http://app.localhost',slug:'acme' }; }
        export function tokenSession() { return {}; }
        export function createApiClient() { return { get() { throw new Error('private-response-canary'); } }; }
      `);
      writeFileSync(path.join(sdk, 'PROVENANCE.json'), JSON.stringify({ repository: 'kelta-io/kn-sdk-web', commit: 'a'.repeat(40), dirty: false }));
      writeFileSync(path.join(sdk, 'codegen.mjs'), 'export function generateTypes(){}; export function schemasFromApi(){};');
      const inventory = path.join(directory, 'inventory');
      writeFileSync(inventory, 'controlled fixture', { mode: 0o600 });
      const result = spawnSync(process.execPath, ['probe.mjs'], { cwd: directory, encoding: 'utf8', env: {
        PATH: process.env.PATH, KN_SDK_NODE_COMMIT: 'a'.repeat(40), API_BASE_URL: 'http://app.localhost/acme', API_TOKEN: 'private-token-canary',
        ...(stage === 'missing fixtures' ? {} : { KN_GATE_SECRETS: inventory }),
      }, timeout: 10_000 });
      assert.equal(result.status, 1);
      assert.equal(result.stdout, '');
      const expectedStage = stage === 'SDK exception' ? 'metadata' : 'import';
      assert.equal(result.stderr, `STAGE ${expectedStage}\nFAIL installed Node SDK real Core probe (redacted)\n`);
      assert(!result.stderr.includes('private-'));
    } finally { rmSync(directory, { recursive: true, force: true }); }
  });
}
