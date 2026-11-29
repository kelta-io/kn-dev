import type { RenderModelUploadButton } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { UploadButtonNode } from './upload-button/UploadButton.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/UploadButton',
  meta: { components: ['kn.upload-button'], nodes: ['kn.upload-button'] },
} satisfies StoryDefault;

const node = {
  testId: 'view-node-upload',
  nodeId: 'upload',
  props: {
    module: 'sample-files',
    route: 'attachments',
    complete: 'completions',
    type: 'attachments',
    label: 'Attach a file',
  },
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
};

const READY: RenderModelUploadButton = { shown: true, busy: false, failure: null, done: null };

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <UploadButtonNode {...node} model={READY} />
    </div>
  </FakeBlocks>
);

export const Uploading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <UploadButtonNode {...node} model={{ ...READY, busy: true }} />
    </div>
  </FakeBlocks>
);

export const Done: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <UploadButtonNode {...node} model={{ ...READY, done: { name: 'report.pdf', text: null } }} />
    </div>
  </FakeBlocks>
);

export const Failed: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <UploadButtonNode {...node} model={{ ...READY, failure: { key: 'blocks.upload.tooLarge', text: null } }} />
    </div>
  </FakeBlocks>
);
