import { describe, expect, it } from 'vitest';

import { ApiFailure, CliError, describeFailure, exitForStatus, renderFailure } from './errors.ts';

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

  it('status to exit code', () => {
    expect([200, 204, 401, 403, 404, 409, 429, 400, 422, 500, 503].map(exitForStatus)).toEqual([
      0, 0, 3, 1, 4, 5, 5, 1, 1, 1, 1,
    ]);
    expect(new ApiFailure(502, []).errors).toEqual([{ status: '502', title: 'HTTP 502' }]);
  });
});
