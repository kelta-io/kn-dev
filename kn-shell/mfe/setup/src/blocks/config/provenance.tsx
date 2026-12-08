// Where a config item came from, and whether the tenant changed it (kn-dev spec p2/33 R32, R33;
// spec p2/19 R2): the config items API (`GET /api/admin/config/types/{type}/items`, spec p2/08)
// serves each row's `provenance` (`tenant`, `core`, `module:<id>`, `bundle:<key>`) and `modified`
// (a package row the tenant edited). `kn.config-editor` shows both for every config type: a column
// in its list and a line above an item's form. Revert is the history's; reset to the package's
// content is spec p2/41's `kn.admin-changes`. The read needs VIEW_SETUP, as every config editor
// does; a refusal leaves the column empty and never hides the list.
import type { ExtraColumn } from '@kn/blocks';
import { fetchAllPages, type JsonApiResource } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Badge, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useMemo } from 'react';
import { configItemsPath } from '../../api.ts';

export interface Provenance {
  readonly provenance: string;
  readonly modified: boolean;
}

interface ConfigItem {
  readonly attributes: {
    readonly provenance?: unknown;
    readonly modified?: unknown;
    readonly recordId?: unknown;
    readonly deleted?: unknown;
  };
}

/** The items API's largest page: a type's items in as few reads as it allows. */
const PAGE_SIZE = '1000';

/** Each live item's provenance by its record id; a deleted package row has no record and is left out. */
export function provenanceByRecord(items: readonly ConfigItem[]): ReadonlyMap<string, Provenance> {
  const byRecord = new Map<string, Provenance>();
  for (const { attributes } of items) {
    if (typeof attributes.recordId !== 'string' || attributes.deleted === true) continue;
    byRecord.set(attributes.recordId, {
      provenance: typeof attributes.provenance === 'string' ? attributes.provenance : 'tenant',
      modified: attributes.modified === true,
    });
  }
  return byRecord;
}

/** The provenance of every item of `configType`, read again on each mount, so a save shows on return. */
export function useConfigProvenance(configType: string) {
  const api = useApi();
  return useQuery({
    queryKey: ['config-provenance', configType],
    staleTime: 0,
    queryFn: async ({ signal }) =>
      provenanceByRecord(
        await fetchAllPages<ConfigItem>(api, configItemsPath(configType), { 'page[size]': PAGE_SIZE }, { signal }),
      ),
  });
}

/** A provenance's words: this workspace, Core, a module or a bundle by name, else the value itself. */
export function useProvenanceLabel(): (provenance: string) => string {
  const t = useT();
  return (provenance) => {
    if (provenance === 'tenant') return t('core.config.fromTenant');
    if (provenance === 'core') return t('core.config.fromCore');
    const [kind, ...rest] = provenance.split(':');
    const name = rest.join(':');
    if (name !== '' && (kind === 'module' || kind === 'bundle')) {
      return t(kind === 'module' ? 'core.config.fromModule' : 'core.config.fromBundle', { name });
    }
    return provenance;
  };
}

/** One item's provenance and, for a package row the tenant changed, the "Modified" mark. */
export function ProvenanceLabel({ value }: { readonly value: Provenance }): ReactNode {
  const t = useT();
  const label = useProvenanceLabel();
  return (
    <span className="inline-flex items-center gap-2" data-testid="config-provenance" data-provenance={value.provenance}>
      <span>{label(value.provenance)}</span>
      {value.modified ? (
        <Badge tone="warning" testId="config-modified">
          {t('core.config.modified')}
        </Badge>
      ) : null}
    </span>
  );
}

/** The list's provenance column: empty for a row the read does not (yet) name. */
export function useProvenanceColumn(configType: string): readonly ExtraColumn[] {
  const t = useT();
  const items = useConfigProvenance(configType);
  const label = t('core.config.provenance');
  return useMemo(
    () => [
      {
        key: 'provenance',
        label,
        cell: (record: JsonApiResource) => {
          const value = items.data?.get(record.id);
          return value === undefined ? null : <ProvenanceLabel value={value} />;
        },
      },
    ],
    [items.data, label],
  );
}

/** Above an item's form: where it came from, and the mark when the tenant changed a package row. */
export function ItemProvenance({ configType, id }: { readonly configType: string; readonly id: string }): ReactNode {
  const t = useT();
  const items = useConfigProvenance(configType);
  const value = items.data?.get(id);
  if (value === undefined) return null;
  return (
    <p className="flex items-center gap-2 text-sm" data-testid="config-item-provenance">
      <span className="text-muted-fg">{t('core.config.provenance')}</span>
      <ProvenanceLabel value={value} />
    </p>
  );
}
