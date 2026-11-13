// `kn.component-spec` (spec p2/41, was the component detail page; kn-dev spec p2/09 → The catalog
// page): one section of a `components` record as a reference, read from `GET /api/components/{id}`
// (the record `kn.record-detail` reads, from the same query cache): its summary and import line,
// props (nested props as dotted paths), events, slots, test ids or accessibility. The block holds no
// descriptor itself (C7): everything comes from the API. `kn.dependants-list` shows what uses it.
// The summary's `component-source` (kn-dev spec p4/08 C16) says where the component comes from: the
// row's config-items provenance (spec p2/08) `module:<id>` names a module, whose install gives the
// version; any other provenance is Kelta's own.
import { useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { classifyError, isApiError } from '@kn/sdk';
import { useApi, useRecord } from '@kn/sdk/react';
import {
  ErrorMessage,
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
import { COMPONENTS, TENANT_MODULES } from '../../../api.ts';
import { text } from '../props.ts';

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

/** Where a component comes from: a module and its installed version, or Kelta (`null` while unknown). */
export type ComponentSource =
  | { readonly kind: 'core' }
  | { readonly kind: 'module'; readonly module: string; readonly version: string };

/** The module a config item's provenance names (`module:<id>`), or null for any other provenance. */
export function moduleOfProvenance(provenance: unknown): string | null {
  return typeof provenance === 'string' && provenance.startsWith('module:') ? provenance.slice('module:'.length) : null;
}

function useComponentSource(key: string): ComponentSource | null {
  const client = useApi();
  const item = useQuery({
    queryKey: ['kn', client.slug, 'config-items', COMPONENTS, key],
    enabled: key !== '',
    queryFn: async ({ signal }) => {
      const response = await client.get<{ data: { attributes?: Json }[] }>(
        `/api/admin/config/types/${COMPONENTS}/items`,
        { query: [['filter[key]', key]], signal },
      );
      return response.data.data[0]?.attributes?.provenance ?? null;
    },
    retry: false,
  });
  const module = item.isSuccess ? moduleOfProvenance(item.data) : null;
  const install = useQuery({
    queryKey: ['kn', client.slug, TENANT_MODULES, 'by-module', module],
    enabled: module !== null,
    queryFn: async ({ signal }) => {
      const response = await client.get<{ data: { attributes?: Json }[] }>(`/api/${TENANT_MODULES}`, {
        query: [['filter[moduleId]', module ?? '']],
        signal,
      });
      return str(response.data.data[0]?.attributes?.version);
    },
    retry: false,
  });
  if (!item.isSuccess) {
    return null;
  }
  if (module === null) {
    return { kind: 'core' };
  }
  return install.isPending ? null : { kind: 'module', module, version: install.data ?? '' };
}

function Source({ componentKey }: { readonly componentKey: string }): ReactNode {
  const t = useT();
  const source = useComponentSource(componentKey);
  if (source === null) {
    return null;
  }
  return (
    <p data-testid="component-source" className="text-muted-fg text-sm">
      {source.kind === 'core'
        ? t('core.components.sourceCore')
        : t('core.components.source', { module: source.module, version: source.version }).trim()}
    </p>
  );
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
      <Source componentKey={str(attributes.key)} />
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

export const SECTIONS = ['summary', 'props', 'events', 'slots', 'testIds', 'a11y'] as const;
export type SpecSection = (typeof SECTIONS)[number];

function sectionOf(value: unknown): SpecSection {
  return (SECTIONS as readonly unknown[]).includes(value) ? (value as SpecSection) : 'summary';
}

/** One section of a component's descriptor, `section`, from its `components` record `id`. */
export function ComponentSpec({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const { fallbacks } = useBlocks();
  const id = text(props.id);
  const section = sectionOf(props.section);
  const component = useRecord(COMPONENTS, id ?? '', { enabled: id !== null });
  if (id === null) {
    return null;
  }
  if (component.isPending) {
    return <Skeleton className="h-24 w-full" />;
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
      <ErrorMessage
        detail={isApiError(component.error) ? component.error.detail : null}
        requestId={isApiError(component.error) ? component.error.requestId : null}
        onRetry={() => void component.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const a: Json = { ...component.data.record.attributes };
  switch (section) {
    case 'summary':
      return <Summary attributes={a} />;
    case 'props':
      return <Props schema={isObject(a.propsSchema) ? a.propsSchema : {}} />;
    case 'events':
      return <Events events={list(a.events)} />;
    case 'slots':
      return <Slots slots={list(a.slots)} />;
    case 'testIds':
      return <TestIds testIds={isObject(a.testIds) ? a.testIds : {}} />;
    case 'a11y':
      return <Accessibility a11y={isObject(a.a11y) ? a.a11y : {}} />;
  }
}
