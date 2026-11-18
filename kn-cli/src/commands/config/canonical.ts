/**
 * An item form as text (kn-dev spec p5/20 C19): keys sorted by code point at every level, two
 * spaces per level, one final newline: spec p2/08's canonical pretty form for the values JSON can
 * carry, so `get > f.json` then `apply -f f.json` sends the item back unchanged.
 */

function byCodePoint(a: string, b: string): number {
  const left = Array.from(a, (character) => character.codePointAt(0) ?? 0);
  const right = Array.from(b, (character) => character.codePointAt(0) ?? 0);
  for (let index = 0; index < Math.min(left.length, right.length); index += 1) {
    const difference = (left[index] ?? 0) - (right[index] ?? 0);
    if (difference !== 0) return difference;
  }
  return left.length - right.length;
}

function sorted(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(sorted);
  if (typeof value === 'object' && value !== null) {
    const object = value as Record<string, unknown>;
    return Object.fromEntries(
      Object.keys(object)
        .sort(byCodePoint)
        .map((key) => [key, sorted(object[key])]),
    );
  }
  return value;
}

export function canonicalPretty(value: unknown): string {
  return `${JSON.stringify(sorted(value), null, 2)}\n`;
}
