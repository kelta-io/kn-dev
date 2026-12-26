/**
 * Wire ids for the acceptance suites (kn-dev spec p10/09 R44): `wire('usr', uuid)` writes a stored
 * UUID as the id every API serves and takes (`<prefix>_<22 base-62 characters>`, R1, R2). Ids a
 * test reads from a response need no helper; an id a test hardcodes (a fixture, a "missing" id, a
 * path built by hand) goes through it. `scripts/lint-ids.py --tests` fails on a UUID literal that
 * neither uses it nor is marked `// claim` or `// internal`.
 */

const ALPHABET = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';

export function wire(prefix: string, uuid: string): string {
  if (!/^[a-z]{3}$/.test(prefix)) {
    throw new Error(`invalid wire id prefix: ${prefix}`);
  }
  if (!/^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/.test(uuid)) {
    throw new Error(`not a uuid: ${uuid}`);
  }
  let value = BigInt(`0x${uuid.replaceAll('-', '')}`);
  let body = '';
  for (let i = 0; i < 22; i += 1) {
    body = ALPHABET[Number(value % 62n)] + body;
    value /= 62n;
  }
  return `${prefix}_${body}`;
}

/** Decode a canonical wire id when a documented API projection explicitly retains stored UUIDs. */
export function storedId(prefix: string, id: string): string {
  if (!/^[a-z]{3}$/.test(prefix) || id.slice(0, 4) !== `${prefix}_` || !/^[0-9A-Za-z]{22}$/.test(id.slice(4))) {
    throw new Error(`invalid ${prefix} wire id: ${id}`);
  }
  let value = 0n;
  for (const character of id.slice(4)) {
    value = value * 62n + BigInt(ALPHABET.indexOf(character));
  }
  const hex = value.toString(16).padStart(32, '0');
  if (hex.length !== 32) {
    throw new Error(`wire id exceeds UUID width: ${id}`);
  }
  const uuid = `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  if (wire(prefix, uuid) !== id) {
    throw new Error(`noncanonical ${prefix} wire id: ${id}`);
  }
  return uuid;
}

/**
 * A collection's `idPrefix` (R7) for a test collection named `name`: three lowercase letters from
 * a hash of the name and the attempt number.
 */
export function idPrefixFor(name: string, salt: number): string {
  let hash = 2166136261 + salt * 16777619;
  for (const character of name) {
    hash = Math.imul(hash ^ character.charCodeAt(0), 16777619) >>> 0;
  }
  let prefix = '';
  for (let i = 0; i < 3; i += 1) {
    prefix += String.fromCharCode(97 + (hash % 26));
    hash = (Math.floor(hash / 26) ^ (hash << 5)) >>> 0;
  }
  return prefix;
}

/** Retry a prefix collision without replaying unrelated collection failures. */
export async function withCollectionPrefix<T extends { status: number; body: Record<string, unknown> }>(
  name: string,
  create: (idPrefix: string) => Promise<T>,
): Promise<T> {
  for (let attempt = 0; ; attempt += 1) {
    const result = await create(idPrefixFor(name, attempt));
    if (attempt === 7) return result;
    if (result.status !== 400 && result.status !== 409) return result;
    const errors = result.body.errors as Array<{ code?: string; source?: { pointer?: string } }> | undefined;
    const collision = Array.isArray(errors) && errors.some(({ code, source }) =>
      (code === 'unique' || code === 'UNIQUE_VIOLATION') && source?.pointer === '/data/attributes/idPrefix',
    );
    if (!collision) return result;
  }
}
