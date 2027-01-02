/**
 * The items a reference by key may name (kn-dev spec p8/43 R2): each by its display name, with the
 * key a form stores. Read once per type and shared by every form on the page.
 */
import { type ApiClient, fetchAllPages } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import type { ComboboxOption } from '@kn/ui';
import { queryOptions } from '@tanstack/react-query';

/** One item of a config type: its id and attributes. */
export interface ReferenceItem {
  readonly id: string;
  readonly attributes: Readonly<Record<string, unknown>>;
}

/** The key a reference stores: a type's natural key is its `name`, else its `key`. */
export const referenceKey = ({ attributes }: ReferenceItem): string => String(attributes.name ?? attributes.key ?? '');

/** Every item of `type`, whatever its page; refused when the caller may not read the type. */
export const referenceItems = (api: ApiClient, type: string) =>
  queryOptions({
    queryKey: ['reference-items', type],
    queryFn: ({ signal }) =>
      fetchAllPages<ReferenceItem>(api, `/api/${encodeURIComponent(type)}`, { 'page[size]': 200 }, { signal }),
    retry: false,
  });

export function useReferenceItems(type: string) {
  return referenceItems(useApi(), type);
}

/** An item as an option: its display name, and its key when they differ. */
export function referenceOption(item: ReferenceItem): ComboboxOption {
  const key = referenceKey(item);
  const { displayName } = item.attributes;
  const named = typeof displayName === 'string' && displayName !== '' && displayName !== key;
  return { value: key, label: named ? `${displayName} (${key})` : key };
}

/** The items `query` finds by display name or key, sorted by what the list shows. */
export function referenceOptions(
  items: readonly ReferenceItem[],
  credentialTypes: readonly string[] | undefined,
  query: string,
): readonly ComboboxOption[] {
  const needle = query.trim().toLowerCase();
  return items
    .filter(
      ({ attributes }) => credentialTypes === undefined || credentialTypes.includes(String(attributes.credentialType)),
    )
    .map(referenceOption)
    .filter(({ value, label }) => value !== '' && label.toLowerCase().includes(needle))
    .sort((a, b) => a.label.localeCompare(b.label));
}
