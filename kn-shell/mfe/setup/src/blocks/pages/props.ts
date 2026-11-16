// Reading a block's resolved props: the runtime checked them against the block's schema, so these
// only narrow the types. A block takes route names, collection names and choices from here, never
// from a constant (spec p2/41 → Pages and chrome become blocks).
export type BlockProps = Readonly<Record<string, unknown>>;

/** A non-empty string prop, else null. */
export function text(value: unknown): string | null {
  return typeof value === 'string' && value !== '' ? value : null;
}

/** An optional route name: present only when the prop holds one. */
export function routeOf(value: unknown): string | undefined {
  return text(value) ?? undefined;
}

/** A list of positive integers, in the order given, without duplicates. */
export function integers(value: unknown): number[] {
  return Array.isArray(value)
    ? [...new Set(value.filter((n): n is number => Number.isInteger(n) && (n as number) > 0))]
    : [];
}
