import type { RenderModelOrgNodeUsage, RenderModelOrgNodeUsageEntry } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { OrgNodeUsageNode } from './org-usage/OrgNodeUsage.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/OrgNodeUsage',
  meta: { components: ['kn.org-node-usage'] },
} satisfies StoryDefault;

/** What a node gets besides its props and model: these stories draw fixed models, nothing reads. */
const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  slots: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const COLUMNS = [
  { meter: 'seats', label: 'Seats' },
  { meter: 'api-calls', label: 'API calls' },
];

const entry = (over: Partial<RenderModelOrgNodeUsageEntry>): RenderModelOrgNodeUsageEntry => ({
  id: 'n1',
  name: 'North',
  nodeType: 'REGION',
  status: 'ACTIVE',
  health: 'ok',
  healthMeter: null,
  open: null,
  meters: [
    {
      meter: 'seats',
      label: 'Seats',
      used: 4,
      direct: 1,
      limit: 10,
      limitSource: 'entitlement',
      period: false,
      usedText: '4',
      directText: '1',
      limitText: 'of 10',
      periodText: null,
    },
    {
      meter: 'api-calls',
      label: 'API calls',
      used: 120,
      direct: 40,
      limit: null,
      limitSource: null,
      period: true,
      usedText: '120',
      directText: '40',
      limitText: null,
      periodText: 'today (UTC)',
    },
  ],
  ...over,
});

const NODE: RenderModelOrgNodeUsage = {
  status: 'ready',
  mode: 'node',
  compact: false,
  label: 'Usage',
  unavailable: null,
  columns: COLUMNS,
  node: entry({ health: 'near', healthMeter: 'seats' }),
};

const CHILDREN: RenderModelOrgNodeUsage = {
  status: 'ready',
  mode: 'children',
  compact: false,
  label: 'Usage below',
  unavailable: null,
  columns: COLUMNS,
  rows: [
    entry({ id: 'c1', name: 'Alpha' }),
    entry({ id: 'c2', name: 'Beta', health: 'full', healthMeter: 'seats' }),
    entry({ id: 'c3', name: 'Gamma', status: 'SUSPENDED', health: 'suspended' }),
    entry({ id: 'c4', name: 'Delta', health: 'offboarding' }),
  ],
  emptyText: null,
  page: { number: 1, totalPages: 2, previous: false, next: true },
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4">
      <OrgNodeUsageNode {...node('usage')} props={{ node: 'n1' }} model={NODE} />
      <OrgNodeUsageNode {...node('badge')} props={{ node: 'n1', compact: true }} model={{ ...NODE, compact: true }} />
      <OrgNodeUsageNode {...node('below')} props={{ node: 'n1', mode: 'children' }} model={CHILDREN} />
    </div>
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4">
      <OrgNodeUsageNode
        {...node('below')}
        props={{ node: 'n1', mode: 'children' }}
        model={{
          ...CHILDREN,
          rows: [],
          emptyText: 'No nodes below',
          page: { number: 1, totalPages: 1, previous: false, next: false },
        }}
      />
      <OrgNodeUsageNode
        {...node('refused')}
        props={{ node: 'n1' }}
        model={{ ...NODE, columns: [], unavailable: 'Usage is not available to you here', node: entry({ meters: [] }) }}
      />
    </div>
  </FakeBlocks>
);

export const Loading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <OrgNodeUsageNode
      {...node('usage')}
      props={{ node: 'n1' }}
      model={{ status: 'loading', mode: 'node', compact: false, label: 'Usage' }}
    />
  </FakeBlocks>
);

export const Failed: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <OrgNodeUsageNode
      {...node('usage')}
      props={{ node: 'n1' }}
      model={{
        status: 'error',
        mode: 'node',
        compact: false,
        label: 'Usage',
        errorText: 'The usage could not be read',
        retryLabel: 'Retry',
      }}
    />
  </FakeBlocks>
);
