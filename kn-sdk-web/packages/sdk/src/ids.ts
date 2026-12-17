/**
 * Wire ids (kn-dev spec p10/09 R1-R3, R42): `<prefix>_<22 base-62 characters>`. The mirror of the
 * Rust crate `kn-wire-id`; both read `kn-protocol/ids.vectors.json`. A client never parses the body
 * (R20): it compares ids as strings and reads the prefix.
 */

const ALPHABET = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';
const MAX = (1n << 128n) - 1n;
const SHAPE = /^[a-z]{3}_[0-9A-Za-z]{22}$/;
// biome-ignore lint/plugin: the codec itself (spec p10/09 R6).
const UUID = /^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$/;

/** A wire id of the prefix `P`. */
export type WireId<P extends string = string> = `${P}_${string}`;

/** Why a string is not the wire id expected. */
export type WireIdReason = 'malformed' | 'wrongIdPrefix' | 'bareUuid';

export class WireIdError extends Error {
  readonly reason: WireIdReason;
  constructor(reason: WireIdReason, message: string) {
    super(message);
    this.name = 'WireIdError';
    this.reason = reason;
  }
}

/** Whether `text` has the R1 shape. */
export function isWireId(text: string): text is WireId {
  return SHAPE.test(text);
}

/** The prefix of a wire id, or `undefined` when `text` is no wire id. */
export function wireIdPrefix(text: string): string | undefined {
  return isWireId(text) ? text.slice(0, 3) : undefined;
}

/** Writes `uuid` as a wire id of `prefix`. */
export function encodeWireId<P extends string>(prefix: P, uuid: string): WireId<P> {
  if (!/^[a-z]{3}$/.test(prefix)) {
    throw new WireIdError('malformed', `invalid wire id prefix: ${prefix}`);
  }
  if (!UUID.test(uuid)) {
    throw new WireIdError('malformed', 'not a uuid');
  }
  let value = BigInt(`0x${uuid.replaceAll('-', '')}`);
  let body = '';
  for (let i = 0; i < 22; i += 1) {
    body = ALPHABET[Number(value % 62n)] + body;
    value /= 62n;
  }
  return `${prefix}_${body}` as WireId<P>;
}

/** Reads a wire id into its prefix and lower-case UUID. */
export function decodeWireId(text: string): { readonly prefix: string; readonly uuid: string } {
  if (!isWireId(text)) {
    throw new WireIdError(UUID.test(text) ? 'bareUuid' : 'malformed', 'not a wire id');
  }
  let value = 0n;
  for (const character of text.slice(4)) {
    value = value * 62n + BigInt(ALPHABET.indexOf(character));
  }
  if (value > MAX) {
    throw new WireIdError('malformed', 'wire id body above the maximum');
  }
  const hex = value.toString(16).padStart(32, '0');
  const uuid = `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  return { prefix: text.slice(0, 3), uuid };
}
