// PKCE, `state` and `nonce` (spec p1/11 → Sign-in; R8).
import { base64url, randomBase64url } from './encoding.ts';

/** 48 random bytes: a 64-character base64url verifier (RFC 7636 allows 43 to 128). */
export function createCodeVerifier(): string {
  return randomBase64url(48);
}

/** S256 challenge of a verifier: base64url(SHA-256(ASCII(verifier))) (RFC 7636 §4.2). */
export async function codeChallenge(verifier: string): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(verifier));
  return base64url(new Uint8Array(digest));
}

/** 32 random bytes, base64url: the `state` and the `nonce`. */
export function createRandomToken(): string {
  return randomBase64url(32);
}
