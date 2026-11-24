/**
 * The file name of a `Content-Disposition` answer (RFC 6266), for `ApiClient.download`
 * (kn-dev spec p6/12 C30): `filename*` (RFC 8187, UTF-8 only) wins over `filename`. A name is
 * only a suggestion to the browser's save: path separators and control characters are dropped,
 * and an empty result is null.
 */

/** `filename*=UTF-8''<percent-encoded>`, case-insensitive charset, empty language. */
const EXTENDED = /(?:^|;)\s*filename\*\s*=\s*utf-8'[^']*'([^;\s]+)/i;
/** `filename="<quoted>"` (with `\` escapes) or `filename=<token>`. */
const PLAIN = /(?:^|;)\s*filename\s*=\s*(?:"((?:[^"\\]|\\.)*)"|([^;\s"]+))/i;

function cleaned(name: string): string | null {
  // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what it drops.
  const safe = name.replace(/[\u0000-\u001f\u007f/\\]/g, '').trim();
  return safe === '' ? null : safe;
}

export function fileNameOf(header: string | null): string | null {
  if (header === null) {
    return null;
  }
  const extended = EXTENDED.exec(header);
  if (extended?.[1] !== undefined) {
    try {
      const name = cleaned(decodeURIComponent(extended[1]));
      if (name !== null) {
        return name;
      }
    } catch {
      // A malformed encoding falls back to `filename`.
    }
  }
  const plain = PLAIN.exec(header);
  const quoted = plain?.[1];
  if (quoted !== undefined) {
    return cleaned(quoted.replace(/\\(.)/g, '$1'));
  }
  const token = plain?.[2];
  return token === undefined ? null : cleaned(token);
}
