/**
 * HTML attribute values as a browser reads them. kn-identity's pages are autoescaped (minijinja):
 * `/` is `&#x2f;`, `=` is `&#x3d;`, `&` is `&amp;` (kn-identity `pages.rs`). A helper that decodes
 * only `&amp;` turns `&#x2f;gate-a&#x2f;forgot-password` into `/gate-a/&` (gate run 44630620541).
 * One pass, so `&amp;#x2f;` stays the text `&#x2f;`.
 */
const NAMED: Record<string, string> = { amp: '&', quot: '"', apos: "'", lt: '<', gt: '>' };

export function decodeEntities(value: string): string {
  return value.replace(/&(#x[0-9a-f]+|#[0-9]+|amp|quot|apos|lt|gt);/gi, (whole, name: string) => {
    if (name[0] === '#') {
      const code = name[1] === 'x' || name[1] === 'X' ? Number.parseInt(name.slice(2), 16) : Number.parseInt(name.slice(1), 10);
      return code <= 0x10ffff ? String.fromCodePoint(code) : whole;
    }
    return NAMED[name.toLowerCase()] ?? whole;
  });
}
