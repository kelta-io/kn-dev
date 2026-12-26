/** Package collection prefixes (p10/09): choose once, with read-only availability checks, before
 * publishing any version. A planned/served prefix is immutable across adoption and upgrade.
 */
import { readFileSync } from 'node:fs';

import { idPrefixFor } from './wire';

type PrefixReply = { status: number; body: Record<string, unknown> };

function reservedPrefixes(): Set<string> {
  const register = readFileSync(new URL('../../kn-protocol/ids.yaml', import.meta.url), 'utf8');
  const prefixes = [...register.matchAll(/\bprefix:\s*([a-z]{3})\s*}/g)].map((match) => match[1]);
  if (prefixes.length === 0 || new Set(prefixes).size !== prefixes.length) {
    throw new Error('Cannot read the wire ID prefix register');
  }
  return new Set(prefixes);
}

/** `adopted` must contain actual served prefixes; they occupy the tenant's namespace already.
 * Other names are allocated from available prefixes. No temporary collection is created to probe
 * availability, and no published version's prefix is retried after a collision.
 */
export async function packagePrefixes<Request, Client>(
  request: Request,
  client: Client,
  call: (request: Request, client: Client, method: 'GET', path: string) => Promise<PrefixReply>,
  names: readonly string[],
  adopted: ReadonlyMap<string, string> = new Map(),
): Promise<Map<string, string>> {
  if (new Set(names).size !== names.length) {
    throw new Error('Package collection names must be distinct');
  }
  const used = reservedPrefixes();
  for (const [name, prefix] of adopted) {
    if (!names.includes(name) || !/^[a-z]{3}$/.test(prefix) || used.has(prefix)) {
      throw new Error('Invalid adopted collection prefix');
    }
    used.add(prefix);
  }

  const result = new Map<string, string>();
  for (const name of names) {
    const existing = adopted.get(name);
    if (existing !== undefined) {
      result.set(name, existing);
      continue;
    }
    for (let salt = 0; salt < 256; salt += 1) {
      const candidate = idPrefixFor(name, salt);
      if (used.has(candidate)) continue;
      used.add(candidate);
      const reply = await call(request, client, 'GET', `/api/collections?filter[idPrefix][eq]=${candidate}&page[size]=1`);
      if (reply.status !== 200 || !Array.isArray(reply.body.data)) {
        throw new Error(`Collection prefix availability query failed (${reply.status})`);
      }
      if (reply.body.data.length > 0) continue;
      result.set(name, candidate);
      break;
    }
    if (!result.has(name)) {
      throw new Error('No available collection prefix found');
    }
  }
  return result;
}

/** The prefix chosen for a collection in this package; reused verbatim across versions. */
export function packagePrefix(prefixes: ReadonlyMap<string, string>, name: string): string {
  const prefix = prefixes.get(name);
  if (prefix === undefined) throw new Error('Collection has no planned prefix');
  return prefix;
}
