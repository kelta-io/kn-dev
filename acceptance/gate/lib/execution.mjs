// Official gate execution completion. Pure evaluation remains reusable by milestone tooling;
// official consumers require this seal for phase 2+ and for every new sealed-format P1 run.
import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { InputError } from './list.mjs';

const bad = () => { throw new InputError('official execution receipt is missing, invalid or inconsistent'); };
const exact = (value, keys) => value && typeof value === 'object' && !Array.isArray(value) &&
  isDeepStrictEqual(Object.keys(value).sort(), [...keys].sort());
const checkKeys = ['fixtures', 'digests', 'secretScan', 'cleanup'];
export const validChecks = checks => exact(checks, checkKeys) && Object.values(checks).every(v => typeof v === 'boolean');
// All schema keys are ASCII and all numbers must be safe integers. This portable encoding is
// shared with the independent Python parity reader; never hash implementation-specific floats.
export function canonical(value) {
  if (typeof value === 'number' && !Number.isSafeInteger(value)) bad();
  if (Array.isArray(value)) return '[' + value.map(canonical).join(',') + ']';
  if (value && typeof value === 'object') return '{' + Object.keys(value).sort().map(k => JSON.stringify(k) + ':' + canonical(value[k])).join(',') + '}';
  return JSON.stringify(value);
}
export const digest = value => createHash('sha256').update(canonical(value)).digest('hex');
const scope = run => Object.fromEntries(['phase', 'topology', 'run', 'distribution', 'commits', 'workflow', 'list'].map(k => [k, run[k]]));
const evaluationPassed = run => run.problems.length === 0 && run.cases.every(c => !c.gate || c.outcome === 'passed');
export function provisional(run) {
  return { ...run, passed: false, evaluationPassed: run.passed, execution: { status: 'pending' } };
}
export function checkExecution(run, { allowPending = false } = {}) {
  if (!run.execution && run.evaluationPassed === undefined && run.phase === 1) return run; // historical P1 only
  if (typeof run.evaluationPassed !== 'boolean' || run.evaluationPassed !== evaluationPassed(run)) bad();
  const pending = { ...run, passed: false, execution: { status: 'pending' } };
  if (run.execution?.status === 'pending') {
    if (!allowPending || run.passed !== false || !exact(run.execution, ['status'])) bad();
    return run;
  }
  if (!exact(run.execution, ['status', 'receipt']) || run.execution.status !== 'sealed') bad();
  const r = run.execution.receipt;
  if (!exact(r, ['schema', 'kind', 'scope', 'evaluationSha256', 'checks']) || r.schema !== 1 ||
      r.kind !== 'gate-execution-receipt' || !validChecks(r.checks) ||
      !isDeepStrictEqual(r.scope, scope(run)) || r.evaluationSha256 !== digest(pending) ||
      run.passed !== (run.evaluationPassed && Object.values(r.checks).every(Boolean))) bad();
  return run;
}
export function executionReceipt(run, checks) {
  checkExecution(run, { allowPending: true });
  if (run.execution?.status !== 'pending' || !validChecks(checks)) bad();
  return { schema: 1, kind: 'gate-execution-receipt', scope: scope(run), evaluationSha256: digest(run), checks };
}
export function sealExecution(run, receipt) {
  checkExecution(run, { allowPending: true });
  if (run.execution?.status !== 'pending') bad();
  const sealed = { ...run, passed: run.evaluationPassed && Object.values(receipt?.checks ?? {}).every(Boolean), execution: { status: 'sealed', receipt } };
  return checkExecution(sealed);
}
