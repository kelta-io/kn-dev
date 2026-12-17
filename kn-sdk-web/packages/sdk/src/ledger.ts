/**
 * The documents of a ledger's two routes (kn-dev spec p10/04 R10, R16): `POST /api/{ledger}/_postings`
 * posts a balanced group of entries once per `postingKey`, `POST /api/{ledger}/_reversals` reverses
 * a posted group once. A builder makes the JSON:API document and reads the answer's resource; it
 * sends nothing (the transport sets the media type).
 */

import type { Linkage } from './atomic.ts';
import type { RecordWrite } from './jsonapi.ts';

/** The resource type of a posting document and answer. */
export const LEDGER_POSTINGS = 'ledger-postings';
/** The resource type of a reversal document and answer. */
export const LEDGER_REVERSALS = 'ledger-reversals';

/** One entry of a posting: its attributes, and its reference fields as linkages. */
export interface LedgerEntryWrite {
  readonly attributes: RecordWrite['attributes'];
  readonly relationships?: Readonly<Record<string, Linkage | null>>;
}

/** An entry that carries relationships, as the route takes it. */
export interface ResourcedEntry {
  readonly attributes: LedgerEntryWrite['attributes'];
  readonly relationships?: Readonly<Record<string, { readonly data: Linkage | null }>>;
}

/** The `ledger-postings` request document. */
export interface LedgerPostingDocument {
  readonly data: {
    readonly type: typeof LEDGER_POSTINGS;
    readonly attributes: {
      readonly postingKey: string;
      readonly entries: readonly (LedgerEntryWrite['attributes'] | ResourcedEntry)[];
    };
  };
}

/** The `ledger-reversals` request document. */
export interface LedgerReversalDocument {
  readonly data: {
    readonly type: typeof LEDGER_REVERSALS;
    readonly attributes: {
      readonly postingKey: string;
      readonly group: string;
      readonly effectiveDate?: string;
      readonly reason?: string;
    };
  };
}

/** What a posting or a reversal answers (`201`, or `200` for a replay). */
export interface LedgerGroupResource {
  readonly type: typeof LEDGER_POSTINGS | typeof LEDGER_REVERSALS;
  /** The `entryGroup`. */
  readonly id: string;
  readonly attributes: {
    readonly postingKey: string;
    /** The entries' ids in line order. */
    readonly entryIds: readonly string[];
    /** On a reversal: the group it reversed. */
    readonly group?: string;
  };
}

/** `ledger-postings`: `entries` posted as one group under `postingKey` (a replay of the same content answers the group). */
export function ledgerPosting(postingKey: string, entries: readonly LedgerEntryWrite[]): LedgerPostingDocument {
  const resourced = entries.some((entry) => entry.relationships !== undefined);
  return {
    data: {
      type: LEDGER_POSTINGS,
      attributes: {
        postingKey,
        entries: resourced
          ? entries.map((entry) => ({
              attributes: entry.attributes,
              ...(entry.relationships === undefined
                ? {}
                : {
                    relationships: Object.fromEntries(
                      Object.entries(entry.relationships).map(([name, data]) => [name, { data }]),
                    ),
                  }),
            }))
          : entries.map((entry) => entry.attributes),
      },
    },
  };
}

/** `ledger-reversals`: the whole group `group`, once, as contra entries; `effectiveDate` and `reason` are optional. */
export function ledgerReversal(
  postingKey: string,
  group: string,
  options: { readonly effectiveDate?: string; readonly reason?: string } = {},
): LedgerReversalDocument {
  return {
    data: {
      type: LEDGER_REVERSALS,
      attributes: {
        postingKey,
        group,
        ...(options.effectiveDate === undefined ? {} : { effectiveDate: options.effectiveDate }),
        ...(options.reason === undefined ? {} : { reason: options.reason }),
      },
    },
  };
}
