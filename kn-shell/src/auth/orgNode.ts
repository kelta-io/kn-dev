// The stored node (kn-dev spec p9/08 R13, C9): after every boot the shell remembers which node the
// workspace's sign-in was bound to, and every authorization request it starts names that node in
// `kn_org_node`, so kn-identity's pages show the node's brand. The hint is unsigned and changes only
// how the pages look (R15, R16); it never picks an assignment.
import { orgNodeKey, readKey, removeKey, writeKey } from './keys.ts';

/** A node id is a UUID (C10); anything else in storage is never sent. */
// biome-ignore lint/plugin: a token's node claim is a UUID (spec p10/09 Q1).
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** Stores the bound node after a boot: its id for a non-root binding; a root binding (null) removes it. */
export function storeBoundNode(localStorage: Storage, slug: string, orgNodeId: string | null): void {
  if (orgNodeId !== null && UUID.test(orgNodeId)) {
    writeKey(localStorage, orgNodeKey(slug), orgNodeId);
  } else {
    removeKey(localStorage, orgNodeKey(slug));
  }
}

/** The stored node of the workspace, or null when there is none (or it is not a UUID). */
export function storedNode(localStorage: Storage, slug: string): string | null {
  const value = readKey(localStorage, orgNodeKey(slug));
  return value !== null && UUID.test(value) ? value : null;
}
