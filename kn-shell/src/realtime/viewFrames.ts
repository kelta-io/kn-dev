// The view-watch frames of `kn.realtime.v1` (spec p2/29 annex §5). A frame is checked here, field
// by field, before it reaches a watch: a malformed one closes the gate instead of being ignored.
// `sequence` is a decimal string bounded to a signed 64-bit integer, compared exactly.

/** What a watch tells its host. Every kind but `acked` ends the watch. */
export type ViewWatchEvent =
  | { readonly kind: 'acked' }
  | { readonly kind: 'invalidated'; readonly reason: 'refresh' | 'access' | 'resync' }
  | { readonly kind: 'denied' }
  | { readonly kind: 'unavailable' }
  /** The socket or the frames can no longer vouch for the watch. */
  | { readonly kind: 'lost'; readonly cause: 'disconnect' | 'token' | 'gap' | 'malformed' }
  /** The server answers no view watch: the view stays unavailable, with no fallback. */
  | { readonly kind: 'unsupported' };

export type ViewWatchListener = (event: ViewWatchEvent) => void;

export type ViewFrame = {
  readonly subscriptionId: string;
  readonly watchGeneration: string;
  readonly sequence: string;
} & ({ readonly kind: 'acked' } | { readonly kind: 'closing'; readonly event: ViewWatchEvent });

// biome-ignore lint/plugin: a socket's subscriptionId is client-chosen and stays a UUID (spec p10/09 R35).
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const NIL_UUID = '00000000-0000-0000-0000-000000000000';
const SEQUENCE = /^[1-9][0-9]{0,18}$/;
const MAX_SEQUENCE = 9223372036854775807n;

const isUuid = (value: unknown): value is string => typeof value === 'string' && UUID.test(value);

function isSequence(value: unknown): value is string {
  return typeof value === 'string' && SEQUENCE.test(value) && BigInt(value) <= MAX_SEQUENCE;
}

/** `older`: not after `last`, ignored. `next`: exactly one after. `gap`: frames were missed. */
export function sequenceStep(last: string, sequence: string): 'older' | 'next' | 'gap' {
  const distance = BigInt(sequence) - BigInt(last);
  if (distance <= 0n) {
    return 'older';
  }
  return distance === 1n ? 'next' : 'gap';
}

function closing(value: Readonly<Record<string, unknown>>): ViewWatchEvent | null {
  switch (value.type) {
    case 'view.invalidated':
      return value.reason === 'refresh' || value.reason === 'access' || value.reason === 'resync'
        ? { kind: 'invalidated', reason: value.reason }
        : null;
    case 'view.denied':
      return value.code === 'VIEW_NOT_FOUND' ? { kind: 'denied' } : null;
    case 'view.unavailable':
      return { kind: 'unavailable' };
    default:
      return null;
  }
}

/** The checked frame, or `null` when it is not a well-formed member of the family. */
export function readViewFrame(value: Readonly<Record<string, unknown>>): ViewFrame | null {
  const { subscriptionId, watchGeneration, sequence } = value;
  if (!isUuid(subscriptionId) || !isUuid(watchGeneration) || watchGeneration === NIL_UUID || !isSequence(sequence)) {
    return null;
  }
  const base = { subscriptionId, watchGeneration, sequence };
  if (value.type === 'view.subscribed') {
    return { ...base, kind: 'acked' };
  }
  const event = closing(value);
  return event === null ? null : { ...base, kind: 'closing', event };
}
