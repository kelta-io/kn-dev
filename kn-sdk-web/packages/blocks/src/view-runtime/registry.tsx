/**
 * The compiled component registry (spec p2/29 R7): a node reaches code only through this table.
 * `compiled.json` is generated from the descriptors with the placement `view`; the implementations
 * are ordinary imports. Metadata names a key and nothing else: no URL, no module, no dynamic import.
 */
import {
  Badge,
  type BadgeProps,
  Button,
  type ButtonProps,
  EmptyState,
  type EmptyStateProps,
  Grid,
  Icon,
  type IconProps,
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
import { ActionButtonNode } from '../ActionButton.tsx';
import { ChoiceInputNode } from '../ChoiceInput.tsx';
import { ChartNode } from '../chart/Chart.tsx';
import { DashboardNode, DashboardTileNode } from '../dashboard/Dashboard.tsx';
import { DataTableNode } from '../data-table/DataTable.tsx';
import { DateRangeInputNode } from '../date-range/DateRangeInput.tsx';
import { DefinedValuesNode } from '../defined/DefinedValues.tsx';
import { DrawerNode } from '../drawer/Drawer.tsx';
import { FavoriteToggleNode } from '../FavoriteToggle.tsx';
import { HtmlDocumentNode } from '../html-document/HtmlDocument.tsx';
import { ImageNode } from '../image/Image.tsx';
import { InboxNode } from '../inbox/Inbox.tsx';
import { IntervalTreeNode } from '../interval-tree/IntervalTree.tsx';
import { AccordionItemNode, AccordionNode } from '../layout/Accordion.tsx';
import { AlertNode } from '../layout/Alert.tsx';
import { CardNode } from '../layout/Card.tsx';
import { TabNode, TabsNode } from '../layout/Tabs.tsx';
import { MediaReview } from '../MediaReviewBlock.tsx';
import { ModuleRouteButtonNode } from '../module-route-button/ModuleRouteButton.tsx';
import { OrgNodeUsageNode } from '../org-usage/OrgNodeUsage.tsx';
import { ProgressNode } from '../progress/Progress.tsx';
import { PropertyListNode } from '../property-list/PropertyList.tsx';
import { RecordControlNode } from '../RecordControl.tsx';
import { RecordDetailNode } from '../RecordDetail.tsx';
import { RecordFieldNode } from '../RecordField.tsx';
import { RecordFormNode } from '../RecordForm.tsx';
import { RecordHeaderNode } from '../RecordHeader.tsx';
import { RecordInputNode } from '../RecordInput.tsx';
import { RecordListNode } from '../RecordList.tsx';
import { RecordSectionNode } from '../RecordSection.tsx';
import { RelatedListNode } from '../RelatedList.tsx';
import { RecordComposerNode } from '../record-composer/RecordComposer.tsx';
import { FavoritesNode, RecentItemsNode } from '../record-links/RecordLinks.tsx';
import { RecordPagerNode } from '../record-pager/RecordPager.tsx';
import { RelatedRecordNode } from '../related-record/RelatedRecord.tsx';
import { ReportBuilderBlock } from '../report-builder/ReportBuilderBlock.tsx';
import {
  ReportScheduleBlock,
  ReportScheduleListBlock,
  ReportScheduleRunsBlock,
} from '../report-schedule/ReportScheduleBlocks.tsx';
import { ScanInputNode } from '../scan/ScanInput.tsx';
import { SliderInputNode } from '../slider/SliderInput.tsx';
import { SplitViewNode } from '../split-view/SplitView.tsx';
import { StagePathNode } from '../stage-path/StagePath.tsx';
import { StatNode } from '../stat/Stat.tsx';
import { TextInputNode } from '../TextInput.tsx';
import { TagInputNode } from '../tags/TagInput.tsx';
import { TextNode } from '../text/Text.tsx';
import { TimelineNode } from '../timeline/Timeline.tsx';
import { ToggleInputNode } from '../toggle/ToggleInput.tsx';
import { UploadButtonNode } from '../upload-button/UploadButton.tsx';
import { WizardNode, WizardStepNode } from '../wizard/Wizard.tsx';
import compiled from './compiled.json' with { type: 'json' };
import type { ValueSchema } from './values.ts';

// The setup menu editor also loads only when its view is opened.
const LazyMenuTree = lazy(async () => ({ default: (await import('../MenuTree.tsx')).MenuTreeNode }));
// `kn.tree` loads with the first view that places it: it stays out of the first page's graph.
const LazyTree = lazy(async () => ({ default: (await import('../Tree.tsx')).TreeNode }));
// `kn.signature-input` is a lazy chunk too (kn-dev spec p2/45 R45).
const LazySignatureInput = lazy(async () => ({
  default: (await import('../signature/SignatureInput.tsx')).SignatureInputNode,
}));
// `kn.map` too (kn-dev spec p2/45 R45).
const LazyMap = lazy(async () => ({ default: (await import('../map/Map.tsx')).MapNode }));
// A report's page and its pivot too (kn-dev spec p11/02 R39): most pages show neither.
const LazyPivot = lazy(async () => ({ default: (await import('../report/Pivot.tsx')).PivotNode }));
const LazyReportAsk = lazy(async () => ({ default: (await import('../report/ReportAsk.tsx')).ReportAskNode }));
const LazyReportPage = lazy(async () => ({ default: (await import('../report/ReportPage.tsx')).ReportPageNode }));
// A report on another page, on a record and on Home (kn-dev spec p11/07): each opens its session by itself.
const LazyReport = lazy(async () => ({ default: (await import('../report/Report.tsx')).ReportNode }));
const LazyRecordReports = lazy(async () => ({
  default: (await import('../report/RecordReports.tsx')).RecordReportsNode,
}));
const LazyHomeReports = lazy(async () => ({ default: (await import('../report/HomeReports.tsx')).HomeReportsNode }));

/** A component's contract: the compiled table's shape (`compiled.json`). */
export interface ViewComponentContract {
  readonly key: string;
  readonly version: string;
  readonly props: ValueSchema;
  readonly slots: readonly {
    readonly name: string;
    readonly multiple: boolean;
    /** The keys a node in the slot may have (kn-dev spec p2/44 R3); absent takes any. */
    readonly accepts?: readonly string[] | undefined;
  }[];
  readonly events: readonly string[];
  /** Where it runs (kn-dev spec ops/ui-portability R1); absent reads as `runtime` (R4a). */
  readonly surface?: 'runtime' | 'authoring' | null;
  /** The renderers that draw it (R2); absent reads as web only (R4a). */
  readonly renderers?: readonly string[] | null;
  /** Its state initializer (kn-dev spec p2/43 R31); absent is none. */
  readonly stateInit?: string | null | undefined;
}

/** Where a table part may stand. Anything else in a table gets the cells it needs (`Fit`). */
export type TableRole = 'section' | 'row' | 'cell';
/** What a table part expects of its children. */
export type TableContext = 'table' | 'rows' | 'cells' | null;

/**
 * What a block gets from the shared core's render tree (kn-dev spec p2/46 R24–R30): everything
 * it shows is decided there. A block draws `props` and `model` and reports what the user did
 * through `dispatch`; it reads nothing and decides nothing itself.
 */
export interface ViewComponentProps<Model = Readonly<Record<string, unknown>>> {
  /** The node's `view-node-<id>`; a table part carries it itself, since no wrapper fits a table. */
  readonly testId: string;
  /** The node's id. */
  readonly nodeId: string;
  /** Resolved and checked against the component's schema (R24). */
  readonly props: Readonly<Record<string, unknown>>;
  /** The key's derived data, `render-models/<key>.v1` (R25); absent for a key with none. */
  readonly model?: Model | undefined;
  /** The drawn children of each slot the node fills. */
  readonly slots: Readonly<Record<string, ReactNode>>;
  /** The child ids of each slot, for a block that places its children itself. */
  readonly slotIds: Readonly<Record<string, readonly string[]>>;
  /** Handlers of the events the node wires, without a payload. */
  readonly on: Readonly<Record<string, () => void>>;
  /** Sends one event of this node to the core (R29): a widget's interaction, with its payload. */
  readonly dispatch: (name: string, payload?: unknown) => void;
  /** An action of this node is running: a second activation does nothing. */
  readonly pending: boolean;
  /** The core's accessibility of the node (R28). */
  readonly a11y?: Readonly<Record<string, unknown>> | undefined;
}

export interface ViewRegistryEntry extends ViewComponentContract {
  /** `setup`: the code ships in the setup bundle, and resolves only under a setup route (spec p2/41). */
  readonly bundle: 'setup' | null;
  readonly role?: TableRole;
  readonly children?: TableContext;
  readonly Component: ComponentType<ViewComponentProps>;
}

export type ViewRegistry = ReadonlyMap<string, ViewRegistryEntry>;

const as = <T,>(value: unknown): T => value as T;

const IMPLEMENTATIONS: Readonly<
  Record<string, Pick<ViewRegistryEntry, 'Component'> & Partial<Pick<ViewRegistryEntry, 'role' | 'children'>>>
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
  // Kn-dev spec p8/14 R12: an icon of the set and a badge with an optional icon, placed in a view.
  'kn.icon': {
    Component: ({ testId, props }) => (
      <Icon
        testId={testId}
        name={typeof props.name === 'string' ? props.name : null}
        {...(typeof props.label === 'string' ? { label: props.label } : {})}
        {...(props.tone === undefined ? {} : { tone: as<IconProps['tone']>(props.tone) })}
        {...(props.size === undefined ? {} : { size: as<IconProps['size']>(props.size) })}
      />
    ),
  },
  'kn.badge': {
    Component: ({ testId, props, slots }) => (
      <Badge
        testId={testId}
        {...(props.tone === undefined ? {} : { tone: as<NonNullable<BadgeProps['tone']>>(props.tone) })}
        {...(typeof props.label === 'string' ? { label: props.label } : {})}
        {...(typeof props.icon === 'string' ? { icon: props.icon } : {})}
      >
        {slots.children}
      </Badge>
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
  'kn.favorite-toggle': { Component: FavoriteToggleNode as never },
  'kn.menu-tree': {
    Component: (node) => (
      <Suspense fallback={<Skeleton className="h-8 w-full" data-testid={`${node.testId}-menu-loading`} />}>
        <LazyMenuTree {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  'kn.record-list': { Component: RecordListNode as never },
  'kn.record-detail': { Component: RecordDetailNode as never },
  'kn.record-form': { Component: RecordFormNode as never },
  'kn.record-section': { Component: RecordSectionNode as never },
  'kn.record-field': { Component: RecordFieldNode as never },
  'kn.record-control': { Component: RecordControlNode as never },
  'kn.record-header': { Component: RecordHeaderNode as never },
  'kn.related-list': { Component: RelatedListNode as never },
  'kn.action-button': { Component: ActionButtonNode as never },
  'kn.module-route-button': { Component: ModuleRouteButtonNode as never },
  // The generic parts of kn-dev spec p4/16 (G2, G6–G9): the core reads the source a prop names.
  'kn.data-table': { Component: DataTableNode as never },
  'kn.interval-tree': { Component: IntervalTreeNode as never },
  'kn.upload-button': { Component: UploadButtonNode as never },
  'kn.html-document': { Component: HtmlDocumentNode as never },
  'kn.property-list': { Component: PropertyListNode as never },
  // The view inputs (kn-dev spec p6/06 C17): the core holds the entry, the block draws its model.
  'kn.text-input': { Component: TextInputNode as never },
  'kn.choice-input': { Component: ChoiceInputNode as never },
  'kn.record-input': { Component: RecordInputNode as never },
  // Charts, KPI tiles and date ranges (kn-dev spec p2/43): the test ids are the spec's, under the node's.
  'kn.chart': { Component: ChartNode as never },
  'kn.text': { Component: TextNode as never },
  'kn.stat': { Component: StatNode as never },
  'kn.date-range-input': { Component: DateRangeInputNode as never },
  // The value inputs (kn-dev spec p2/45 §B, §F): a state entry or a form field, the core's model.
  'kn.toggle-input': { Component: ToggleInputNode as never },
  'kn.slider-input': { Component: SliderInputNode as never },
  'kn.defined-values': { Component: DefinedValuesNode as never },
  'kn.tag-input': { Component: TagInputNode as never },
  'kn.scan-input': { Component: ScanInputNode as never },
  // The composites (kn-dev spec p2/45 R32–R44): they place their children; the core decides what shows.
  'kn.wizard': { Component: WizardNode as never },
  'kn.wizard-step': { Component: WizardStepNode as never },
  'kn.split-view': { Component: SplitViewNode as never },
  'kn.record-pager': { Component: RecordPagerNode as never },
  'kn.dashboard': { Component: DashboardNode as never },
  'kn.dashboard-tile': { Component: DashboardTileNode as never },
  // Layout and display controls (kn-dev spec p2/44): the core decides, the block draws.
  'kn.tabs': { Component: TabsNode as never },
  'kn.tab': { Component: TabNode as never },
  'kn.accordion': { Component: AccordionNode as never },
  'kn.accordion-item': { Component: AccordionItemNode as never },
  'kn.card': { Component: CardNode as never },
  'kn.alert': { Component: AlertNode as never },
  'kn.stage-path': { Component: StagePathNode as never },
  'kn.timeline': { Component: TimelineNode as never },
  'kn.record-composer': { Component: RecordComposerNode as never },
  'kn.inbox': { Component: InboxNode as never },
  // Kn-dev spec p8/28: the core projects it as a drawer dialog; the block places its slots.
  'kn.drawer': { Component: DrawerNode as never },
  // Kn-dev spec p8/29: the core builds the card; the block draws it as a card or a chip with a peek.
  'kn.related-record': { Component: RelatedRecordNode as never },
  'kn.recent-items': { Component: RecentItemsNode as never },
  'kn.favorites': { Component: FavoritesNode as never },
  'kn.media-review': { Component: MediaReview },
  'kn.org-node-usage': { Component: OrgNodeUsageNode as never },
  'kn.pivot': {
    Component: (node) => (
      <Suspense fallback={<Skeleton className="h-32 w-full" data-testid={`${node.testId}-pivot-loading`} />}>
        <LazyPivot {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  'kn.home-reports': {
    Component: (node) => (
      <Suspense fallback={null}>
        <LazyHomeReports {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  'kn.record-reports': {
    Component: (node) => (
      <Suspense fallback={null}>
        <LazyRecordReports {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  'kn.report': {
    Component: (node) => (
      <Suspense fallback={null}>
        <LazyReport {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  'kn.report-ask': {
    Component: (node) => (
      <Suspense fallback={null}>
        <LazyReportAsk {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  'kn.report-builder': { Component: ReportBuilderBlock },
  'kn.report-schedule': { Component: ReportScheduleBlock },
  'kn.report-schedule-list': { Component: ReportScheduleListBlock },
  'kn.report-schedule-runs': { Component: ReportScheduleRunsBlock },
  'kn.report-page': {
    Component: (node) => (
      <Suspense fallback={<Skeleton className="h-32 w-full" data-testid={`${node.testId}-report-loading`} />}>
        <LazyReportPage {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  'kn.progress': { Component: ProgressNode as never },
  'kn.tree': {
    Component: (node) => (
      <Suspense fallback={<Skeleton className="h-8 w-full" data-testid={`${node.testId}-tree-loading`} />}>
        <LazyTree {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  // kn-dev spec p2/45 R12–R19: the core signs; the pad draws its model.
  'kn.signature-input': {
    Component: (node) => (
      <Suspense fallback={<Skeleton className="aspect-[3/1] w-full max-w-[600px]" testId="kn-signature-loading" />}>
        <LazySignatureInput {...(node as ViewComponentProps<never>)} />
      </Suspense>
    ),
  },
  // Images and maps (kn-dev spec p2/45 R20–R28): the core decides what loads and places the map.
  'kn.image': { Component: ImageNode as never },
  'kn.map': {
    Component: (node) => (
      <Suspense fallback={<Skeleton className="h-72 w-full" data-testid="kn-map-loading" />}>
        <LazyMap {...(node as ViewComponentProps<never>)} />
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
  readonly slots: readonly {
    readonly name: string;
    readonly multiple: boolean;
    readonly accepts?: readonly string[] | undefined;
  }[];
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
