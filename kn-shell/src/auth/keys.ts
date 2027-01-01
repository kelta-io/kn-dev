// Every browser-storage key the shell's sign-in uses (spec p1/11 → Sign-in, Boot). One place,
// so sign-out clears exactly these; it keeps only the stored node (`orgNodeKey`, kn-dev spec p9/08
// C9).

/** `localStorage`: the workspace's session. */
export const sessionKey = (slug: string): string => `kelta_auth_tokens:${slug}`;
/** `localStorage`: the workspace's last theme, painted before mount (kn-dev spec p2/23), cleared by sign-out. */
export const themeKey = (slug: string): string => `kelta_theme:${slug}`;
/**
 * `localStorage`: when this browser last switched the workspace's assignment (kn-dev spec p9/02
 * C16); its `storage` event reboots the other tabs. A time, never an id or a token.
 */
export const assignmentSwitchKey = (slug: string): string => `kelta_auth_assignment_switched:${slug}`;
/**
 * `localStorage`: the node the workspace's last boot was bound to, for the next authorization
 * request's `kn_org_node` (kn-dev spec p9/08 R13); absent for a root binding. A node id, never a
 * token. Sign-out keeps it (C9).
 */
export const orgNodeKey = (slug: string): string => `kelta_org_node:${slug}`;
/**
 * `localStorage`: on a custom host, the slug this origin last booted with (kn-dev spec p9/10
 * R26). Another slug in `host.json` clears the origin's stores first. Sign-out keeps it.
 */
export const customHostSlugKey = 'kelta_custom_host_slug';
/** `sessionStorage`: the sign-in transaction of this tab. */
export const transactionKey = (slug: string): string => `kelta_auth_transaction:${slug}`;
/** `sessionStorage`: the path boot asked to return to after sign-in. */
export const returnToKey = (slug: string): string => `kelta_auth_return_to:${slug}`;
/** `sessionStorage`: the loop guard's automatic trips. */
export const loginAttemptsKey = (slug: string): string => `kelta_auth_login_attempts:${slug}`;
/** `sessionStorage`: set by sign-out, cleared by a successful sign-in. */
export const justLoggedOutKey = (slug: string): string => `kelta_auth_just_logged_out:${slug}`;
/**
 * `sessionStorage`: the start of every draft a page of this tab keeps (kn-dev spec p11/04 R4). A draft
 * can name what its author may read, so sign-out clears them all.
 */
export const draftPrefix = (slug: string): string => `kelta_draft:${slug}:`;
/** `sessionStorage`: the `state` whose code this tab already exchanged. */
export const CALLBACK_PROCESSED_KEY = 'kelta_auth_callback_processed';

/** Reads a storage key; a storage that throws (disabled, quota) reads as empty. */
export function readKey(storage: Storage, key: string): string | null {
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

export function writeKey(storage: Storage, key: string, value: string): void {
  try {
    storage.setItem(key, value);
  } catch {
    // A storage that refuses writes leaves the tab signed out; nothing else to do.
  }
}

export function removeKey(storage: Storage, key: string): void {
  try {
    storage.removeItem(key);
  } catch {
    // Nothing stored, nothing to remove.
  }
}

/** Removes every key that starts with `prefix`. */
export function removeKeys(storage: Storage, prefix: string): void {
  try {
    const keys = Array.from({ length: storage.length }, (_, index) => storage.key(index));
    for (const key of keys) if (key?.startsWith(prefix)) storage.removeItem(key);
  } catch {
    // Nothing stored, nothing to remove.
  }
}
