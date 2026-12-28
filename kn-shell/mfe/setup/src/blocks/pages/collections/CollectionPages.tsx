// `kn.collection-pages` (kn-dev spec p8/38 R1-R8): who gets which record page and form of the
// collection `id`, and what is added to them. Every `ui-slot-assignments` row of the collection is
// listed, in the order the rows resolve (spec p2/34 R17), and is changed, turned off or removed
// here. A page's row opens the builder (the route `viewRoute`, with `{name}`), and a link leads back to
// the collection (`collectionRoute`, with `{id}`).
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { classifyError, fetchAllByKey, isApiError, records } from '@kn/sdk';
import { recordKeys, useApi, useCollectionDefinition, useRecord } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import {
  Badge,
  Button,
  buttonVariants,
  ErrorMessage,
  Icon,
  Section,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { COLLECTIONS, COMPONENTS, SLOT_ASSIGNMENTS, VIEWS } from '../../../api.ts';
import {
  type Assignment,
  assignmentsOf,
  DETAIL_PAGE,
  FORM_PAGE,
  matching,
  viewDisplayNames,
  viewOf,
} from '../../builder/recordPage.ts';
import { ProvenanceLabel, useConfigProvenance } from '../../config/provenance.tsx';
import { PrivilegedConfirm } from '../confirm.tsx';
import { routeOf, text } from '../props.ts';
import { AssignmentForm, recordSlots } from './AssignmentForm.tsx';
import { generalPage, isForm, isPageSlot, orderPages, orderParts, SLOT_LABELS } from './assignments.ts';

/** The display name of each component by key; the caller's catalog is the server's. */
function useComponentNames(needed: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: ['assignment-components', api.slug],
    enabled: needed,
    queryFn: async ({ signal }) =>
      Object.fromEntries(
        (
          await fetchAllByKey(api, `/api/${COMPONENTS}`, 'key', [[`fields[${COMPONENTS}]`, 'key,displayName']], {
            signal,
          })
        ).map((row) => {
          const a = row.attributes as Readonly<Record<string, unknown>>;
          return [String(a.key), String(a.displayName ?? a.key)];
        }),
      ),
  });
}

interface Editing {
  readonly row: Assignment | null;
  readonly slot: string;
}

