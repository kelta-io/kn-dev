// Remembered workspaces (spec p1/11 → Workspaces; R14, C11): `localStorage`
// `kelta_recent_tenants`, at most 8 workspaces with at most 5 users each, never a token. They
// keep emails after sign-out by design (the chooser shows who used the workspace); Forget
// removes the workspace and its users. No slug is special.
import { readKey, removeKey, writeKey } from '../auth/keys.ts';
import { isLive, peekSession } from '../auth/storage.ts';
import { isSlug } from '../boot/tenant.ts';

export const RECENT_TENANTS_KEY = 'kelta_recent_tenants';
export const MAX_WORKSPACES = 8;
export const MAX_USERS = 5;

export interface RememberedUser {
  readonly email: string;
  readonly name: string;
}

export interface RememberedWorkspace {
  readonly slug: string;
  readonly name: string;
  readonly users: readonly RememberedUser[];
  readonly lastUsedAt: number;
}

function parseUsers(value: unknown): RememberedUser[] {
  if (!Array.isArray(value)) {
    return [];
  }
  return value
    .filter(
      (u): u is { email: string; name: unknown } =>
        typeof u === 'object' && u !== null && typeof (u as { email?: unknown }).email === 'string',
    )
    .map((u) => ({ email: u.email, name: typeof u.name === 'string' ? u.name : '' }))
    .slice(0, MAX_USERS);
}

/** The remembered workspaces, most recently used first. Anything malformed is dropped. */
export function listWorkspaces(storage: Storage): RememberedWorkspace[] {
  const raw = readKey(storage, RECENT_TENANTS_KEY);
  if (raw === null) {
    return [];
  }
  let value: unknown;
  try {
    value = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(value)) {
    return [];
  }
  const workspaces: RememberedWorkspace[] = [];
  for (const item of value) {
    if (typeof item !== 'object' || item === null) {
      continue;
    }
    const { slug, name, users, lastUsedAt } = item as Record<string, unknown>;
    if (typeof slug !== 'string' || !isSlug(slug) || typeof name !== 'string') {
      continue;
    }
    // Exactly these four members: nothing else (a token, say) survives a rewrite.
    workspaces.push({
      slug,
      name,
      users: parseUsers(users),
      lastUsedAt: typeof lastUsedAt === 'number' ? lastUsedAt : 0,
    });
  }
  return workspaces.sort((a, b) => b.lastUsedAt - a.lastUsedAt).slice(0, MAX_WORKSPACES);
}

function save(storage: Storage, workspaces: readonly RememberedWorkspace[]): void {
  writeKey(storage, RECENT_TENANTS_KEY, JSON.stringify(workspaces.slice(0, MAX_WORKSPACES)));
}

/** Moves the workspace to the front with `user` as its most recent user. */
export function rememberWorkspace(
  storage: Storage,
  workspace: { slug: string; name: string; user: RememberedUser | null; now: number },
): void {
  const existing = listWorkspaces(storage);
  const previous = existing.find((w) => w.slug === workspace.slug);
  const others = (previous?.users ?? []).filter((u) => u.email !== workspace.user?.email);
  const users = workspace.user === null ? others : [workspace.user, ...others];
  const entry: RememberedWorkspace = {
    slug: workspace.slug,
    name: workspace.name,
    users: users.slice(0, MAX_USERS),
    lastUsedAt: workspace.now,
  };
  save(storage, [entry, ...existing.filter((w) => w.slug !== workspace.slug)]);
}

/** Forget: removes the workspace with its users. */
export function forgetWorkspace(storage: Storage, slug: string): void {
  const remaining = listWorkspaces(storage).filter((w) => w.slug !== slug);
  if (remaining.length === 0) {
    removeKey(storage, RECENT_TENANTS_KEY);
  } else {
    save(storage, remaining);
  }
}

/** The "Signed in" mark: a live refresh, or an unexpired access token. */
export function isSignedIn(storage: Storage, slug: string, now: number): boolean {
  return isLive(peekSession(storage, slug), now);
}
