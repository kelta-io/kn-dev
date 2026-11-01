import { createHash } from 'node:crypto';
import { describe, expect, it } from 'vitest';
import { codeChallenge, createCodeVerifier, createRandomToken } from './pkce.ts';

describe('PKCE, state and nonce', () => {
  it('S256 challenge of a 64-character verifier', async () => {
    const verifier = createCodeVerifier();
    expect(verifier).toMatch(/^[A-Za-z0-9_-]{64}$/);
    // An independent SHA-256 (node:crypto), base64url without padding.
    expect(await codeChallenge(verifier)).toBe(createHash('sha256').update(verifier, 'ascii').digest('base64url'));
  });

  it('state and nonce are 32 random bytes', () => {
    const a = createRandomToken();
    const b = createRandomToken();
    // 32 bytes are 43 base64url characters without padding.
    expect(a).toMatch(/^[A-Za-z0-9_-]{43}$/);
    expect(b).not.toBe(a);
    expect(createCodeVerifier()).not.toBe(createCodeVerifier());
  });
});
