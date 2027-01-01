// Names inside a definition: nobody sees them, so the builder makes them from what they name.

const LONGEST = 40;

/** A name for `base` that `taken` does not hold: letters, digits and `_`, 40 at most (`report.v1`'s `key`). */
export function freeKey(taken: Iterable<string>, base: string): string {
  const used = new Set(taken);
  const plain = base.replace(/[^A-Za-z0-9_]+/g, '_').replace(/^[^A-Za-z]+/, '');
  const start = (plain === '' ? 'item' : plain.charAt(0).toLowerCase() + plain.slice(1)).slice(0, LONGEST);
  if (!used.has(start)) return start;
  for (let n = 2; ; n += 1) {
    const end = `_${n}`;
    const key = `${start.slice(0, LONGEST - end.length)}${end}`;
    if (!used.has(key)) return key;
  }
}

/** An id for a block that `taken` does not hold, as the server's own are written. */
export function freeId(taken: Iterable<string>, base = 'block'): string {
  const used = new Set(taken);
  let n = 1;
  while (used.has(`${base}-${n}`)) n += 1;
  return `${base}-${n}`;
}

/** The names a formula reads: words outside its texts that are not functions. */
export function namesIn(expression: string): readonly string[] {
  const bare = expression.replace(/"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'/g, ' ');
  const names = bare.match(/[A-Za-z_][A-Za-z0-9_]*(?!\s*\(|[A-Za-z0-9_])/g) ?? [];
  return [...new Set(names)];
}
