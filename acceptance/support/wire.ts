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

/**
 * A collection's `idPrefix` (R7) for a test collection named `name`: three lowercase letters from
 * a hash of the name, so one name always gets one prefix and a clash (`409 UNIQUE_VIOLATION` on
 * `idPrefix`) is retried with the next `salt`.
 */
export function idPrefixFor(name: string, salt = 0): string {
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
