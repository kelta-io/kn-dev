import type { Story, StoryDefault } from '@ladle/react';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { UploadButton } from './upload-button/UploadButton.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/UploadButton',
  meta: { components: ['kn.upload-button'] },
} satisfies StoryDefault;

const ROUTES = [
  { module: 'sample-files', key: 'attachments', path: '/attachments', methods: ['GET', 'POST'] },
  { module: 'sample-files', key: 'completions', path: '/attachments/*/completions', methods: ['POST'] },
];

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()} moduleRoutes={ROUTES}>
    <div className="p-4">
      <UploadButton
        module="sample-files"
        route="attachments"
        complete="completions"
        type="attachments"
        label="Attach a file"
        attributes={{ collection: 'tasks', record: 'r-1' }}
      />
    </div>
  </FakeBlocks>
);
