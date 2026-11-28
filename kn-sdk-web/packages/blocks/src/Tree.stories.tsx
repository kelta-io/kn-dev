import type { Story, StoryDefault } from '@ladle/react';
import { Tree } from './Tree.tsx';
import { FakeBlocks } from './testing/harness.tsx';
import { manyFolders, treeServer } from './testing/treeFixtures.ts';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Tree',
  meta: { components: ['kn.tree'] },
} satisfies StoryDefault;

export const Default: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Tree hierarchy="library" persistKey="" breadcrumbs />
  </FakeBlocks>
);

export const Checkbox: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Tree hierarchy="library" persistKey="" selection="checkbox" />
  </FakeBlocks>
);

export const Reparent: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Tree hierarchy="library" persistKey="" reparent />
  </FakeBlocks>
);

export const Presets: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Tree
      hierarchy="library"
      persistKey=""
      presets={[{ key: 'closed', label: 'Closed', level: 'folder', statuses: ['closed'] }]}
    />
  </FakeBlocks>
);

export const Large: Story = () => (
  <FakeBlocks server={treeServer({ folders: manyFolders(10_000), documents: [] })}>
    <Tree hierarchy="library" persistKey="" height={320} />
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={treeServer({ folders: [], documents: [] })}>
    <Tree hierarchy="library" persistKey="" />
  </FakeBlocks>
);

export const Loading: Story = () => (
  <FakeBlocks server={treeServer({ hang: true })}>
    <Tree hierarchy="library" persistKey="" />
  </FakeBlocks>
);

export const Missing: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Tree hierarchy="unknown" persistKey="" />
  </FakeBlocks>
);
