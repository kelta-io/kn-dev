/**
 * The compiled component registry (spec p2/29 R7): a node reaches code only through this table.
 * `compiled.json` is generated from the descriptors with the placement `view`; the implementations
 * are ordinary imports. Metadata names a key and nothing else: no URL, no module, no dynamic import.
 */
import {
  Button,
  type ButtonProps,
  EmptyState,
  type EmptyStateProps,
  Grid,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Stack,
  type StackProps,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
} from '@kn/ui';
import { type ComponentType, lazy, type ReactNode, Suspense } from 'react';
import { ActionButton, type ActionButtonProps } from '../ActionButton.tsx';
import { ChoiceInput, type ChoiceInputProps } from '../ChoiceInput.tsx';
import { Chart, type ChartProps } from '../chart/Chart.tsx';
import type { RouteNames } from '../context.tsx';
import { DataTable, type DataTableProps } from '../data-table/DataTable.tsx';
import { DateRangeInput, type DateRangeInputProps } from '../date-range/DateRangeInput.tsx';
import { FavoriteToggle } from '../FavoriteToggle.tsx';
import { HtmlDocument, type HtmlDocumentProps } from '../html-document/HtmlDocument.tsx';
import { IntervalTree, type IntervalTreeProps } from '../interval-tree/IntervalTree.tsx';
import { MenuTree } from '../MenuTree.tsx';
import { ModuleRouteButton, type ModuleRouteButtonProps } from '../module-route-button/ModuleRouteButton.tsx';
import { PropertyList, type PropertyListProps } from '../property-list/PropertyList.tsx';
import { RecordControl, type RecordControlProps } from '../RecordControl.tsx';
import { RecordDetail } from '../RecordDetail.tsx';
import { RecordField, type RecordFieldProps } from '../RecordField.tsx';
import { type FieldControlOptions, RecordForm, type RecordFormControls } from '../RecordForm.tsx';
import { RecordHeader, type RecordHeaderProps } from '../RecordHeader.tsx';
import { RecordInput, type RecordInputProps } from '../RecordInput.tsx';
import { RecordList, type RecordListProps } from '../RecordList.tsx';
import { RecordSection, type RecordSectionProps } from '../RecordSection.tsx';
import { RelatedList, type RelatedListProps } from '../RelatedList.tsx';
import type { SectionChild } from '../section-content.ts';
import { Stat, type StatProps } from '../stat/Stat.tsx';
import { TextInput, type TextInputProps } from '../TextInput.tsx';
import type { TreeProps } from '../Tree.tsx';
import { UploadButton, type UploadButtonProps } from '../upload-button/UploadButton.tsx';
import type { ViewComponentContract } from './check.ts';
import compiled from './compiled.json' with { type: 'json' };
import type { ValueSchema } from './values.ts';

// `kn.tree` loads with the first view that places it: it stays out of the first page's graph.
const LazyTree = lazy(async () => ({ default: (await import('../Tree.tsx')).Tree }));

/** Where a table part may stand. Anything else in a table gets the cells it needs (`Fit`). */
export type TableRole = 'section' | 'row' | 'cell';
/** What a table part expects of its children. */
export type TableContext = 'table' | 'rows' | 'cells' | null;

export interface ViewComponentProps {
  /** The node's `view-node-<id>`; a table part carries it itself, since no wrapper fits a table. */
  readonly testId: string;
  /** The node's id. */
  readonly nodeId: string;
  /** Tenant, view and node id, for what a browser keeps per node. */
  readonly storageKey: string;
  /**
   * `<view>/<node>`: the node's key in a user preference (`ui.layout.collapsed`, kn-dev spec
   * ops/ui-portability R20). Given to the blocks that keep one (`kn.record-section`).
   */
  readonly prefKey?: string | undefined;
  /**
   * The children of the slots a block decides from, as data (R18): `kn.record-section`'s
   * `children` and `kn.record-detail`'s `rail`. Only those blocks get it.
   */
  readonly contents?: Readonly<Record<string, readonly SectionChild[]>> | undefined;
  /** Resolved and checked against the component's schema. */
  readonly props: Readonly<Record<string, unknown>>;
  /** The rendered children of each slot the node fills. */
  readonly slots: Readonly<Record<string, ReactNode>>;
  /** Handlers of the events the node wires. */
  readonly on: Readonly<Record<string, () => void>>;
  /** An action of this node is running: a second activation does nothing. */
  readonly pending: boolean;
  readonly form: RecordFormControls;
}

export interface ViewRegistryEntry extends ViewComponentContract {
  /** `setup`: the code ships in the setup bundle, and resolves only under a setup route (spec p2/41). */
  readonly bundle: 'setup' | null;
  readonly role?: TableRole;
  readonly children?: TableContext;
  /**
   * Props passed as written, bindings unresolved: the block reads them through the source port,
   * so a failure there stays inside the block (kn-dev spec p2/43 R26: a comparison that fails
   * hides only the delta).
   */
  readonly deferred?: readonly string[];
  readonly Component: ComponentType<ViewComponentProps>;
}

