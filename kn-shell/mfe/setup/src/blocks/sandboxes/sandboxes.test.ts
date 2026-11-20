import { ApiError } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import {
  codeSegment,
  createBody,
  createFailure,
  mayArchive,
  mayRefresh,
  POLL_MS,
  pollDelay,
  readRefreshPlan,
  readSandbox,
  SANDBOX_CODES,
  type Sandbox,
} from './sandboxes.ts';

const ME = 'u-me';

const resource = (attributes: Record<string, unknown>, owner: string | null = ME) => ({
  type: 'sandboxes',
  id: 's1',
  attributes: { name: 'dev', slug: 'acme--dev', status: 'ACTIVE', ...attributes },
  relationships: { requestedBy: { data: owner === null ? null : { type: 'users', id: owner } } },
});

const sandbox = (attributes: Record<string, unknown> = {}, owner: string | null = ME): Sandbox =>
  readSandbox(resource(attributes, owner)) as Sandbox;

const refusal = (status: number, code: string, extra: Record<string, unknown> = {}) =>
  new ApiError({ kind: 'http', status, errors: [{ code, detail: code, ...extra }] });

describe('sandboxes model', () => {
  it('reads a row and refuses one that is not a sandbox', () => {
    expect(sandbox({ failure: { code: 'PLAN_BLOCKED', detail: 'd' } })).toMatchObject({
      id: 's1',
      slug: 'acme--dev',
      failure: { code: 'PLAN_BLOCKED', detail: 'd' },
      requestedBy: ME,
    });
    expect(readSandbox({ ...resource({}), type: 'tenants' })).toBeNull();
    expect(readSandbox(resource({ status: 'GONE' }))).toBeNull();
  });

  it('only the owner refreshes, and only a settled row', () => {
    expect(mayRefresh(sandbox(), ME)).toBe(true);
    expect(mayRefresh(sandbox({ status: 'FAILED' }), ME)).toBe(true);
    expect(mayRefresh(sandbox(), 'u-other')).toBe(false);
    expect(mayRefresh(sandbox({}, null), null)).toBe(false);
    for (const status of ['PROVISIONING', 'ARCHIVING', 'ARCHIVED']) {
      expect(mayRefresh(sandbox({ status }), ME)).toBe(false);
      expect(mayArchive(sandbox({ status }))).toBe(false);
    }
    expect(mayArchive(sandbox({}, 'u-other'))).toBe(true);
  });

  it('polls only while a run is working', () => {
    expect(pollDelay([sandbox(), sandbox({ status: 'PROVISIONING' })])).toBe(POLL_MS);
    expect(pollDelay([sandbox(), sandbox({ status: 'ARCHIVED' })])).toBe(false);
    expect(pollDelay(undefined)).toBe(false);
  });

  it('a code segment fits a ui-messages key', () => {
    expect(SANDBOX_CODES.map(codeSegment).filter((segment) => !/^[a-z][a-z-]*$/.test(segment))).toEqual([]);
    expect(codeSegment('SANDBOX_OWNER_REQUIRED')).toBe('sandbox-owner-required');
  });

  it('the create body leaves an empty description out', () => {
    expect(createBody({ name: ' qa ', description: '  ', copyConfig: true })).toEqual({
      data: { type: 'sandboxes', attributes: { name: 'qa', copyConfig: true } },
    });
  });

  it('a create refusal shows at its pointer', () => {
    const pointer = { source: { pointer: '/data/attributes/name' } };
    expect(
      createFailure(refusal(409, 'unique', { ...pointer, meta: { conflicting: { name: 'dev', status: 'ACTIVE' } } })),
    ).toMatchObject({ field: 'name', key: 'setup.sandboxes.nameTaken', values: { name: 'dev', status: 'ACTIVE' } });
    expect(createFailure(refusal(409, 'unique', pointer))).toMatchObject({
      field: 'name',
      key: 'setup.sandboxes.slugTaken',
    });
    expect(createFailure(refusal(400, 'pattern', pointer))).toMatchObject({
      field: 'name',
      key: 'setup.sandboxes.nameRefused',
    });
    expect(createFailure(refusal(409, 'QUOTA_EXCEEDED'))).toMatchObject({
      field: null,
      key: 'setup.sandboxes.code.quota-exceeded',
    });
    expect(createFailure(refusal(400, 'SOMETHING_ELSE'))).toMatchObject({
      field: null,
      key: null,
      detail: 'SOMETHING_ELSE',
    });
  });

  it('a refresh plan keeps rebound values and the exclusions', () => {
    const read = readRefreshPlan({
      digest: 'a'.repeat(64),
      steps: [],
      access: [{ change: 'added', type: 'profiles', key: 'p', attributes: ['x'] }],
      rebound: [{ type: 'flows', key: 'f', path: '/runAs' }],
      excludedTypes: ['auth-methods'],
      excludedSettings: ['config.managed-by-git'],
    });
    expect(read?.rebound).toEqual([{ type: 'flows', key: 'f', path: '/runAs' }]);
    expect(read?.plan.access).toEqual([
      { change: 'added', type: 'profiles', key: 'p', widens: false, attributes: ['x'] },
    ]);
    expect(read?.excludedTypes).toEqual(['auth-methods']);
    expect(readRefreshPlan({})).toBeNull();
  });
});
