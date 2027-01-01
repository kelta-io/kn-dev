/**
 * The view app's component registry (kn-dev spec p8/08 R7, R9): `@kn/blocks`' view registry for
 * the kept keys only, so no excluded block's code (and none of what it pulls in: the record
 * forms, Lexical, the formula engine) reaches the one-file budget. The build hands it to
 * `CoreView` in place of `view-runtime/registry.tsx` (`scripts/build.ts`, `ownRegistry`).
 * `registry.test.ts` holds it to the catalog and to `@kn/blocks`' own components.
 *
 * The node components are `@kn/blocks`' own, imported from their files: the package exports no
 * entry for them. The layout primitives are drawn exactly as `registry.tsx` draws them.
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
  Stack,
  type StackProps,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
} from '@kn/ui';
import { ChoiceInputNode } from '../../blocks/src/ChoiceInput.tsx';
import { ChartNode } from '../../blocks/src/chart/Chart.tsx';
import { DashboardNode, DashboardTileNode } from '../../blocks/src/dashboard/Dashboard.tsx';
import { DataTableNode } from '../../blocks/src/data-table/DataTable.tsx';
import { DateRangeInputNode } from '../../blocks/src/date-range/DateRangeInput.tsx';
import { DefinedValuesNode } from '../../blocks/src/defined/DefinedValues.tsx';
import { DrawerNode } from '../../blocks/src/drawer/Drawer.tsx';
import { IntervalTreeNode } from '../../blocks/src/interval-tree/IntervalTree.tsx';
import { AccordionItemNode, AccordionNode } from '../../blocks/src/layout/Accordion.tsx';
import { AlertNode } from '../../blocks/src/layout/Alert.tsx';
import { CardNode } from '../../blocks/src/layout/Card.tsx';
import { TabNode, TabsNode } from '../../blocks/src/layout/Tabs.tsx';
import { RecordListNode } from '../../blocks/src/list/RecordListNode.tsx';
import { OrgNodeUsageNode } from '../../blocks/src/org-usage/OrgNodeUsage.tsx';
import { ProgressNode } from '../../blocks/src/progress/Progress.tsx';
import { PropertyListNode } from '../../blocks/src/property-list/PropertyList.tsx';
import { RecordControlNode } from '../../blocks/src/RecordControl.tsx';
import { RecordDetailNode } from '../../blocks/src/RecordDetail.tsx';
import { RecordFieldNode } from '../../blocks/src/RecordField.tsx';
import { RecordHeaderNode } from '../../blocks/src/RecordHeader.tsx';
import { RecordInputNode } from '../../blocks/src/RecordInput.tsx';
import { RecordSectionNode } from '../../blocks/src/RecordSection.tsx';
import { RelatedListNode } from '../../blocks/src/RelatedList.tsx';
import { FavoritesNode, RecentItemsNode } from '../../blocks/src/record-links/RecordLinks.tsx';
import { RecordPagerNode } from '../../blocks/src/record-pager/RecordPager.tsx';
import { RelatedRecordNode } from '../../blocks/src/related-record/RelatedRecord.tsx';
import { PivotNode } from '../../blocks/src/report/Pivot.tsx';
import { ReportPageNode } from '../../blocks/src/report/ReportPage.tsx';
import { SliderInputNode } from '../../blocks/src/slider/SliderInput.tsx';
import { SplitViewNode } from '../../blocks/src/split-view/SplitView.tsx';
import { StatNode } from '../../blocks/src/stat/Stat.tsx';
import { TextInputNode } from '../../blocks/src/TextInput.tsx';
import { TagInputNode } from '../../blocks/src/tags/TagInput.tsx';
import { TextNode } from '../../blocks/src/text/Text.tsx';
import { TimelineNode } from '../../blocks/src/timeline/Timeline.tsx';
import { ToggleInputNode } from '../../blocks/src/toggle/ToggleInput.tsx';
import type { ViewRegistry, ViewRegistryEntry } from '../../blocks/src/view-runtime/registry.tsx';
import { WizardNode, WizardStepNode } from '../../blocks/src/wizard/Wizard.tsx';
import { coreCatalog } from './catalog.ts';

export type {
  TableContext,
  TableRole,
  ViewRegistry,
  ViewRegistryEntry,
} from '../../blocks/src/view-runtime/registry.tsx';

const as = <T,>(value: unknown): T => value as T;

type Implementation = Pick<ViewRegistryEntry, 'Component'> & Partial<Pick<ViewRegistryEntry, 'role' | 'children'>>;

/** The layout primitives, as `@kn/blocks`' `registry.tsx` draws them. */
export const PRIMITIVES: Readonly<Record<string, Implementation>> = {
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
};

