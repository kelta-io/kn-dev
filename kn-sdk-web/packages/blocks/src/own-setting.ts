/**
 * The caller's own value of an object-valued user setting (spec p2/23 → User settings), read and
 * written through `/api/me/setting-values`: `ui.list.mode-choices` (spec p2/28) and
 * `ui.layout.collapsed` (kn-dev spec ops/ui-portability R20). Every host reaches it the same way.
 */
import { type ApiClient, isApiError, type JsonApiResource } from '@kn/sdk';

const PATH = '/api/me/setting-values';

interface Row<T> {
  readonly id: string;
  readonly value: T;
}

async function readRow<T>(client: ApiClient, key: string, parse: (value: unknown) => T): Promise<Row<T> | null> {
  const list = await client.get<{ readonly data: readonly JsonApiResource[] }>(PATH, {
    // kn-core's setting-values routes take `filter[key]` only; `filter[key][eq]` is a 400.
    query: [['filter[key]', key]],
  });
  const row = list.data.data.find((item) => item.attributes?.key === key);
  return row === undefined ? null : { id: row.id, value: parse(row.attributes?.value) };
}

async function patch(client: ApiClient, id: string, value: unknown): Promise<void> {
  await client.patch(`${PATH}/${encodeURIComponent(id)}`, {
    data: { type: 'setting-values', id, attributes: { value } },
  });
}

/**
 * Applies `update` to the caller's stored value of `key` (`parse` of nothing when none is stored)
 * and stores the result, creating the row on the first write. Answers the stored value.
 */
export async function updateOwnSetting<T>(
  client: ApiClient,
  key: string,
  parse: (value: unknown) => T,
  update: (current: T) => T,
): Promise<T> {
  const row = await readRow(client, key, parse);
  if (row !== null) {
    const value = update(row.value);
    await patch(client, row.id, value);
    return value;
  }
  const value = update(parse(undefined));
  try {
    await client.post(PATH, { data: { type: 'setting-values', attributes: { key, value } } });
    return value;
  } catch (error) {
    // Another tab stored the first value meanwhile: merge into it.
    if (!isApiError(error) || error.status !== 409) {
      throw error;
    }
    const stored = await readRow(client, key, parse);
    if (stored === null) {
      throw error;
    }
    const merged = update(stored.value);
    await patch(client, stored.id, merged);
    return merged;
  }
}
