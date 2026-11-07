// The admin settings read and the tenant override writes, shared by `kn.settings` and `kn.quotas`
// (spec p2/19 R9, R10): `GET /api/admin/settings?include=values` gives each setting's effective
// value, its source and the stored values behind it; an override is this tenant's own value,
// created, changed or removed through `/api/admin/setting-values`.
import { type ApiClient, createSettingValue, deleteSettingValue, updateSettingValue } from '@kn/sdk';

export interface Setting {
  readonly id: string;
  readonly attributes: {
    readonly key: string;
    readonly value: unknown;
    readonly source?: { readonly scope?: string; readonly scopeId?: string | null };
    readonly definition?: Readonly<Record<string, unknown>> & {
      readonly label?: string;
      readonly description?: string;
      readonly category?: string;
      readonly schema?: Readonly<Record<string, unknown>>;
      readonly quota?: Readonly<Record<string, unknown>>;
    };
  };
  readonly meta?: { readonly usage?: { readonly used?: unknown } };
}

export interface StoredValue {
  readonly id: string;
  readonly attributes: { readonly key: string; readonly scope: string; readonly value: unknown };
}

export interface SettingsRead {
  readonly settings: readonly Setting[];
  /** This tenant's own value of each key, by key. */
  readonly overrides: ReadonlyMap<string, StoredValue>;
}

export async function readSettings(api: ApiClient, signal: AbortSignal): Promise<SettingsRead> {
  const reply = await api.get<{ readonly data: readonly Setting[]; readonly included?: readonly StoredValue[] }>(
    '/api/admin/settings',
    { signal, query: { include: 'values' } },
  );
  const overrides = new Map<string, StoredValue>();
  for (const value of reply.data.included ?? []) {
    if (value.attributes?.scope === 'tenant') {
      overrides.set(value.attributes.key, value);
    }
  }
  return { settings: reply.data.data, overrides };
}

/** Stores `value` as this tenant's override of `key`: a new value, or a change to its own. */
export async function saveOverride(
  api: ApiClient,
  key: string,
  existing: StoredValue | undefined,
  value: unknown,
): Promise<void> {
  if (existing === undefined) {
    await createSettingValue(api, { key, scope: 'tenant', value });
  } else {
    await updateSettingValue(api, existing.id, value);
  }
}

/** Removes this tenant's override: the inherited value shows again; nothing is copied down. */
export async function removeOverride(api: ApiClient, existing: StoredValue): Promise<void> {
  await deleteSettingValue(api, existing.id);
}
