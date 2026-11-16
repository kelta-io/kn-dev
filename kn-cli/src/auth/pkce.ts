/**
 * PKCE (RFC 7636, S256) and the sign-in `state` (spec p5/19 R1). Security path.
 */
import { createHash } from 'node:crypto';

import type { Runtime } from '../runtime.ts';

export function base64url(bytes: Uint8Array): string {
  return Buffer.from(bytes).toString('base64url');
}

export interface Pkce {
  /** 43 base64url characters (32 random bytes). */
  verifier: string;
  /** `BASE64URL(SHA256(verifier))`. */
  challenge: string;
}

export function challengeOf(verifier: string): string {
  return createHash('sha256').update(verifier, 'ascii').digest('base64url');
}

export function newPkce(rt: Pick<Runtime, 'random'>): Pkce {
  const verifier = base64url(rt.random(32));
  return { verifier, challenge: challengeOf(verifier) };
}

export function newState(rt: Pick<Runtime, 'random'>): string {
  return base64url(rt.random(24));
}
