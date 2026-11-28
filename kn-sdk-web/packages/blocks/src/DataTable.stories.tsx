import type { Story, StoryDefault } from '@ladle/react';
import { DataTable } from './data-table/DataTable.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { StaticSources } from './testing/sources.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/DataTable',
  meta: { components: ['kn.data-table'] },
} satisfies StoryDefault;

const ROWS = {
  data: [
    { id: 'f1', name: 'report.pdf', size: 1_250_000, status: 'STORED', createdAt: '2026-11-20T10:00:00Z' },
    { id: 'f2', name: 'photo.jpg', size: 830_000, status: 'PENDING', createdAt: '2026-11-21T09:30:00Z' },
  ],
  meta: null,
  error: null,
};

const COLUMNS = [
  { label: 'Name', path: ['name'] },
  { label: 'Size', path: ['size'], format: 'bytes' as const },
  { label: 'Status', path: ['status'], format: 'status' as const },
  { label: 'Created', path: ['createdAt'], format: 'datetime' as const },
];

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <StaticSources sources={{ files: ROWS }} paging={{ files: { more: true, loading: false, failed: false } }}>
      <div className="p-4">
        <DataTable source="files" columns={COLUMNS} label="Files" />
      </div>
    </StaticSources>
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <StaticSources sources={{ files: { data: [], meta: null, error: null } }}>
      <div className="p-4">
        <DataTable source="files" columns={COLUMNS} label="Files" />
      </div>
    </StaticSources>
  </FakeBlocks>
);
