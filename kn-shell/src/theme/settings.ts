// The caller's own setting values (kn-dev spec p2/23 → Shell; C6): mode and density are user
// values that roam, written through `/api/me/setting-values` (JSON:API). Last write wins: a `409`
// `CONFLICT` names the stored value in `meta.id`, which is then changed in place (R6).
import { type ApiClient, isApiError, type OwnSettingValueCreate, type OwnSettingValueUpdate } from '@kn/sdk';

const PATH = '/api/me/setting-values';

/** The stored value's id of a `409` `CONFLICT`, else null. */
function conflictId(error: unknown): string | null {
  if (!isApiError(error) || error.status !== 409 || error.code !== 'CONFLICT') {
    return null;
  }
  const id = (error.errors[0]?.meta as Readonly<Record<string, unknown>> | undefined)?.id;
  return typeof id === 'string' && id !== '' ? id : null;
}

/** Stores `value` as the caller's own value of `key`, creating it or replacing the stored one. */
export async function writeOwnSetting(client: ApiClient, key: string, value: unknown): Promise<void> {
  const create: OwnSettingValueCreate = { data: { type: 'setting-values', attributes: { key, value } } };
  try {
    await client.post(PATH, create);
  } catch (error) {
    const id = conflictId(error);
    if (id === null) {
      throw error;
    }
    const update: OwnSettingValueUpdate = { data: { type: 'setting-values', id, attributes: { value } } };
    await client.patch(`${PATH}/${encodeURIComponent(id)}`, update);
  }
}
