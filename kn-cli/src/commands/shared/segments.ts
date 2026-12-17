/**
 * Path segments (kn-dev spec p5/21 C8): a name or an id goes into a URL path as one
 * percent-encoded segment. Empty, `.`, `..`, or a value holding `/`, `\` or a control character is
 * `INVALID_ARGUMENTS` before any request.
 */
import { isWireId } from '@kn/sdk';
import { CliError } from '../../errors.ts';

/** A wire id (kn-dev spec p10/09 R1): every id the API serves and takes. Case sensitive (R3). */
export const WIRE_ID = { test: (value: string): boolean => isWireId(value) };

/** `value` checked and encoded as one path segment. */
export function segment(value: string, what: string): string {
  // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what it refuses
  if (value === '' || value === '.' || value === '..' || /[/\\\u0000-\u001f\u007f]/.test(value)) {
    throw new CliError('INVALID_ARGUMENTS', `'${printable(value)}' is not a ${what}`);
  }
  return encodeURIComponent(value);
}

function printable(value: string): string {
  // biome-ignore lint/suspicious/noControlCharactersInRegex: shown escaped
  return value.replace(/[\u0000-\u001f\u007f]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, '0')}`);
}