export type ViewRegistry = ReadonlyMap<string, ViewRegistryEntry>;

const as = <T,>(value: unknown): T => value as T;

const IMPLEMENTATIONS: Readonly<
  Record<
    string,
    Pick<ViewRegistryEntry, 'Component'> & Partial<Pick<ViewRegistryEntry, 'role' | 'children' | 'deferred'>>
  >
> = {
  'kn.page': { Component: ({ slots }) => <Page>{slots.children}</Page> },
  'kn.page-header': {
    Component: ({ props, slots }) => (
      <PageHeader
        title={as<string>(props.title)}
        {...(props.titleTestId === undefined ? {} : { titleTestId: as<string>(props.titleTestId) })}
        {...(slots.actions === undefined ? {} : { actions: slots.actions })}
        {...(slots.description === undefined ? {} : { description: slots.description })}
      />
    ),
  },
  'kn.section': {
    Component: ({ props, slots }) => (
      <Section
        {...(props.title === undefined ? {} : { title: as<string>(props.title) })}
        {...(slots.actions === undefined ? {} : { actions: slots.actions })}
      >
        {slots.children}
      </Section>
    ),
  },
  'kn.empty-state': {
    Component: ({ testId, props, slots }) => (
      <EmptyState
        testId={testId}
        title={as<string>(props.title)}
        {...(props.description === undefined ? {} : { description: as<string>(props.description) })}
        {...(props.icon === undefined ? {} : { icon: as<NonNullable<EmptyStateProps['icon']>>(props.icon) })}
        {...(slots.action === undefined ? {} : { action: slots.action })}
      />
    ),
  },
  'kn.grid': { Component: ({ slots }) => <Grid>{slots.children}</Grid> },
  'kn.stack': {
    Component: ({ props, slots }) => (
      <Stack
        {...(props.direction === undefined ? {} : { direction: as<StackProps['direction'] & string>(props.direction) })}
        {...(props.gap === undefined ? {} : { gap: as<NonNullable<StackProps['gap']>>(props.gap) })}
      >
        {slots.children}
      </Stack>
    ),
  },
  'kn.table': { children: 'table', Component: ({ slots }) => <Table>{slots.children}</Table> },
  'kn.table-head': {
    role: 'section',
    children: 'rows',
    Component: ({ testId, slots }) => <TableHead data-testid={testId}>{slots.children}</TableHead>,
  },
  'kn.table-body': {
    role: 'section',
    children: 'rows',
    Component: ({ testId, slots }) => <TableBody data-testid={testId}>{slots.children}</TableBody>,
  },
  'kn.table-row': {
    role: 'row',
    children: 'cells',
    Component: ({ testId, slots }) => <TableRow testId={testId}>{slots.children}</TableRow>,
  },
  'kn.table-cell': {
    role: 'cell',
    Component: ({ testId, slots }) => <TableCell data-testid={testId}>{slots.children}</TableCell>,
  },
  'kn.table-header-cell': {
    role: 'cell',
    Component: ({ testId, slots }) => <TableHeaderCell testId={testId}>{slots.children}</TableHeaderCell>,
  },
  'kn.button': {
    Component: ({ props, slots, on, pending }) => (
      <Button
        {...(props.variant === undefined ? {} : { variant: as<ButtonProps['variant']>(props.variant) })}
        {...(props.size === undefined ? {} : { size: as<ButtonProps['size']>(props.size) })}
        disabled={props.disabled === true || pending}
        {...(on.click === undefined ? {} : { onClick: on.click })}
      >
        {slots.children}
      </Button>
    ),
  },
  'kn.favorite-toggle': {
    Component: ({ props, on }) => (
      <FavoriteToggle
        route={as<string | undefined>(props.route)}
        params={as<Readonly<Record<string, string>> | undefined>(props.params)}
        onChange={on.change}
      />
    ),
  },
  'kn.menu-tree': { Component: ({ props, on }) => <MenuTree id={as<string>(props.id)} onSaved={on.saved} /> },
  'kn.record-list': { Component: ({ props }) => <RecordList {...as<RecordListProps>(props)} /> },
  'kn.record-detail': {
    Component: ({ props, slots, contents }) => (
      <RecordDetail
        collection={as<string>(props.collection)}
        id={as<string>(props.id)}
        routes={as<RouteNames | undefined>(props.routes)}
        actions={as<readonly string[] | undefined>(props.actions)}
        header={slots.header}
        body={slots.body}
        relatedGroups={slots.relatedGroups}
        tabs={slots.tabs}
        rail={slots.rail}
        railContents={contents?.rail}
      />
    ),
  },
  'kn.record-form': {
    Component: ({ props, slots, form }) => (
      <RecordForm
        collection={as<string>(props.collection)}
        id={as<string | undefined>(props.id)}
        routes={as<RouteNames | undefined>(props.routes)}
        fieldControls={as<FieldControlOptions | undefined>(props.fieldControls)}
        controls={form}
        sections={slots.sections}
      />
    ),
  },
  'kn.record-section': {
    Component: ({ props, slots, nodeId, prefKey, contents }) => (
      <RecordSection {...as<RecordSectionProps>(props)} name={nodeId} prefKey={prefKey} contents={contents?.children}>
        {slots.children}
      </RecordSection>
    ),
  },
  'kn.record-field': { Component: ({ props }) => <RecordField {...as<RecordFieldProps>(props)} /> },
  'kn.record-control': { Component: ({ props }) => <RecordControl {...as<RecordControlProps>(props)} /> },
  'kn.record-header': { Component: ({ props }) => <RecordHeader {...as<RecordHeaderProps>(props)} /> },
  'kn.related-list': { Component: ({ props }) => <RelatedList {...as<RelatedListProps>(props)} /> },
  'kn.action-button': { Component: ({ props }) => <ActionButton {...as<ActionButtonProps>(props)} /> },
  'kn.module-route-button': {
    Component: ({ props }) => <ModuleRouteButton {...as<ModuleRouteButtonProps>(props)} />,
  },
  // The generic parts of kn-dev spec p4/16 (G2, G6–G9): a source a prop names is read through `ViewSourceContext`.
  'kn.data-table': {
    Component: ({ props, testId }) => <DataTable {...as<DataTableProps>(props)} testId={`${testId}-table`} />,
  },
  'kn.interval-tree': {
    Component: ({ props, testId }) => <IntervalTree {...as<IntervalTreeProps>(props)} testId={`${testId}-tree`} />,
  },
  'kn.upload-button': {
    Component: ({ props, testId }) => <UploadButton {...as<UploadButtonProps>(props)} testId={`${testId}-upload`} />,
  },
  'kn.html-document': {
    Component: ({ props, testId }) => <HtmlDocument {...as<HtmlDocumentProps>(props)} testId={`${testId}-document`} />,
  },
  'kn.property-list': {
    Component: ({ props, testId }) => <PropertyList {...as<PropertyListProps>(props)} testId={`${testId}-list`} />,
  },
  // The view inputs (kn-dev spec p6/06 C17) read and write their entry through `ViewStateContext`.
  'kn.text-input': {
    Component: ({ props, testId }) => <TextInput {...as<TextInputProps>(props)} testId={`${testId}-field`} />,
  },
  'kn.choice-input': {
    Component: ({ props, testId }) => <ChoiceInput {...as<ChoiceInputProps>(props)} testId={`${testId}-field`} />,
  },
  'kn.record-input': {
    Component: ({ props, testId }) => <RecordInput {...as<RecordInputProps>(props)} testId={`${testId}-field`} />,
  },
  // Charts, KPI tiles and date ranges (kn-dev spec p2/43): the test ids are the spec's, under the node's.
  'kn.chart': {
    Component: ({ props, on }) => (
      <Chart {...as<ChartProps>(props)} {...(on.select === undefined ? {} : { onSelect: on.select })} />
    ),
  },
  'kn.stat': { Component: ({ props }) => <Stat {...as<StatProps>(props)} />, deferred: ['compare'] },
  'kn.date-range-input': { Component: ({ props }) => <DateRangeInput {...as<DateRangeInputProps>(props)} /> },
  'kn.tree': {
    Component: ({ props, testId }) => (
      <Suspense fallback={<Skeleton className="h-8 w-full" data-testid={`${testId}-tree-loading`} />}>
        <LazyTree {...as<TreeProps>(props)} testId={`${testId}-tree`} />
      </Suspense>
    ),
  },
};

interface CompiledEntry {
  readonly key: string;
  readonly version: string;
  readonly bundle: 'setup' | null;
  readonly surface: 'runtime' | 'authoring' | null;
  readonly renderers: readonly string[] | null;
  /** The state initializer (kn-dev spec p2/43 R31); absent for most. */
  readonly stateInit?: string | undefined;
  readonly props: ValueSchema;
  readonly slots: readonly { readonly name: string; readonly multiple: boolean }[];
  readonly events: readonly string[];
}

const COMPILED = compiled as unknown as readonly CompiledEntry[];

/** The compiled keys. A test holds each one to an implementation. */
export const VIEW_COMPONENT_KEYS: readonly string[] = COMPILED.map((entry) => entry.key);

/** The table of this build, plus entries a host compiles in (the setup bundle's blocks). */
export function createViewRegistry(extra: readonly ViewRegistryEntry[] = []): ViewRegistry {
  const entries: ViewRegistryEntry[] = [];
  for (const entry of COMPILED) {
    const implementation = IMPLEMENTATIONS[entry.key];
    if (implementation !== undefined) {
      entries.push({ ...entry, ...implementation });
    }
  }
  return new Map([...entries, ...extra].map((entry) => [entry.key, entry]));
}
