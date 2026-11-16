// The slug check of the chooser and the switcher (spec p1/11 → Workspaces; R16, finding 11):
// the pattern first, then the anonymous tenant view. Only a found workspace navigates.
import type { ApiFactory } from '../boot/ports.ts';
import { isSlug } from '../boot/tenant.ts';
import { lookupWorkspace } from '../boot/workspace.ts';

export type SlugCheck =
  /** Not a slug: refused without a call. */
  | { kind: 'invalid' }
  | { kind: 'found'; slug: string; name: string }
  /** "Workspace not found" inline, with Forget; the page stays. */
  | { kind: 'not-found'; slug: string }
  /** "Try again" inline. */
  | { kind: 'unavailable'; slug: string };

/** Normalizes what the user typed the way the server does (trimmed, lower-cased). */
export function normalizeSlug(input: string): string {
  return input.trim().toLowerCase();
}

export async function checkSlug(input: string, apiFor: ApiFactory, signal?: AbortSignal): Promise<SlugCheck> {
  const slug = normalizeSlug(input);
  if (!isSlug(slug)) {
    return { kind: 'invalid' };
  }
  const lookup = await lookupWorkspace(apiFor(slug), signal);
  switch (lookup.kind) {
    case 'found':
      return { kind: 'found', slug, name: lookup.name };
    case 'not-found':
      return { kind: 'not-found', slug };
    default:
      return { kind: 'unavailable', slug };
  }
}
