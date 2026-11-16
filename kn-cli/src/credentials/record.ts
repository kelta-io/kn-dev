/**
 * The secret record (spec p5/19 Terms): the one JSON object the store holds for a profile.
 * Security path. Its secrets (`accessToken`, `refreshToken`, `token`) are never written anywhere
 * but the store (C15).
 */

export interface OAuthRecord {
  kind: 'oauth';
  accessToken: string;
  /** RFC 3339. */
  accessExpiresAt: string;
  /** Absent when the issuer sent none (C11). */
  refreshToken?: string;
}

export interface PatRecord {
  kind: 'pat';
  token: string;
  /** The PAT's id, or null when the sign-in could not identify it (C6). */
  tokenId: string | null;
}

export type SecretRecord = OAuthRecord | PatRecord;

/** Parses a stored record; null for anything that is not one. */
export function parseRecord(text: string): SecretRecord | null {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof raw !== 'object' || raw === null) return null;
  const r = raw as Record<string, unknown>;
  if (r.kind === 'oauth' && typeof r.accessToken === 'string' && typeof r.accessExpiresAt === 'string') {
    const record: OAuthRecord = { kind: 'oauth', accessToken: r.accessToken, accessExpiresAt: r.accessExpiresAt };
    if (typeof r.refreshToken === 'string' && r.refreshToken !== '') record.refreshToken = r.refreshToken;
    return record;
  }
  if (r.kind === 'pat' && typeof r.token === 'string') {
    return { kind: 'pat', token: r.token, tokenId: typeof r.tokenId === 'string' ? r.tokenId : null };
  }
  return null;
}

export function serializeRecord(record: SecretRecord): string {
  return JSON.stringify(record);
}

/** The secret values of a record, for redaction. */
export function secretsOf(record: SecretRecord | null): string[] {
  if (record === null) return [];
  if (record.kind === 'pat') return [record.token];
  return record.refreshToken === undefined ? [record.accessToken] : [record.accessToken, record.refreshToken];
}
