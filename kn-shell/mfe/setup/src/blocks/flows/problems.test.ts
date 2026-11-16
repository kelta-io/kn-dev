import { describe, expect, it } from 'vitest';
import { attributeMessage, banners, problemStates, problemsOf } from './problems.ts';

describe('problems', () => {
  const definition = { startAt: 'Start', states: { Start: { type: 'pass', end: true } } };

  it('a pointer marks its state and field', () => {
    const problems = problemsOf(
      [
        {
          status: '422',
          code: 'FLOW_PATH_INVALID',
          detail: 'bad path',
          source: { pointer: '/data/attributes/definition/states/Start/resultPath' },
        },
        {
          status: '400',
          code: 'VALIDATION_ERROR',
          detail: 'too long',
          source: { pointer: '/data/attributes/displayName' },
          meta: { constraint: 'maxLength' },
        },
      ],
      definition,
    );
    expect(problems[0]?.state?.pointer).toBe('/states/Start');
    expect(problems[0]?.member).toBe('/resultPath');
    expect(problems[0]?.code).toBe('FLOW_PATH_INVALID');
    expect(problemStates(problems)).toEqual(new Set(['/states/Start']));
    expect(attributeMessage(problems, 'displayName')).toBe('too long');
    expect(problems[1]?.code).toBe('maxLength');
  });

  it('an error without a pointer is a banner', () => {
    const problems = problemsOf([{ status: '409', code: 'STALE_WRITE', detail: 'stale' }], definition);
    expect(banners(problems)).toHaveLength(1);
    expect(problems[0]?.attribute).toBeNull();
  });
});
