// The sign-in transaction of this tab (spec p1/11 → Sign-in): `sessionStorage`
// `kelta_auth_transaction:<slug>`, `{slug, issuer, state, nonce, verifier, returnTo}`.
import { readKey, removeKey, transactionKey, writeKey } from './keys.ts';

export interface SignInTransaction {
  readonly slug: string;
  readonly issuer: string;
  readonly state: string;
  readonly nonce: string;
  readonly verifier: string;
  readonly returnTo: string;
}

export function saveTransaction(storage: Storage, transaction: SignInTransaction): void {
  writeKey(storage, transactionKey(transaction.slug), JSON.stringify(transaction));
}

export function readTransaction(storage: Storage, slug: string): SignInTransaction | null {
  const raw = readKey(storage, transactionKey(slug));
  if (raw === null) {
    return null;
  }
  try {
    const value: unknown = JSON.parse(raw);
    if (typeof value !== 'object' || value === null) {
      return null;
    }
    const v = value as Record<string, unknown>;
    const fields = [v.slug, v.issuer, v.state, v.nonce, v.verifier, v.returnTo];
    if (!fields.every((field) => typeof field === 'string' && field !== '')) {
      return null;
    }
    return {
      slug: v.slug as string,
      issuer: v.issuer as string,
      state: v.state as string,
      nonce: v.nonce as string,
      verifier: v.verifier as string,
      returnTo: v.returnTo as string,
    };
  } catch {
    return null;
  }
}

export function clearTransaction(storage: Storage, slug: string): void {
  removeKey(storage, transactionKey(slug));
}