/** `@kn/blocks`' node components of the kept keys. */
export const NODES: Readonly<Record<string, ViewRegistryEntry['Component']>> = {
  // Kn-dev spec p8/10 R16: drawn in the View's read-only session.
  'kn.record-detail': RecordDetailNode as never,
  'kn.record-section': RecordSectionNode as never,
  'kn.record-field': RecordFieldNode as never,
  'kn.record-control': RecordControlNode as never,
  'kn.record-header': RecordHeaderNode as never,
  'kn.related-list': RelatedListNode as never,
  // Kn-dev spec p8/17 R17: the list in table mode, read-only, with no list views.
  'kn.record-list': RecordListNode as never,
  'kn.data-table': DataTableNode as never,
  'kn.interval-tree': IntervalTreeNode as never,
  // Kn-dev spec p9/13 R10: two GETs, no write and no port.
  'kn.org-node-usage': OrgNodeUsageNode as never,
  'kn.property-list': PropertyListNode as never,
  'kn.text-input': TextInputNode as never,
  'kn.choice-input': ChoiceInputNode as never,
  'kn.record-input': RecordInputNode as never,
  'kn.chart': ChartNode as never,
  'kn.text': TextNode as never,
  'kn.stat': StatNode as never,
  'kn.date-range-input': DateRangeInputNode as never,
  'kn.toggle-input': ToggleInputNode as never,
  'kn.slider-input': SliderInputNode as never,
  'kn.defined-values': DefinedValuesNode as never,
  'kn.tag-input': TagInputNode as never,
  'kn.wizard': WizardNode as never,
  'kn.wizard-step': WizardStepNode as never,
  'kn.split-view': SplitViewNode as never,
  'kn.record-pager': RecordPagerNode as never,
  'kn.dashboard': DashboardNode as never,
  'kn.dashboard-tile': DashboardTileNode as never,
  'kn.tabs': TabsNode as never,
  'kn.tab': TabNode as never,
  'kn.accordion': AccordionNode as never,
  'kn.accordion-item': AccordionItemNode as never,
  'kn.card': CardNode as never,
  'kn.alert': AlertNode as never,
  'kn.timeline': TimelineNode as never,
  // Kn-dev spec p8/27 R5: reads of the caller's own setting and menu; a click only navigates.
  'kn.recent-items': RecentItemsNode as never,
  'kn.favorites': FavoritesNode as never,
  'kn.progress': ProgressNode as never,
  // Kn-dev spec p8/28: open and close by state and actions only; the View has no address.
  'kn.drawer': DrawerNode as never,
  // Kn-dev spec p8/29: a read; a peek sends `peek {field}`, which the host answers with GETs only.
  'kn.related-record': RelatedRecordNode as never,
  // Kn-dev spec p11/03 R6: a report's page and its pivot, for `show_report` alone.
  'kn.report-page': ReportPageNode as never,
  'kn.pivot': PivotNode as never,
};

/** The view app's registry: one entry per kept catalog key, in the shape `CoreView` reads. */
export function createViewRegistry(extra: readonly ViewRegistryEntry[] = []): ViewRegistry {
  const entries: ViewRegistryEntry[] = [];
  for (const entry of coreCatalog()) {
    const node = NODES[entry.key];
    const implementation = node === undefined ? PRIMITIVES[entry.key] : { Component: node };
    if (implementation !== undefined) entries.push({ ...(entry as unknown as ViewRegistryEntry), ...implementation });
  }
  return new Map([...entries, ...extra].map((entry) => [entry.key, entry]));
}

/** The kept keys, in the catalog's order. */
export const VIEW_COMPONENT_KEYS: readonly string[] = coreCatalog().map((entry) => entry.key);
