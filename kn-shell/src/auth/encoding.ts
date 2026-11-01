/** base64url without padding (RFC 4648 §5). */
export function base64url(bytes: Uint8Array): string {
  let binary = '';
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '');
}

/** `count` random bytes from the platform CSPRNG, base64url-encoded. */
export function randomBase64url(count: number): string {
  const bytes = new Uint8Array(count);
  crypto.getRandomValues(bytes);
  return base64url(bytes);
}

/**
 * The payload of a JWT, decoded without any check. Only for display values (the ID token's
 * `email` on the access-denied page) of a token that came straight from the token endpoint;
 * never for a decision.
 */
export function decodeJwtPayload(token: string): Readonly<Record<string, unknown>> | null {
  const part = token.split('.')[1];
  if (part === undefined || part === '') {
    return null;
  }
  try {
    const padded = part.replaceAll('-', '+').replaceAll('_', '/');
    const binary = atob(padded + '='.repeat((4 - (padded.length % 4)) % 4));
    const bytes = Uint8Array.from(binary, (c) => c.charCodeAt(0));
    const value: unknown = JSON.parse(new TextDecoder().decode(bytes));
    return typeof value === 'object' && value !== null && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}
