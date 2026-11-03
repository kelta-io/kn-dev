// The component detail (`core.component-detail`; kn-dev spec p2/09 → The catalog page): one
// `components` record as a reference, read from `GET /api/components/{id}`: its summary and import
// line, props (nested props as dotted paths), events, slots, test ids, accessibility, and the
// config items that use it (spec p2/08's dependants). The page holds no descriptor itself (C7):
// everything comes from the API.
import { RouteLink, useBlocks } from '@kn/blocks';
import { classifyError, isApiError, type JsonApiResource } from '@kn/sdk';
import { useApi, useRecord } from '@kn/sdk/react';
import { type PageProps, useMessages, useNavigation, useRouteTable } from '@kn/shell-api';
import {
  ErrorMessage,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { SETUP_MESSAGES } from '../messages.ts';
import { Misconfigured, text } from '../parts.tsx';

/** The resource browser's records route: where a dependant's type is listed. */
const RECORDS_ROUTE = 'core.resources.records';

type Json = Readonly<Record<string, unknown>>;

const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const list = (value: unknown): Json[] => (Array.isArray(value) ? value.filter(isObject) : []);
const str = (value: unknown): string => (typeof value === 'string' ? value : '');

/** One row of the props table. */
export interface PropRow {
  /** The prop's path: `routes.list` for a nested prop, `filters[].field` inside an array's items. */
  readonly path: string;
  readonly type: string;
  readonly required: boolean;
  readonly defaultValue: string;
  readonly bindable: boolean;
  readonly description: string;
}

/** A prop's type as the table shows it: `string`, `string[]`, the `enum` values, `object`. */
export function typeLabel(schema: Json): string {
  if (Array.isArray(schema.enum)) {
    return schema.enum.map((value) => JSON.stringify(value)).join(' | ');
  }
  if ('const' in schema) {
    return JSON.stringify(schema.const);
  }
  if (Array.isArray(schema.anyOf)) {
    return list(schema.anyOf).map(typeLabel).join(' | ');
  }
  const types = Array.isArray(schema.type)
    ? schema.type.map(String)
    : typeof schema.type === 'string'
      ? [schema.type]
      : [];
  if (types.length === 0) {
    return 'any';
  }
  return types
    .map((type) => (type === 'array' ? `${isObject(schema.items) ? typeLabel(schema.items) : 'any'}[]` : type))
    .join(' | ');
}

/** Every prop of `schema`, depth first, nested props after their parent. */
export function propRows(schema: Json, prefix = ''): PropRow[] {
  const required = new Set(Array.isArray(schema.required) ? schema.required.map(String) : []);
  const properties = isObject(schema.properties) ? schema.properties : {};
  return Object.entries(properties).flatMap(([name, value]) => {
    const prop = isObject(value) ? value : {};
    const path = `${prefix}${name}`;
    const row: PropRow = {
      path,
      type: typeLabel(prop),
      required: required.has(name),
      defaultValue: 'default' in prop ? JSON.stringify(prop.default) : '',
      bindable: prop['x-kn-bindable'] === true,
      description: str(prop.description) || str(prop.title),
    };
    const items = isObject(prop.items) ? prop.items : null;
    return [row, ...propRows(prop, `${path}.`), ...(items === null ? [] : propRows(items, `${path}[].`))];
  });
}

function None(): ReactNode {
  const t = useT();
  return <p className="text-muted-fg text-sm">{t('core.components.none')}</p>;
}

function Summary({ attributes }: { readonly attributes: Json }): ReactNode {
  const t = useT();
  const placements = Array.isArray(attributes.placements) ? attributes.placements.map(String) : [];
  const codeExport = isObject(attributes.codeExport) ? attributes.codeExport : null;
  const description = str(attributes.description);
  const rows: [string, ReactNode][] = [
    [t('core.components.key'), <span className="font-mono">{str(attributes.key)}</span>],
    [t('core.components.version'), str(attributes.version)],
    [t('core.components.category'), str(attributes.category)],
    [
      t('core.components.placements'),
      placements.length === 0
        ? t('core.components.codeOnly')
        : placements
            .map((p) => t(p === 'route' ? 'core.components.placement.route' : 'core.components.placement.recordAction'))
            .join(', '),
    ],
  ];
  if (description !== '') {
    rows.push([t('core.components.description'), description]);
  }
  if (codeExport !== null) {
    rows.push([
      t('core.components.import'),
      <code className="font-mono text-sm">{`import { ${str(codeExport.name)} } from '${str(codeExport.module)}'`}</code>,
    ]);
  }
  return (
    <Section title={t('core.components.summary')} testId="component-summary">
      <dl className="grid max-w-3xl grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
        {rows.map(([label, value]) => (
          <div key={label} className="contents">
            <dt className="text-muted-fg">{label}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
    </Section>
  );
}

function Props({ schema }: { readonly schema: Json }): ReactNode {
  const t = useT();
  const rows = propRows(schema);
  return (
    <Section title={t('core.components.props')} testId="component-props">
      {rows.length === 0 ? (
        <None />
      ) : (
        <Table aria-label={t('core.components.props')}>
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('core.components.name')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.type')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.required')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.default')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.bindable')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.description')}</TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {rows.map((row) => (
              <TableRow key={row.path} testId={`prop-${row.path}`}>
                <TableCell className="font-mono">{row.path}</TableCell>
                <TableCell className="font-mono">{row.type}</TableCell>
                <TableCell>{t(row.required ? 'core.components.yes' : 'core.components.no')}</TableCell>
                <TableCell className="font-mono">{row.defaultValue}</TableCell>
                <TableCell>{t(row.bindable ? 'core.components.yes' : 'core.components.no')}</TableCell>
                <TableCell>{row.description}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </Section>
  );
}

/** `click` → `onClick`. */
export const callbackProp = (event: string): string => `on${event.charAt(0).toUpperCase()}${event.slice(1)}`;

function Events({ events }: { readonly events: Json[] }): ReactNode {
  const t = useT();
  return (
    <Section title={t('core.components.events')} testId="component-events">
      {events.length === 0 ? (
        <None />
      ) : (
        <Table aria-label={t('core.components.events')}>
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('core.components.name')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.callback')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.payload')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.description')}</TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {events.map((event) => (
              <TableRow key={str(event.name)} testId={`event-${str(event.name)}`}>
                <TableCell className="font-mono">{str(event.name)}</TableCell>
                <TableCell className="font-mono">{callbackProp(str(event.name))}</TableCell>
                <TableCell className="font-mono">
                  {isObject(event.payloadSchema) ? typeLabel(event.payloadSchema) : t('core.components.none')}
                </TableCell>
                <TableCell>{str(event.description)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </Section>
  );
}

function Slots({ slots }: { readonly slots: Json[] }): ReactNode {
  const t = useT();
  return (
    <Section title={t('core.components.slots')} testId="component-slots">
      {slots.length === 0 ? (
        <None />
      ) : (
        <Table aria-label={t('core.components.slots')}>
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('core.components.name')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.multiple')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.description')}</TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {slots.map((slot) => (
              <TableRow key={str(slot.name)} testId={`slot-${str(slot.name)}`}>
                <TableCell className="font-mono">{str(slot.name)}</TableCell>
                <TableCell>{t(slot.multiple === true ? 'core.components.yes' : 'core.components.no')}</TableCell>
                <TableCell>{str(slot.description)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </Section>
  );
}

function TestIds({ testIds }: { readonly testIds: Json }): ReactNode {
  const t = useT();
  const root = text(testIds.root);
  const parts = list(testIds.parts);
  return (
    <Section title={t('core.components.testIds')} testId="component-test-ids">
      <Table aria-label={t('core.components.testIds')}>
        <TableHead>
          <TableRow>
            <TableHeaderCell scope="col">{t('core.components.testId')}</TableHeaderCell>
            <TableHeaderCell scope="col">{t('core.components.description')}</TableHeaderCell>
          </TableRow>
        </TableHead>
        <TableBody>
          <TableRow>
            <TableCell className="font-mono">{root ?? t('core.components.none')}</TableCell>
            <TableCell>{t('core.components.root')}</TableCell>
          </TableRow>
          {parts.map((part) => (
            <TableRow key={str(part.id)}>
              <TableCell className="font-mono">{str(part.id)}</TableCell>
              <TableCell>{str(part.description)}</TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
    </Section>
  );
}

function Accessibility({ a11y }: { readonly a11y: Json }): ReactNode {
  const t = useT();
  const keyboard = list(a11y.keyboard);
  const notes = str(a11y.notes);
  return (
    <Section title={t('core.components.a11y')} testId="component-a11y">
      <dl className="grid max-w-3xl grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
        <dt className="text-muted-fg">{t('core.components.pattern')}</dt>
        <dd className="font-mono">{str(a11y.pattern)}</dd>
        {notes === '' ? null : (
          <>
            <dt className="text-muted-fg">{t('core.components.notes')}</dt>
            <dd>{notes}</dd>
          </>
        )}
      </dl>
      {keyboard.length === 0 ? (
        <None />
      ) : (
        <Table aria-label={t('core.components.keyboard')}>
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('core.components.keys')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.components.action')}</TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {keyboard.map((entry) => (
              <TableRow key={str(entry.keys)}>
                <TableCell className="font-mono">{str(entry.keys)}</TableCell>
                <TableCell>{str(entry.action)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </Section>
  );
}

/** Spec p2/08's dependants of `components/<key>`: the config items that refer to it. */
function useDependants(key: string) {
  const client = useApi();
  return useQuery({
    queryKey: ['kn', client.slug, 'config-items', 'components', key, 'dependants'],
    queryFn: async ({ signal }) => {
      const response = await client.get<{ data: JsonApiResource[] }>(
        `/api/admin/config/types/components/items/${encodeURIComponent(key)}/dependants`,
        { query: [['maxDepth', '1']], signal },
      );
      return response.data.data;
    },
    retry: false,
  });
}

function UsedBy({ componentKey }: { readonly componentKey: string }): ReactNode {
  const t = useT();
  const navigation = useNavigation();
  const dependants = useDependants(componentKey);
  let body: ReactNode;
  if (dependants.isPending) {
    body = <Skeleton className="h-16 w-full" />;
  } else if (dependants.isError) {
    body = (
      <ErrorMessage
        detail={isApiError(dependants.error) ? dependants.error.detail : null}
        requestId={isApiError(dependants.error) ? dependants.error.requestId : null}
        onRetry={() => void dependants.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (dependants.data.length === 0) {
    body = <p className="text-muted-fg text-sm">{t('core.components.unused')}</p>;
  } else {
    body = (
      <ul className="flex flex-col gap-1 text-sm">
        {dependants.data.map((item, index) => {
          const type = str(item.attributes.configType);
          const key = str(item.attributes.key);
          const label = `${type} ${key}`;
          return (
            <li key={item.id} data-testid={`used-by-${index}`}>
              {navigation.has(RECORDS_ROUTE) ? (
                <RouteLink route={RECORDS_ROUTE} params={{ collection: type }} className="text-primary underline">
                  <span className="text-muted-fg">{type}</span> <span className="font-mono">{key}</span>
                </RouteLink>
              ) : (
                <span className="font-mono">{label}</span>
              )}
            </li>
          );
        })}
      </ul>
    );
  }
  return (
    <Section title={t('core.components.usedBy')} testId="component-used-by">
      {body}
    </Section>
  );
}

export function ComponentDetail(props: PageProps): ReactNode {
  const t = useT();
  useMessages(SETUP_MESSAGES);
  const route = useRouteTable().current?.name ?? '';
  const { fallbacks } = useBlocks();
  const id = text(props.id);
  const component = useRecord('components', id ?? '', { enabled: id !== null });

  if (id === null) {
    return <Misconfigured route={route} />;
  }
  if (component.isPending) {
    return (
      <Page testId="component-detail-page" aria-busy="true">
        <Skeleton className="h-8 w-64" />
        <Skeleton className="h-48 w-full" />
      </Page>
    );
  }
  if (component.isError) {
    const kind = classifyError(component.error);
    if (kind === 'not-found') {
      return <fallbacks.NotFound what="record" />;
    }
    if (kind === 'forbidden') {
      return <fallbacks.Forbidden />;
    }
    return (
      <Page testId="component-detail-page">
        <ErrorMessage
          detail={isApiError(component.error) ? component.error.detail : null}
          requestId={isApiError(component.error) ? component.error.requestId : null}
          onRetry={() => void component.refetch()}
          retryLabel={t('ui.error.retry')}
        />
      </Page>
    );
  }

  const a: Json = { ...component.data.record.attributes };
  const key = str(a.key);
  return (
    <Page testId="component-detail-page">
      <PageHeader title={str(a.displayName) || key} titleTestId="component-title" />
      <Summary attributes={a} />
      <Props schema={isObject(a.propsSchema) ? a.propsSchema : {}} />
      <Events events={list(a.events)} />
      <Slots slots={list(a.slots)} />
      <TestIds testIds={isObject(a.testIds) ? a.testIds : {}} />
      <Accessibility a11y={isObject(a.a11y) ? a.a11y : {}} />
      <UsedBy componentKey={key} />
    </Page>
  );
}
