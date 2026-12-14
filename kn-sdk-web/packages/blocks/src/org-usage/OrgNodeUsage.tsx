/**
 * `kn.org-node-usage`, the web renderer (kn-dev spec p9/13 R10–R12): an org node's usage against
 * its caps, or each child's, from the core's model (`render-models/kn.org-node-usage.v1`). Every
 * number, text and health level is the core's (`org_node_usage::health`): this draws them and
 * maps a level to a tone and its message, nothing more. Paging is `page {number}`; Retry `$retry`.
 */
import type { RenderModelOrgNodeUsage, RenderModelOrgNodeUsageCell, RenderModelOrgNodeUsageEntry } from '@kn/protocol';
import { Badge, Button, ErrorMessage, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Level = RenderModelOrgNodeUsageEntry['health'];
type Ready = Extract<RenderModelOrgNodeUsage, { status: 'ready' }>;
type Children = Extract<Ready, { mode: 'children' }>;

/** Each level's tone: the text carries the meaning, the tone only repeats it. */
const TONE: Readonly<Record<Level, 'success' | 'warning' | 'danger' | 'neutral'>> = {
  ok: 'success',
  near: 'warning',
  full: 'danger',
  suspended: 'neutral',
  offboarding: 'warning',
};

function HealthBadge({ entry }: { readonly entry: RenderModelOrgNodeUsageEntry }): ReactNode {
  const t = useT();
  return (
    <span data-testid="kn-org-usage-badge" data-health={entry.health} data-meter={entry.healthMeter ?? undefined}>
      <Badge tone={TONE[entry.health]} label={t(`blocks.orgUsage.health.${entry.health}`)} />
    </span>
  );
}

function Meter({ cell }: { readonly cell: RenderModelOrgNodeUsageCell }): ReactNode {
  const t = useT();
  return (
    <div data-testid="kn-org-usage-meter" data-meter={cell.meter} className="flex flex-col gap-0.5">
      <dt className="text-muted-fg text-xs">{cell.label}</dt>
      <dd className="m-0 flex flex-wrap items-baseline gap-1 text-sm">
        <span data-numeric className="font-medium">
          {cell.usedText}
        </span>
        {cell.limitText === null ? null : <span>{cell.limitText}</span>}
        {cell.limitSource === null ? null : (
          <span className="text-muted-fg text-xs">{t(`blocks.orgUsage.limitSource.${cell.limitSource}`)}</span>
        )}
        {cell.periodText === null ? null : <span className="text-muted-fg text-xs">{cell.periodText}</span>}
        <span className="text-muted-fg text-xs">{t('blocks.orgUsage.direct', { count: cell.directText })}</span>
      </dd>
    </div>
  );
}

function CellText({ cell }: { readonly cell: RenderModelOrgNodeUsageCell | null }): ReactNode {
  if (cell === null) {
    return null;
  }
  return (
    <span data-testid="kn-org-usage-meter" data-meter={cell.meter} data-numeric>
      {cell.usedText}
      {cell.limitText === null ? null : ` ${cell.limitText}`}
    </span>
  );
}

function ChildrenTable({
  model,
  dispatch,
}: {
  readonly model: Children;
  readonly dispatch: ViewComponentProps['dispatch'];
}): ReactNode {
  const t = useT();
  return (
    <div className="flex flex-col gap-2">
      {model.emptyText === null ? (
        <table aria-label={model.label} className="w-full border-collapse text-sm">
          <thead>
            <tr className="border-accent border-b text-start text-muted-fg text-xs">
              <th className="p-2 text-start font-medium">{t('blocks.orgUsage.name')}</th>
              <th className="p-2 text-start font-medium">{t('blocks.orgUsage.type')}</th>
              <th className="p-2 text-start font-medium">{t('blocks.orgUsage.status')}</th>
              <th className="p-2 text-start font-medium">{t('blocks.orgUsage.healthColumn')}</th>
              {model.columns.map((column) => (
                <th key={column.meter} className="p-2 text-end font-medium">
                  {column.label}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {model.rows.map((row) => (
              <tr key={row.id} data-testid="kn-org-usage-row" data-id={row.id} className="border-accent border-b">
                <td className="p-2">
                  {row.open === null ? (
                    (row.name ?? row.id)
                  ) : (
                    <RouteLink route={row.open.route} params={row.open.params}>
                      {row.name ?? row.id}
                    </RouteLink>
                  )}
                </td>
                <td className="p-2">{row.nodeType ?? ''}</td>
                <td className="p-2">{row.status ?? ''}</td>
                <td className="p-2">
                  <HealthBadge entry={row} />
                </td>
                {model.unavailable === null
                  ? row.meters.map((cell, index) => (
                      <td key={model.columns[index]?.meter ?? index} className="p-2 text-end">
                        <CellText cell={cell} />
                      </td>
                    ))
                  : null}
              </tr>
            ))}
          </tbody>
        </table>
      ) : (
        <p data-testid="kn-org-usage-empty" className="m-0 text-muted-fg text-sm">
          {model.emptyText}
        </p>
      )}
      {model.page.totalPages > 1 ? (
        <div className="flex items-center gap-2">
          <Button
            testId="kn-org-usage-previous"
            variant="secondary"
            size="sm"
            disabled={!model.page.previous}
            onClick={() => dispatch('page', { number: model.page.number - 1 })}
          >
            {t('blocks.orgUsage.previous')}
          </Button>
          <span className="text-muted-fg text-xs">
            {t('blocks.orgUsage.page', { number: model.page.number, count: model.page.totalPages })}
          </span>
          <Button
            testId="kn-org-usage-next"
            variant="secondary"
            size="sm"
            disabled={!model.page.next}
            onClick={() => dispatch('page', { number: model.page.number + 1 })}
          >
            {t('blocks.orgUsage.next')}
          </Button>
        </div>
      ) : null}
    </div>
  );
}

/** `kn.org-node-usage` in a view. */
export function OrgNodeUsageNode({ model, dispatch }: ViewComponentProps<RenderModelOrgNodeUsage>): ReactNode {
  if (model === undefined || model.status === 'loading') {
    return <Skeleton testId="kn-org-usage-loading" className="h-16 w-full" />;
  }
  if (model.status === 'error') {
    return (
      <ErrorMessage
        testId="kn-org-usage-error"
        title={model.errorText}
        onRetry={() => dispatch('$retry')}
        retryLabel={model.retryLabel}
      />
    );
  }
  const unavailable =
    model.unavailable === null ? null : (
      <p data-testid="kn-org-usage-unavailable" className="m-0 text-muted-fg text-sm">
        {model.unavailable}
      </p>
    );
  if (model.mode === 'children') {
    return (
      <section data-testid="kn-org-usage" aria-label={model.label} className="flex flex-col gap-2">
        {unavailable}
        <ChildrenTable model={model} dispatch={dispatch} />
      </section>
    );
  }
  const node = model.node;
  if (node === null) {
    return null;
  }
  if (model.compact) {
    return (
      <span data-testid="kn-org-usage">
        <HealthBadge entry={node} />
      </span>
    );
  }
  return (
    <section data-testid="kn-org-usage" aria-label={model.label} className="flex flex-col gap-3">
      <div className="flex items-center gap-2">
        <h3 className="m-0 font-semibold text-sm">{model.label}</h3>
        <HealthBadge entry={node} />
      </div>
      {unavailable ?? (
        <dl className="m-0 grid grid-cols-[repeat(auto-fill,minmax(10rem,1fr))] gap-3">
          {node.meters.map((cell, index) =>
            cell === null ? null : <Meter key={model.columns[index]?.meter ?? index} cell={cell} />,
          )}
        </dl>
      )}
    </section>
  );
}
