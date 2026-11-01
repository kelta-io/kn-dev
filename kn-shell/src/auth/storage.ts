// The workspace's session in `localStorage` (spec p1/11 → Sign-in, Session storage; R10, Q11).
// One key per workspace. The refresh token is never here: kn-identity keeps it in the HttpOnly
// refresh cookie (spec p1/09b, Refresh cookie). The format is internal to the shell.
import { decodeJwtPayload } from './encoding.ts';
import { readKey, removeKey, sessionKey, writeKey } from './keys.ts';

export interface StoredSession {
  readonly accessToken: string;
  readonly idToken: string;
  /** Epoch ms. */
  readonly expiresAt: number;
  /** Epoch ms; absent when the client has no refresh (spec p1/09a only). */
  readonly refreshExpiresAt?: number;
  /** The tenant issuer the tokens came from. */
  readonly issuer: string;
}

function parse(raw: string | null): StoredSession | null {
  if (raw === null) {
    return null;
  }
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return null;
  }
  if (typeof value !== 'object' || value === null) {
    return null;
  }
  const { accessToken, idToken, expiresAt, refreshExpiresAt, issuer } = value as Record<string, unknown>;
  if (
    typeof accessToken !== 'string' ||
    accessToken === '' ||
    typeof idToken !== 'string' ||
    typeof expiresAt !== 'number' ||
    typeof issuer !== 'string' ||
    (refreshExpiresAt !== undefined && typeof refreshExpiresAt !== 'number')
  ) {
    return null;
  }
  return toSession({
    accessToken,
    idToken,
    expiresAt,
    issuer,
    ...(refreshExpiresAt === undefined ? {} : { refreshExpiresAt }),
  });
}

/** Copies exactly the five members: nothing else (a refresh token, say) is ever written. */
function toSession(session: StoredSession): StoredSession {
  return {
    accessToken: session.accessToken,
    idToken: session.idToken,
    expiresAt: session.expiresAt,
    ...(session.refreshExpiresAt === undefined ? {} : { refreshExpiresAt: session.refreshExpiresAt }),
    issuer: session.issuer,
  };
}

/**
 * The workspace's session, if it came from `expectedIssuer`. A stored session of another issuer
 * (a cutover, an issuer change) or one that does not parse is removed and reads as none (C21).
 */
export function readSession(storage: Storage, slug: string, expectedIssuer: string): StoredSession | null {
  const raw = readKey(storage, sessionKey(slug));
  const session = parse(raw);
  if (session === null || session.issuer !== expectedIssuer) {
    if (raw !== null) {
      removeKey(storage, sessionKey(slug));
    }
    return null;
  }
  return session;
}

/** The session as stored, without the issuer check: for the "Signed in" mark of the switcher. */
export function peekSession(storage: Storage, slug: string): StoredSession | null {
  return parse(readKey(storage, sessionKey(slug)));
}

export function writeSession(storage: Storage, slug: string, session: StoredSession): void {
  writeKey(storage, sessionKey(slug), JSON.stringify(toSession(session)));
}

export function removeSession(storage: Storage, slug: string): void {
  removeKey(storage, sessionKey(slug));
}

/** A session is live while its refresh lasts or, without refresh, while its access token lasts. */
export function isLive(session: StoredSession | null, now: number): boolean {
  if (session === null) {
    return false;
  }
  return (session.refreshExpiresAt !== undefined && session.refreshExpiresAt > now) || session.expiresAt > now;
}

/** `true` while a refresh can still renew the session. */
export function canRefresh(session: StoredSession, now: number): boolean {
  return session.refreshExpiresAt !== undefined && session.refreshExpiresAt > now;
}

/** The ID token's `email` claim, for display only (the access-denied page after a boot 403). */
export function sessionEmail(session: StoredSession | null): string | null {
  if (session === null) {
    return null;
  }
  const email = decodeJwtPayload(session.idToken)?.email;
  return typeof email === 'string' ? email : null;
}

/** The ID token's display name (`name`), for the remembered workspaces. */
export function sessionDisplayName(session: StoredSession | null): string | null {
  if (session === null) {
    return null;
  }
  const name = decodeJwtPayload(session.idToken)?.name;
  return typeof name === 'string' ? name : null;
}
