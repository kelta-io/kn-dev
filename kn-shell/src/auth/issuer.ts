// The issuer of a workspace and the host rules shared with kn-identity, kn-edge and the image's
// entrypoint (spec p1/09a → Bootstrap config).

/** `localhost`, `*.localhost`, `127.0.0.0/8` or `[::1]`. */
export function isLoopbackHost(hostname: string): boolean {
  const host = hostname.toLowerCase();
  if (host === 'localhost' || host.endsWith('.localhost') || host === '[::1]' || host === '::1') {
    return true;
  }
  const octets = host.split('.');
  return (
    octets.length === 4 &&
    octets[0] === '127' &&
    octets.every((octet) => /^\d{1,3}$/.test(octet) && Number(octet) <= 255)
  );
}

/** `true` only for an `http:` URL on a loopback host: the one case the OIDC library may use http. */
export function isLoopbackHttp(url: string | URL): boolean {
  const parsed = typeof url === 'string' ? new URL(url) : url;
  return parsed.protocol === 'http:' && isLoopbackHost(parsed.hostname);
}

/** The tenant issuer `{issuerBase}/{slug}` (spec p1/09a). */
export function tenantIssuer(issuerBase: string, slug: string): string {
  return `${issuerBase}/${slug}`;
}
