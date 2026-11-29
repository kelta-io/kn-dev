import type { RenderModelTree } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { TreeNode } from './Tree.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Tree',
  meta: { components: ['kn.tree'], nodes: ['kn.tree'] },
} satisfies StoryDefault;

type Row = NonNullable<RenderModelTree['rows']>[number];

const node = { testId: 'view-node-tree', nodeId: 'tree', slots: {}, slotIds: {}, on: {}, pending: false };
const dispatch = () => {};

function folder(index: number, key: string, label: string, depth: number, more: Partial<Row> = {}): Row {
  return {
    index,
    key,
    parent: '',
    depth,
    kind: 'node',
    focused: index === 0,
    label,
    level: 'folder',
    badge: null,
    status: null,
    expanded: false,
    hasChildren: false,
    loading: false,
    setsize: 2,
    posinset: 1,
    selected: false,
    check: null,
    movable: false,
    ...more,
  };
}

const ROWS: Row[] = [
  folder(0, 'folder/f1', 'Archive', 1),
  folder(1, 'folder/f2', 'Projects', 1, { posinset: 2, expanded: true, hasChildren: true }),
  folder(2, 'folder/f3', 'Alpha', 2, { parent: 'folder/f2', setsize: 1, selected: true, hasChildren: true }),
  { ...folder(3, 'document/d2', 'Notes', 2, { parent: 'folder/f2', level: 'document', badge: 'NTS-7' }) },
];

const READY: RenderModelTree = {
  data: 'ready',
  label: 'Library',
  selection: 'single',
  count: ROWS.length,
  window: { start: 0, end: ROWS.length },
  rowHeight: 32,
  scrollTop: 0,
  rows: ROWS,
  activeKey: 'folder/f1',
  path: [
    { key: 'folder/f2', label: 'Projects' },
    { key: 'folder/f3', label: 'Alpha' },
  ],
  partial: false,
  searchable: true,
  presets: [],
  search: null,
  reparent: false,
  moveError: null,
};

const draw = (model: RenderModelTree, props: Record<string, unknown> = {}) => (
  <FakeBlocks server={sampleServer()}>
    <TreeNode {...node} props={{ hierarchy: 'library', ...props }} dispatch={dispatch} model={model} />
  </FakeBlocks>
);

export const Default: Story = () => draw(READY, { breadcrumbs: true });

export const Checkbox: Story = () =>
  draw({
    ...READY,
    selection: 'checkbox',
    partial: true,
    rows: ROWS.map((row, index) => ({
      ...row,
      selected: index === 1,
      check: index === 1 ? 'checked' : index === 2 ? 'checked' : 'unchecked',
    })),
  });

export const Reparent: Story = () =>
  draw({
    ...READY,
    reparent: true,
    rows: ROWS.map((row) => ({ ...row, movable: true, moveLevels: ['folder'] })),
    moveError: { code: 'HIERARCHY_CYCLE', text: 'cycle' },
  });

export const Presets: Story = () =>
  draw(
    {
      ...READY,
      presets: [{ key: 'closed', label: 'Closed', chosen: true }],
      search: { term: '', preset: 'closed', status: 'ready', truncated: true, hits: 1 },
    },
    { searchLimit: 1 },
  );

export const Large: Story = () => {
  const rows = Array.from({ length: 20 }, (_, index) =>
    folder(index, `folder/m${index + 1}`, `Folder ${String(index + 1).padStart(5, '0')}`, 1, {
      setsize: 10_000,
      posinset: index + 1,
    }),
  );
  return draw({ ...READY, count: 10_000, window: { start: 0, end: 20 }, rows, path: [] }, { height: 320 });
};

export const Empty: Story = () => draw({ ...READY, count: 0, window: { start: 0, end: 0 }, rows: [], path: [] });

export const Loading: Story = () => draw({ data: 'pending' });

export const Missing: Story = () => draw({ data: 'missing' }, { hierarchy: 'unknown' });
