import { describe, expect, it } from 'vitest';

import { ApiFailure, CLI_ERRORS, CliError, describeFailure, exitForStatus, renderFailure } from './errors.ts';

describe('errors (spec p5/19 C20, R12)', () => {
  it('JSON:API objects pass through', () => {
    const objects = [{ status: '422', code: 'VALIDATION', detail: 'bad', source: { pointer: '/data/attributes/x' } }];
    const { errors, exitCode } = describeFailure(new ApiFailure(422, objects));
    expect(errors).toEqual(objects);
    expect(exitCode).toBe(1);
    expect(renderFailure(errors, true)).toBe(`${JSON.stringify({ errors: objects })}\n`);
  });

  it('CLI errors carry meta.exitCode', () => {
    const { errors, exitCode } = describeFailure(new CliError('AUTH_REQUIRED', 'sign in'));
    expect(exitCode).toBe(3);
    expect(errors).toEqual([
      { code: 'AUTH_REQUIRED', title: 'Authentication required', detail: 'sign in', meta: { exitCode: 3 } },
    ]);
    expect(renderFailure(errors, false)).toBe('error: AUTH_REQUIRED: sign in\n');
    expect(describeFailure(new Error('boom')).errors[0]).toMatchObject({
      code: 'INTERNAL_ERROR',
      meta: { exitCode: 1 },
    });
  });

  it('PLAN_CHANGED exits 5', () => {
    expect(CLI_ERRORS.PLAN_CHANGED.exit).toBe(5);
    expect(describeFailure(new CliError('PLAN_CHANGED', 'plan again')).exitCode).toBe(5);
  });

  it("kelta approve <plan-id>'s codes and their exits (kn-dev spec p8/06 R13)", () => {
    expect(CLI_ERRORS.PLAN_UNKNOWN_OPERATION.exit).toBe(5);
    expect(CLI_ERRORS.PLAN_NOT_PENDING.exit).toBe(5);
    expect(CLI_ERRORS.PLAN_NEEDS_SESSION.exit).toBe(1);
    expect(CLI_ERRORS.NOT_CONFIRMED.exit).toBe(1);
  });

  it('status to exit code', () => {
    expect([200, 204, 401, 403, 404, 409, 429, 400, 422, 500, 503].map(exitForStatus)).toEqual([
      0, 0, 3, 1, 4, 5, 5, 1, 1, 1, 1,
    ]);
    expect(new ApiFailure(502, []).errors).toEqual([{ status: '502', title: 'HTTP 502' }]);
  });

  it('the new codes and their exits (kn-dev spec p5/20 C21)', () => {
    const exits = Object.fromEntries(
      (
        [
          'UNKNOWN_CONFIG_TYPE',
          'CONFIG_TYPE_READ_ONLY',
          'KEY_MISMATCH',
          'CONFIG_ITEM_NOT_FOUND',
          'ITEM_CHANGED',
          'DESTRUCTIVE_NOT_ALLOWED',
          'PLAN_BLOCKED',
        ] as const
      ).map((code) => [code, CLI_ERRORS[code].exit]),
    );
    expect(exits).toEqual({
      UNKNOWN_CONFIG_TYPE: 2,
      CONFIG_TYPE_READ_ONLY: 2,
      KEY_MISMATCH: 2,
      CONFIG_ITEM_NOT_FOUND: 4,
      ITEM_CHANGED: 5,
      DESTRUCTIVE_NOT_ALLOWED: 5,
      PLAN_BLOCKED: 5,
    });
    expect(renderFailure([{ code: 'X', detail: 'd', meta: { hint: 'do this' } }], false)).toBe(
      'error: X: d\nhint: do this\n',
    );
  });

  it('every new code has its exit (kn-dev spec p5/21 C33)', () => {
    const expected = {
      UNKNOWN_FIELD: 2,
      INVALID_VALUE: 2,
      FIELD_NOT_WRITABLE: 2,
      SECRET_ON_COMMAND_LINE: 2,
      NOT_A_QUOTA: 2,
      SESSION_REQUIRED: 3,
      FLOW_NOT_FOUND: 4,
      USER_NOT_FOUND: 4,
      TENANT_NOT_FOUND: 4,
      FILE_EXISTS: 5,
      NEXT_LINK_REFUSED: 1,
      FLOW_RUN_FAILED: 1,
      FLOW_RUN_CANCELLED: 1,
      WAIT_TIMEOUT: 1,
      WAIT_INTERRUPTED: 1,
    } as const;
    const exits = Object.fromEntries(
      (Object.keys(expected) as Array<keyof typeof expected>).map((code) => [code, CLI_ERRORS[code].exit]),
    );
    expect(exits).toEqual(expected);
    expect(new CliError('FLOW_RUN_FAILED', 'x', { runId: 'r1' }).toObject().meta).toEqual({ runId: 'r1', exitCode: 1 });
  });

  it('the new codes and exits (kn-dev spec p5/22 C18)', () => {
    const exits = Object.fromEntries(
      (
        [
          'PROFILE_REQUIRED',
          'CLIENT_CONFIG_INVALID',
          'CLIENT_NOT_FOUND',
          'CLIENT_COMMAND_FAILED',
          'CLIENT_NOT_ON_THIS_OS',
          'MCP_NOT_INSTALLED',
          'MCP_TIMEOUT',
          'TYPES_STALE',
          'TYPES_GENERATION_FAILED',
        ] as const
      ).map((code) => [code, CLI_ERRORS[code].exit]),
    );
    expect(exits).toEqual({
      PROFILE_REQUIRED: 2,
      CLIENT_CONFIG_INVALID: 1,
      CLIENT_NOT_FOUND: 1,
      CLIENT_COMMAND_FAILED: 1,
      CLIENT_NOT_ON_THIS_OS: 2,
      MCP_NOT_INSTALLED: 4,
      MCP_TIMEOUT: 1,
      TYPES_STALE: 1,
      TYPES_GENERATION_FAILED: 1,
    });
  });
});
