// Where the workspace is mounted (kn-dev spec p9/10 R26). On a platform host the workspace is the
// first path segment (`/{slug}/…`, spec p1/11). On a custom host (`/ui/shell/host.json` answered
// `200`) the workspace is the whole host: page paths drop the slug, and the slug comes from
// `host.json`. Boot sets the mount once, before it reads the location; nothing else changes it.
// The API base and the realtime socket keep the slug either way (`{origin}/{slug}/api`, the edge's
// explicit slug, spec R21 step 2, C19), so they never read the mount.

export type Mount =
  | { readonly kind: 'path' }
  | {
      readonly kind: 'host';
      /** The holder's slug, from `host.json`. */
      readonly slug: string;
      /** `https://<host>`: the token and revocation endpoints are on it (spec R26, R28). */
      readonly origin: string;
    };

const PATH_MOUNT: Mount = { kind: 'path' };

let mount: Mount = PATH_MOUNT;

/** The mount boot chose; `path` until boot read `host.json`. */
export function currentMount(): Mount {
  return mount;
}

/** Boot step 1b only (and tests). */
export function setMount(next: Mount): void {
  mount = next;
}

/** Tests: back to the platform host's path mode. */
export function resetMount(): void {
  mount = PATH_MOUNT;
}

/**
 * The token and revocation endpoints on the custom host (spec R26, C8): the refresh cookie is
 * first-party there. Null in path mode, where discovery's endpoints stand.
 */
export function hostCredentialEndpoints(): { token: string; revocation: string } | null {
  const current = mount;
  return current.kind === 'host'
    ? { token: `${current.origin}/oauth2/token`, revocation: `${current.origin}/oauth2/revoke` }
    : null;
}
