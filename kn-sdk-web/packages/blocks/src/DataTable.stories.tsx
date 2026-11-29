import type { RenderModelDataTable } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { DataTableNode } from './data-table/DataTable.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/DataTable',
  meta: { components: ['kn.data-table'], nodes: ['kn.data-table'] },
} satisfies StoryDefault;

const COLUMNS = [
  { label: 'Name', path: ['name'] },
  { label: 'Size', path: ['size'], format: 'bytes' },
  { label: 'Status', path: ['status'], format: 'status' },
  { label: 'Created', path: ['createdAt'], format: 'datetime' },
];

const node = {
  testId: 'view-node-files',
  nodeId: 'files',
  props: { source: 'files', columns: COLUMNS, label: 'Files' },
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
};

const cell = (text: string, tone: 'success' | 'warning' | null = null) => ({ raw: text, text, tone });

const READY: RenderModelDataTable = {
  data: 'ready',
  rows: [
    {
      key: 'f1',
      cells: [cell('report.pdf'), cell('1.3 MB'), cell('STORED', 'success'), cell('Nov 20, 2026, 10:00 AM')],
      selected: false,
      actions: [],
    },
    {
      key: 'f2',
      cells: [cell('photo.jpg'), cell('830 kB'), cell('PENDING', 'warning'), cell('Nov 21, 2026, 9:30 AM')],
      selected: false,
      actions: [],
    },
  ],
  selectable: false,
  actions: [],
  paging: { more: true, loading: false, failed: false },
  confirm: null,
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <DataTableNode {...node} model={READY} />
    </div>
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <DataTableNode {...node} model={{ ...READY, rows: [], paging: { more: false, loading: false, failed: false } }} />
    </div>
  </FakeBlocks>
);

export const Loading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <DataTableNode {...node} model={{ data: 'pending' }} />
    </div>
  </FakeBlocks>
);

export const Failed: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <DataTableNode {...node} model={{ data: 'error' }} />
    </div>
  </FakeBlocks>
);
