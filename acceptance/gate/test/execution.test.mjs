import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import path from 'node:path';
import { test } from 'node:test';
import { checkExecution, executionReceipt, provisional, sealExecution } from '../lib/execution.mjs';
import { runsFrom, merge } from '../lib/merge.mjs';
import { evaluateRun, resolve, verdict } from '../lib/run.mjs';
import { fixtureList, runDir } from './helpers.mjs';

const green = { fixtures: true, digests: true, secretScan: true, cleanup: true };
function pending(topology = 'split', run = 1) {
  const loaded = fixtureList();
  const dir = runDir({ topology, run });
  resolve(loaded, dir);
  const value = evaluateRun(loaded, dir);
  value.phase = 2;
  return { dir, value: provisional(value) };
}
const sealed = (value, checks = green) => sealExecution(value, executionReceipt(value, checks));
const retain = (dir, value) => {
  const file = path.join(dir, 'verdict.json');
  writeFileSync(file, JSON.stringify(value));
  return file;
};
test('official writer never records a passing unscanned evaluation and cannot overwrite an existing run', () => {
  const loaded = fixtureList(), dir = runDir();
  resolve(loaded, dir);
  const result = verdict(loaded, dir);
  assert.equal(result.evaluationPassed, true);
  assert.equal(result.passed, false);
  assert.throws(() => runsFrom([path.join(dir, 'verdict.json')]), /execution receipt/);
  assert.throws(() => verdict(loaded, dir), /already has an evaluation/);
});
test('phase 2 cannot consume an unsealed legacy run; historical phase 1 remains readable', () => {
  const { dir, value } = pending();
  delete value.execution; delete value.evaluationPassed; value.passed = true;
  assert.throws(() => runsFrom([retain(dir, value)]), /execution receipt/);
  value.phase = 1;
  assert.equal(runsFrom([retain(dir, value)])[0].passed, true);
});
for (const check of Object.keys(green)) test(`failed ${check} is retained as failure and cannot be resealed green`, () => {
  const { value } = pending();
  const result = sealed(value, { ...green, [check]: false });
  assert.equal(result.passed, false);
  assert.throws(() => sealExecution(result, executionReceipt(value, green)), /execution receipt/);
});
test('all four sealed runs are necessary; failed second run prevents aggregation', () => {
  const runs = ['all-in-one', 'split'].flatMap(t => [1,2].map(n => {
    const { dir, value } = pending(t, n);
    return runsFrom([retain(dir, sealed(value))])[0];
  }));
  assert.equal(merge(runs, ['all-in-one','split']).passed, true);
  const { value } = pending('split', 2);
  runs[3] = sealed(value, { ...green, cleanup: false });
  assert.equal(merge(runs, ['all-in-one','split']).passed, false);
});
test('missing, cross-run, changed evaluation and forged passed receipts fail closed', () => {
  const { value } = pending();
  assert.throws(() => checkExecution(value), /execution receipt/);
  assert.throws(() => merge([value], ["split"]), /execution receipt/);
  const receipt = executionReceipt(value, green);
  const other = pending('split', 2).value;
  assert.throws(() => sealExecution(other, receipt), /execution receipt/);
  const changed = structuredClone(value); changed.cases[0].title += ' altered';
  assert.throws(() => sealExecution(changed, receipt), /execution receipt/);
  const result = sealed(value, { ...green, secretScan: false });
  result.passed = true;
  assert.throws(() => checkExecution(result), /execution receipt/);
});
test('independent Python reader verifies Node seals and rejects tampering, pending and failed-as-passed', () => {
  const { value } = pending();
  value.cases[0].detail = 'Unicode \u2028 café 😀 and control \n';
  const result = sealed(value);
  const code = `import json,sys\nsys.path.insert(0,sys.argv[1])\nfrom official_execution import verify\nverify(json.load(sys.stdin))`;
  const python = process.env.KN_GATE_TEST_PYTHON || 'python3';
  const folder = path.resolve('..', '..', 'inventory/gen');
  const verify = v => execFileSync(python, ['-c', code, folder], { input: JSON.stringify(v), stdio: ['pipe','pipe','pipe'] });
  assert.doesNotThrow(() => verify(result));
  assert.throws(() => verify(value));
  const changed = structuredClone(result); changed.workflow.attempt++;
  assert.throws(() => verify(changed));
  const failed = sealed(value, { ...green, cleanup: false });
  assert.doesNotThrow(() => verify(failed));
  failed.passed = true;
  assert.throws(() => verify(failed));
});
