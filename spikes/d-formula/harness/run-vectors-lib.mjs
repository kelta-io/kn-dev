// Shared helpers for the vector runner and the probe observer.

// Typed context markers ({"$t": "BigDecimal", "v": "10.50"}) exist for the Java oracle; JSON-wire
// engines (TS, WASM) see what a JSON:API response would carry.
export function wire(v) {
  if (Array.isArray(v)) return v.map(wire);
  if (v && typeof v === 'object') {
    if ('$t' in v) {
      const raw = v.v;
      switch (v.$t) {
        case 'Double':
        case 'Integer':
        case 'Long':
        case 'BigDecimal':
          return typeof raw === 'string' ? JSON.parse(raw) : raw;
        case 'List':
          return (raw ?? []).map(wire);
        case 'Map':
          return wire(raw);
        default:
          return raw;
      }
    }
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, wire(x)]));
  }
  return v;
}


export const exprOf = (c) => (c.exprParts ? c.exprParts.map(([t, n]) => t.repeat(n)).join('') : c.expr);

