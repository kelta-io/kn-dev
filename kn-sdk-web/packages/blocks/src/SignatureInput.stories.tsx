import type { RenderModelSignatureInput } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { SignatureInputNode } from './signature/SignatureInput.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/SignatureInput',
  meta: { components: ['kn.signature-input'], nodes: ['kn.signature-input'] },
} satisfies StoryDefault;

const node = {
  testId: 'view-node-signature',
  nodeId: 'signature',
  props: { label: 'Inspector signature', consent: 'I confirm the inspection was carried out as recorded.' },
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
};

const READY: RenderModelSignatureInput = {
  status: 'ready',
  key: null,
  text: null,
  canSign: true,
  typedAllowed: true,
  typed: false,
  name: '',
  strokes: [],
  canSubmit: false,
  canClear: false,
  busy: false,
  step: null,
  failure: null,
  relink: false,
  current: null,
  conflict: null,
};

const STROKES = [
  [
    [0.1, 0.6],
    [0.2, 0.4],
    [0.3, 0.65],
    [0.45, 0.35],
    [0.6, 0.6],
    [0.75, 0.4],
    [0.9, 0.55],
  ],
];

const CURRENT = {
  attachment: 'att-1',
  signer: 'Alex Example',
  date: 'Mar 31, 2026, 2:00 PM',
  key: 'kn.signature-input.signed-by' as const,
  text: 'Signed by Alex Example on Mar 31, 2026, 2:00 PM',
  canView: true,
};

function Frame({ model }: { readonly model: RenderModelSignatureInput }) {
  return (
    <FakeBlocks server={sampleServer()}>
      <div className="max-w-2xl p-4">
        <SignatureInputNode {...node} model={model} />
      </div>
    </FakeBlocks>
  );
}

export const Empty: Story = () => <Frame model={READY} />;

export const Drawn: Story = () => <Frame model={{ ...READY, strokes: STROKES, canSubmit: true, canClear: true }} />;

export const Typed: Story = () => <Frame model={{ ...READY, typed: true, name: 'Alex Example', canSubmit: true }} />;

export const Signing: Story = () => <Frame model={{ ...READY, strokes: STROKES, busy: true, step: 'uploading' }} />;

export const UploadFailed: Story = () => (
  <Frame
    model={{
      ...READY,
      strokes: STROKES,
      canSubmit: true,
      canClear: true,
      failure: {
        key: 'kn.signature-input.upload-failed',
        text: 'The signature could not be uploaded. Sign again to retry.',
      },
    }}
  />
);

export const ReadOnly: Story = () => <Frame model={{ ...READY, canSign: false, current: CURRENT }} />;

export const SaveFirst: Story = () => (
  <Frame model={{ status: 'saveFirst', key: 'kn.signature-input.save-first', text: 'Save the record, then sign it' }} />
);
