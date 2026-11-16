// `kn.admin-changes` (spec p2/41 → Recovery, the `core.recovery` screen): the admin set's package rows
// that the tenant modified or deleted, or whose package content moved (`packageUpdate`), read from the
// config read API (`GET /api/admin/config/types/{type}/items`). The admin set is the `sets` prop:
// each a config type, optionally narrowed to items whose `content[field]` is one of `values` (the
// `ui-messages` of area `setup`, the `ui-menus` of region `setup` or `user`). Each row shows its
// difference from the packaged content (`…/items/{key}/packaged`) and resets alone; Reset all resets
// every one (`scope: "admin-ui"`). Both are confirmed over the difference, the target named as the
// server returned it (R19), and write through `POST /api/admin/config/item-resets`. Tenant rows are
// never listed. It works the same in and out of safe mode: it reads only the API.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { type ApiPath, fetchAllPages, isApiError, type JsonApiResource } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { Badge, Button, EmptyState, ErrorMessage, Section, Skeleton, toast, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { PrivilegedConfirm } from '../confirm.tsx';

type Json = Readonly<Record<string, unknown>>;

const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** One config type of the admin set, narrowed by a content field when `field` is set. */
export interface AdminSet {
  readonly configType: string;
  readonly field?: string | undefined;
  readonly values?: readonly string[] | undefined;
}

/** The `sets` prop; a malformed entry is left out. */
export function adminSets(value: unknown): AdminSet[] {
  if (!Array.isArray(value)) {
    return [];
  }
  return value.flatMap((item): AdminSet[] => {
    if (!isObject(item) || typeof item.configType !== 'string' || item.configType === '') {
      return [];
    }
    const values = Array.isArray(item.values) ? item.values.filter((v): v is string => typeof v === 'string') : [];
    return [
      typeof item.field === 'string' && item.field !== ''
        ? { configType: item.configType, field: item.field, values }
        : { configType: item.configType },
    ];
  });
}

/** A changed package row. */
export interface AdminChange {
  readonly configType: string;
  readonly key: string;
  readonly state: 'modified' | 'deleted' | 'update';
  readonly content: Json | null;
}

/** A package row (`core` or a module) the tenant changed, or whose package content moved. */
export function changeOf(set: AdminSet, item: { readonly attributes: Json }): AdminChange | null {
  const a = item.attributes;
  const provenance = typeof a.provenance === 'string' ? a.provenance : '';
  if (provenance !== 'core' && !provenance.startsWith('module:')) {
    return null;
  }
  const content = isObject(a.content) ? a.content : null;
  if (set.field !== undefined) {
    const value = content?.[set.field];
    if (typeof value !== 'string' || !(set.values ?? []).includes(value)) {
      return null;
    }
  }
  const state =
    a.deleted === true ? 'deleted' : a.packageUpdate === true ? 'update' : a.modified === true ? 'modified' : null;
  const key = typeof a.key === 'string' ? a.key : '';
  return state === null || key === '' ? null : { configType: set.configType, key, state, content };
}

/** Each top-level field whose value differs, with both values. */
export function differences(
  current: Json | null,
  packaged: Json | null,
): { field: string; from: string; to: string }[] {
  const shown = (value: unknown): string => (value === undefined ? '∅' : JSON.stringify(value));
  const fields = [...new Set([...Object.keys(current ?? {}), ...Object.keys(packaged ?? {})])].sort();
  return fields
    .filter((field) => JSON.stringify(current?.[field]) !== JSON.stringify(packaged?.[field]))
    .map((field) => ({ field, from: shown(current?.[field]), to: shown(packaged?.[field]) }));
}

const itemsPath = (configType: string): ApiPath =>
  `/api/admin/config/types/${encodeURIComponent(configType)}/items` as ApiPath;
const RESETS: ApiPath = '/api/admin/config/item-resets';

function useChanges(sets: readonly AdminSet[]) {
  const client = useApi();
  return useQuery({
    queryKey: ['kn', client.slug, 'admin-changes', sets],
    queryFn: async ({ signal }) => {
      const lists = await Promise.all(
        sets.map((set) =>
          fetchAllPages<JsonApiResource>(client, itemsPath(set.configType), [['page[size]', '1000']], { signal }),
        ),
      );
      return sets.flatMap((set, index) =>
        (lists[index] ?? []).flatMap((item) => {
          const change = changeOf(set, item);
          return change === null ? [] : [change];
        }),
      );
    },
  });
}

