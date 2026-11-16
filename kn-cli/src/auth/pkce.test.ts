import { createHash } from 'node:crypto';

import { describe, expect, it } from 'vitest';

import { fakeRuntime } from '../testing/fakes.ts';
import { challengeOf, newPkce, newState } from './pkce.ts';

describe('PKCE (spec p5/19 R1)', () => {
  it('the verifier is 43 base64url characters and the challenge RFC 7636 S256', () => {
    const rt = fakeRuntime();
    const pkce = newPkce(rt);
    expect(pkce.verifier).toMatch(/^[A-Za-z0-9_-]{43}$/);
    const expected = createHash('sha256').update(pkce.verifier).digest('base64url');
    expect(pkce.challenge).toBe(expected);
    // RFC 7636 Appendix B
    expect(challengeOf('dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk')).toBe(
      'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM',
    );
    expect(newState(rt)).not.toBe(newState(rt));
  });
});
