// The order of a collection's fields (kn-dev spec p8/36 R19). Audit fields keep their places; the
// others move among theirs.
import { type ApiClient, type JsonApiResource, recordPath, resourceBody } from '@kn/sdk';

const movable = (field: JsonApiResource): boolean => field.attributes.systemMaintained !== true;

/** `fields` with the movable field at `from` put at `to`, both counted among the movable ones. */
export function moved(fields: readonly JsonApiResource[], from: number, to: number): readonly JsonApiResource[] {
  const order = fields.filter(movable);
  const [field] = order.splice(from, 1);
  if (field === undefined) return fields;
  order.splice(to, 0, field);
  let next = 0;
  return fields.map((current) => (movable(current) ? (order[next++] ?? current) : current));
}

export interface OrderChange {
  readonly id: string;
  readonly before: unknown;
  readonly after: number;
}

/**
 * The `fieldOrder` writes that turn `stored` into `next`, only for fields whose number changes. The
 * places keep their stored numbers when those are in order; else each takes its place in the list.
 */
export function orderChanges(stored: readonly JsonApiResource[], next: readonly JsonApiResource[]): OrderChange[] {
  const numbers = stored.map((field) => field.attributes.fieldOrder);
  const ordered = numbers.every((number, index) => {
    const before = index === 0 ? Number.NEGATIVE_INFINITY : numbers[index - 1];
    return typeof number === 'number' && typeof before === 'number' && number > before;
  });
  return next.flatMap((field, index) => {
    const after = ordered ? (numbers[index] as number) : index;
    const before = field.attributes.fieldOrder;
    return movable(field) && before !== after ? [{ id: field.id, before, after }] : [];
  });
}

/**
 * Writes the changes, one `PATCH` per field: `/api/operations` takes no definition change (kn-dev
 * spec p10/02 R9). When one is refused, the ones before it are put back, and the refusal is thrown.
 */
export async function writeOrder(client: ApiClient, changes: readonly OrderChange[]): Promise<void> {
  const write = (id: string, fieldOrder: unknown): Promise<unknown> =>
    client.patch(recordPath('fields', id), resourceBody('fields', { attributes: { fieldOrder } }, id));
  const written: OrderChange[] = [];
  try {
    for (const change of changes) {
      await write(change.id, change.after);
      written.push(change);
    }
  } catch (error) {
    for (const change of written.reverse()) {
      await write(change.id, change.before).catch(() => undefined);
    }
    throw error;
  }
}
