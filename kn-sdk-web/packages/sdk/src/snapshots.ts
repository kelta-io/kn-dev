/**
 * Data snapshots (kn-dev spec p10/07): the request of `POST /api/data-snapshots` and the readers of
 * a snapshot's items. Nothing here sends a request; the transport does. `readSnapshot` finds the
 * pinned value of one item by its kind and key, so a client that wants "what the run saw" reads it
 * from the snapshot, never from the live record.
 */

export type SnapshotItemKind = 'setting' | 'config' | 'record';

/** One stored item, as `GET /api/data-snapshots/{id}` and `…/items` serve it. */
export interface SnapshotItem {
  readonly kind: SnapshotItemKind;
  readonly key: Readonly<Record<string, unknown>>;
  readonly version: number | null;
  readonly value: Readonly<Record<string, unknown>> | unknown;
  readonly fieldsOmitted?: readonly string[];
  readonly redacted?: boolean;
  readonly digest: string;
}

export interface SnapshotCapture {
  readonly spec: string;
  readonly params?: Readonly<Record<string, unknown>>;
  readonly label?: string;
  readonly retainDays?: number;
  readonly subject?: { readonly collection: string; readonly id: string };
}

/** The JSON:API document that captures a snapshot of `spec`. */
export function snapshotRequest(capture: SnapshotCapture): Record<string, unknown> {
  const { subject, ...attributes } = capture;
  return {
    data: {
      type: 'data-snapshots',
      attributes: {
        ...attributes,
        ...(subject === undefined ? {} : { subject }),
      },
    },
  };
}

/** The items of a snapshot document (`data.attributes.items`); empty when it holds none. */
export function snapshotItems(document: unknown): readonly SnapshotItem[] {
  const items = (document as { data?: { attributes?: { items?: unknown } } } | null)?.data?.attributes?.items;
  return Array.isArray(items) ? (items as SnapshotItem[]) : [];
}

/**
 * The pinned item of `kind` whose key holds every member of `key` (a record: `{collection, id}`; a
 * setting: `{key}`; a config item: `{type, name}`), or `undefined`.
 */
export function readSnapshot(
  document: unknown,
  kind: SnapshotItemKind,
  key: Readonly<Record<string, unknown>>,
): SnapshotItem | undefined {
  return snapshotItems(document).find(
    (item) => item.kind === kind && Object.entries(key).every(([name, value]) => item.key[name] === value),
  );
}