/** The packaged content of one row, for its difference. */
function Difference({ change }: { readonly change: AdminChange }): ReactNode {
  const t = useT();
  const client = useApi();
  const packaged = useQuery({
    queryKey: ['kn', client.slug, 'packaged-config-items', change.configType, change.key],
    queryFn: async ({ signal }) => {
      const response = await client.get<{ data: { attributes: { item?: unknown } } }>(
        `${itemsPath(change.configType)}/${encodeURIComponent(change.key)}/packaged` as ApiPath,
        { signal },
      );
      const item = response.data.data.attributes.item;
      return isObject(item) ? item : null;
    },
    retry: false,
  });
  if (packaged.isPending) {
    return <Skeleton className="h-8 w-full" />;
  }
  if (packaged.isError) {
    return (
      <ErrorMessage
        detail={isApiError(packaged.error) ? packaged.error.detail : null}
        onRetry={() => void packaged.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const changes = differences(change.content, packaged.data);
  return changes.length === 0 ? (
    <p className="text-muted-fg text-xs">{t('core.config.noChange')}</p>
  ) : (
    <ul className="grid gap-1 font-mono text-xs" data-testid={`admin-changes-diff-${change.configType}-${change.key}`}>
      {changes.map((entry) => (
        <li key={entry.field}>{t('core.config.change', entry)}</li>
      ))}
    </ul>
  );
}

const STATE_MESSAGE = {
  modified: 'core.recovery.modified',
  deleted: 'core.recovery.deleted',
  update: 'core.recovery.update',
} as const;

type Confirming = { readonly kind: 'one'; readonly change: AdminChange } | { readonly kind: 'all' } | null;

export function AdminChanges({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const sets = useMemo(() => adminSets(props.sets), [props.sets]);
  const changes = useChanges(sets);
  const [confirming, setConfirming] = useState<Confirming>(null);
  const reread = async (): Promise<void> => {
    await queries.invalidateQueries({ queryKey: ['kn', client.slug, 'admin-changes'] });
    await queries.invalidateQueries({ queryKey: ['kn', client.slug, 'packaged-config-items'] });
  };
  const reset = async (attributes: Json): Promise<void> => {
    await client.post(RESETS, { data: { type: 'config-item-resets', attributes } });
  };

  let body: ReactNode;
  if (changes.isPending) {
    body = <Skeleton className="h-24 w-full" />;
  } else if (changes.isError) {
    body = (
      <ErrorMessage
        detail={isApiError(changes.error) ? changes.error.detail : null}
        requestId={isApiError(changes.error) ? changes.error.requestId : null}
        onRetry={() => void changes.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (changes.data.length === 0) {
    body = <EmptyState title={t('core.recovery.empty')} icon="check" testId="admin-changes-empty" />;
  } else {
    body = (
      <ul className="flex flex-col gap-3" data-testid="admin-changes-list">
        {changes.data.map((change) => {
          const id = `${change.configType}-${change.key}`;
          return (
            <li key={id} data-testid={`admin-change-${id}`} className="flex flex-col gap-2 rounded-md border p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="flex items-center gap-2 text-sm">
                  <span className="text-muted-fg">{change.configType}</span>
                  <span className="font-mono">{change.key}</span>
                  <Badge tone={change.state === 'update' ? 'primary' : 'warning'}>
                    {t(STATE_MESSAGE[change.state])}
                  </Badge>
                </span>
                <Button
                  variant="secondary"
                  size="sm"
                  testId={`admin-change-reset-${id}`}
                  onClick={() => setConfirming({ kind: 'one', change })}
                >
                  {t('core.recovery.reset')}
                </Button>
              </div>
              <Difference change={change} />
            </li>
          );
        })}
      </ul>
    );
  }
  const count = changes.data?.length ?? 0;
  return (
    <Section
      title={t('core.recovery.changes')}
      actions={
        <Button
          variant="danger"
          size="sm"
          testId="admin-changes-reset-all"
          disabled={count === 0}
          onClick={() => setConfirming({ kind: 'all' })}
        >
          {t('core.recovery.resetAll')}
        </Button>
      }
    >
      <div data-testid="admin-changes" className="flex flex-col gap-3">
        {body}
      </div>
      <PrivilegedConfirm
        open={confirming !== null}
        onOpenChange={(open) => (open ? undefined : setConfirming(null))}
        title={t(confirming?.kind === 'all' ? 'core.recovery.resetAllTitle' : 'core.recovery.resetTitle')}
        description={t(
          confirming?.kind === 'all' ? 'core.recovery.resetAllDescription' : 'core.recovery.resetDescription',
        )}
        confirmLabel={t('core.recovery.reset')}
        target={
          confirming?.kind === 'one'
            ? `${confirming.change.configType} ${confirming.change.key}`
            : (changes.data ?? []).map((change) => `${change.configType} ${change.key}`).join(', ')
        }
        onConfirm={async () => {
          if (confirming?.kind === 'one') {
            await reset({ configType: confirming.change.configType, key: confirming.change.key });
          } else {
            await reset({ scope: 'admin-ui' });
          }
        }}
        onDone={() => {
          toast(t('core.recovery.done'), 'success');
          void reread();
        }}
      >
        {confirming?.kind === 'one' ? <Difference change={confirming.change} /> : null}
      </PrivilegedConfirm>
    </Section>
  );
}