export function CollectionPages({ props }: ViewComponentProps): ReactNode {
  const id = text(props.id);
  const collection = useRecord(COLLECTIONS, id ?? '', { enabled: id !== null });
  const t = useT();
  if (id === null) {
    return null;
  }
  if (collection.isPending) {
    return <Skeleton className="h-48 w-full" />;
  }
  if (collection.isError) {
    // A missing or forbidden collection is `kn.collection-header`'s to report, so the screen says it once.
    const kind = classifyError(collection.error);
    return kind === 'not-found' || kind === 'forbidden' ? null : (
      <ErrorMessage
        detail={isApiError(collection.error) ? collection.error.detail : null}
        requestId={isApiError(collection.error) ? collection.error.requestId : null}
        onRetry={() => void collection.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const attributes = collection.data.record.attributes;
  const name = text(attributes.name) ?? id;
  return (
    <Pages
      id={id}
      collection={name}
      label={text(attributes.displayName) ?? name}
      viewRoute={routeOf(props.viewRoute)}
      collectionRoute={routeOf(props.collectionRoute)}
    />
  );
}

function Pages({
  id,
  collection,
  label,
  viewRoute,
  collectionRoute,
}: {
  readonly id: string;
  readonly collection: string;
  readonly label: string;
  readonly viewRoute: string | undefined;
  readonly collectionRoute: string | undefined;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const schema = useCollectionDefinition(SLOT_ASSIGNMENTS);
  const key = [...recordKeys.collection(api.slug, SLOT_ASSIGNMENTS), 'of-collection', collection];
  const list = useQuery({
    queryKey: key,
    queryFn: ({ signal }) => assignmentsOf(api, collection, undefined, { signal }),
  });
  const rows = list.data ?? [];
  const shownViews = [...new Set(rows.map(viewOf).filter((name): name is string => name !== null))].sort();
  const views = useQuery({
    queryKey: [...recordKeys.collection(api.slug, VIEWS), 'names', shownViews],
    enabled: shownViews.length > 0,
    queryFn: () => viewDisplayNames(api, shownViews),
  });
  const components = useComponentNames(rows.some((row) => row.target?.kind === 'component'));
  const provenance = useConfigProvenance(SLOT_ASSIGNMENTS);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [removing, setRemoving] = useState<Assignment | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [stale, setStale] = useState(false);
  /** The server's detail of each row's last refused write. */
  const [refused, setRefused] = useState<Readonly<Record<string, string>>>({});

  const refresh = async (): Promise<void> => {
    await Promise.all([
      queries.invalidateQueries({ queryKey: key }),
      queries.invalidateQueries({ queryKey: ['config-provenance', SLOT_ASSIGNMENTS] }),
    ]);
  };
  const reloaded = async (): Promise<void> => {
    await refresh();
    setStale(true);
  };
  const targetLabel = (row: Assignment): string => {
    const ref = row.target?.ref;
    if (ref === undefined) {
      return t('core.assignments.noTarget');
    }
    return (row.target?.kind === 'view' ? views.data?.[ref] : components.data?.[ref]) ?? ref;
  };
  const audience = (row: Assignment): string => row.profile ?? t('core.assignments.everyone');
  const slotLabel = (slot: string): string => {
    const message = SLOT_LABELS[slot];
    return message === undefined ? slot : t(message);
  };

  /** One write of `row`, matched to what was read: a refusal stays at the row, a stale one reloads (R5). */
  const write = async (row: Assignment, run: () => Promise<unknown>): Promise<void> => {
    setBusy(row.id);
    setStale(false);
    setRefused(({ [row.id]: _old, ...rest }) => rest);
    try {
      await run();
      await refresh();
    } catch (error) {
      if (classifyError(error) === 'stale-write') {
        await reloaded();
      } else if (classifyError(error) === 'confirmation-required') {
        throw error;
      } else {
        const detail = (isApiError(error) ? error.detail : null) ?? t('core.assignments.refused');
        setRefused((current) => ({ ...current, [row.id]: detail }));
      }
    } finally {
      setBusy(null);
    }
  };
  const assignments = records(api, SLOT_ASSIGNMENTS);

  /** What removing `row` changes, in words (R5). */
  const fallback = (row: Assignment): string => {
    if (!row.active) {
      return t('core.assignments.removeInactive');
    }
    if (!isPageSlot(row.slot)) {
      return t('core.assignments.removePart', { profile: audience(row) });
    }
    if (row.profile === null) {
      return t('core.assignments.removeGeneral');
    }
    const general = generalPage(rows, row.slot, row.area);
    return general === undefined
      ? t('core.assignments.removeProfileGenerated', { profile: row.profile })
      : t('core.assignments.removeProfile', { profile: row.profile, target: targetLabel(general) });
  };

  const actions = (row: Assignment): ReactNode => {
    const view = viewOf(row);
    return (
      <span className="flex flex-wrap justify-end gap-1">
        {view !== null && viewRoute !== undefined && navigation.has(viewRoute) ? (
          <RouteLink
            route={viewRoute}
            params={{ name: view }}
            className={buttonVariants({ variant: 'ghost', size: 'sm' })}
          >
            {t('core.assignments.open')}
          </RouteLink>
        ) : null}
        <Button
          variant="ghost"
          size="sm"
          disabled={busy !== null || schema.data === undefined}
          onClick={() => {
            setStale(false);
            setEditing({ row, slot: row.slot });
          }}
        >
          {t('core.assignments.change')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          disabled={busy !== null}
          onClick={() =>
            void write(row, () => assignments.update(row.id, { attributes: { active: !row.active } }, matching(row)))
          }
        >
          {t(row.active ? 'core.assignments.turnOff' : 'core.assignments.turnOn')}
        </Button>
        <Button variant="ghost" size="sm" disabled={busy !== null} onClick={() => setRemoving(row)}>
          {t('core.assignments.remove')}
        </Button>
      </span>
    );
  };

  const table = (items: readonly Assignment[], parts: boolean): ReactNode => (
    <Table>
      <thead>
        <TableRow>
          {parts ? <TableHeaderCell>{t('core.assignments.slot')}</TableHeaderCell> : null}
          <TableHeaderCell>{t('core.assignments.for')}</TableHeaderCell>
          <TableHeaderCell>{t('core.assignments.target')}</TableHeaderCell>
          <TableHeaderCell>
            <span className="sr-only">{t('core.field.actions')}</span>
          </TableHeaderCell>
        </TableRow>
      </thead>
      <tbody>
        {items.map((row) => {
          const from = row.name.startsWith('tenant.') ? undefined : provenance.data?.get(row.id);
          return (
            <TableRow key={row.id} data-testid={`assignment-${row.name}`} data-active={row.active}>
              {parts ? <TableCell>{slotLabel(row.slot)}</TableCell> : null}
              <TableCell>{audience(row)}</TableCell>
              <TableCell>
                <span className="flex flex-wrap items-center gap-2">
                  <span>{row.title === null ? targetLabel(row) : `${row.title} · ${targetLabel(row)}`}</span>
                  {row.area === 'setup' ? <Badge>{t('core.assignments.areaSetup')}</Badge> : null}
                  {row.active ? null : <Badge>{t('core.assignments.inactive')}</Badge>}
                  {from === undefined ? null : <ProvenanceLabel value={from} />}
                </span>
                {refused[row.id] === undefined ? null : (
                  <p role="alert" className="text-danger text-sm">
                    {refused[row.id]}
                  </p>
                )}
              </TableCell>
              <TableCell>{actions(row)}</TableCell>
            </TableRow>
          );
        })}
      </tbody>
    </Table>
  );

  const add = (slot: string, testId: string): ReactNode => (
    <Button
      variant="secondary"
      size="sm"
      testId={testId}
      disabled={busy !== null || schema.data === undefined}
      onClick={() => {
        setStale(false);
        setEditing({ row: null, slot });
      }}
    >
      <Icon name="plus" />
      {t('core.assignments.add')}
    </Button>
  );

  const pageGroup = (slot: string, title: string, testId: string): ReactNode => {
    const items = orderPages(rows.filter((row) => row.slot === slot));
    const members = items.some((row) => row.area === 'app' && row.active);
    return (
      <Section title={title} actions={add(slot, `${testId}-add`)} testId={testId}>
        {items.length === 0 ? null : table(items, false)}
        {generalPage(rows, slot) !== undefined ? null : (
          <p className="text-muted-fg text-sm" data-testid={`${testId}-generated`}>
            {t(
              isForm(slot)
                ? members
                  ? 'core.assignments.restGeneratedForm'
                  : 'core.assignments.allGeneratedForm'
                : members
                  ? 'core.assignments.restGenerated'
                  : 'core.assignments.allGenerated',
            )}
          </p>
        )}
      </Section>
    );
  };

  if (list.isPending) {
    return <Skeleton className="h-48 w-full" />;
  }
  if (list.isError) {
    return (
      <ErrorMessage
        detail={isApiError(list.error) ? list.error.detail : null}
        requestId={isApiError(list.error) ? list.error.requestId : null}
        onRetry={() => void list.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const slots = recordSlots(schema.data);
  const parts = orderParts(
    rows.filter((row) => !isPageSlot(row.slot)),
    slots,
  );
  const firstPart = slots.find((slot) => !isPageSlot(slot)) ?? '';
  return (
    <div data-testid="collection-pages" className="flex flex-col gap-6 pt-4">
      {collectionRoute !== undefined && navigation.has(collectionRoute) ? (
        <RouteLink
          route={collectionRoute}
          params={{ id }}
          className={`${buttonVariants({ variant: 'ghost', size: 'sm' })} self-start`}
          data-testid="assignments-back"
        >
          <Icon name="arrow-left" />
          {t('core.assignments.back')}
        </RouteLink>
      ) : null}
      {stale ? (
        <p role="status" className="text-sm" data-testid="assignments-stale">
          {t('core.assignments.stale')}
        </p>
      ) : null}
      {pageGroup(DETAIL_PAGE, t('core.assignments.slotDetailPage'), 'assignments-page')}
      {pageGroup(FORM_PAGE, t('core.assignments.slotFormPage'), 'assignments-form')}
      <Section
        title={t('core.assignments.parts')}
        actions={add(firstPart, 'assignments-parts-add')}
        testId="assignments-parts"
      >
        {parts.length === 0 ? (
          <p className="text-muted-fg text-sm">{t('core.assignments.noParts')}</p>
        ) : (
          table(parts, true)
        )}
      </Section>
      {editing === null || schema.data === undefined ? null : (
        <AssignmentForm
          collection={collection}
          schema={schema.data}
          rows={rows}
          row={editing.row}
          initialSlot={editing.slot}
          labelOf={targetLabel}
          onClose={() => setEditing(null)}
          onSaved={async () => {
            await refresh();
            setEditing(null);
          }}
          onStale={async () => {
            setEditing(null);
            await reloaded();
          }}
        />
      )}
      {removing === null ? null : (
        <PrivilegedConfirm
          open
          onOpenChange={(open) => {
            if (!open) {
              setRemoving(null);
            }
          }}
          title={t('core.assignments.removeTitle')}
          description={fallback(removing)}
          target={`${label} · ${slotLabel(removing.slot)} · ${audience(removing)}`}
          confirmLabel={t('core.assignments.remove')}
          onConfirm={(force) =>
            write(removing, () => assignments.delete(removing.id, { ...matching(removing), confirmDestructive: force }))
          }
        />
      )}
    </div>
  );
}
