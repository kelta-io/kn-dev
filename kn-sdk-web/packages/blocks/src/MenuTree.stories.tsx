import type { RenderModelMenuTree } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { MenuTreeNode } from './MenuTree.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/MenuTree',
  meta: { components: ['kn.menu-tree'] },
} satisfies StoryDefault;

const node = { testId: 'view-node-menu', nodeId: 'menu', props: {}, slots: {}, slotIds: {}, on: {}, pending: false };
const dispatch = () => {};
const row: Omit<NonNullable<RenderModelMenuTree['rows']>[number], 'key' | 'level' | 'kind' | 'label'> = {
  route: null,
  params: [],
  source: null,
  action: null,
  canMoveUp: false,
  canMoveDown: false,
  canIndent: false,
  canOutdent: false,
  errors: [],
};

const MODEL: RenderModelMenuTree = {
  data: 'ready',
  rows: [
    { ...row, key: 'crm', level: 1, kind: 'group', label: 'CRM', canMoveDown: true },
    { ...row, key: 'home', level: 2, kind: 'link', label: 'Home', route: 'core.app.home', canOutdent: true },
    {
      ...row,
      key: 'records',
      level: 1,
      kind: 'link',
      label: 'Accounts',
      route: 'core.app.records',
      params: [{ name: 'collection', value: 'accounts' }],
      canMoveUp: true,
      canIndent: true,
    },
  ],
  summary: [],
  dirty: false,
  saving: false,
  routes: [
    { name: 'core.app.home', title: 'Home' },
    { name: 'core.app.records', title: 'Records' },
  ],
  collections: [{ name: 'accounts', title: 'Accounts' }],
  kinds: ['link', 'group', 'source', 'action'],
  sources: ['collections', 'setup-categories'],
  actions: ['shell.sign-out', 'shell.switch-workspace', 'shell.theme-mode', 'shell.density', 'shell.api-tokens'],
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <MenuTreeNode {...node} dispatch={dispatch} model={MODEL} />
  </FakeBlocks>
);

export const Refused: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <MenuTreeNode
      {...node}
      dispatch={dispatch}
      model={{
        ...MODEL,
        dirty: true,
        rows: (MODEL.rows ?? []).map((each) =>
          each.key === 'records' ? { ...each, errors: ['No such route'] } : each,
        ),
      }}
    />
  </FakeBlocks>
);
