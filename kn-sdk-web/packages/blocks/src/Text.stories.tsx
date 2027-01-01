import type { Story, StoryDefault } from '@ladle/react';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { TextNode } from './text/Text.tsx';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Text',
  meta: { components: ['kn.text'] },
} satisfies StoryDefault;

const node = { testId: 'view-node-text', nodeId: 'text', slots: {}, slotIds: {}, on: {}, pending: false };
const text = (value: string) => ({ type: 'text' as const, text: value });
const DOCUMENT = {
  type: 'doc' as const,
  version: 1 as const,
  children: [
    { type: 'heading' as const, level: 1 as const, children: [text('What this shows')] },
    {
      type: 'paragraph' as const,
      children: [
        text('Every deal that closed '),
        { type: 'text' as const, text: 'this year', marks: ['bold' as const] },
        text(', by region. See the '),
        { type: 'link' as const, href: 'https://example.com/terms', children: [text('terms')] },
        text('.'),
      ],
    },
    {
      type: 'list' as const,
      ordered: false,
      items: ['Won deals only', 'Amounts in euro'].map((item) => ({
        children: [{ type: 'paragraph' as const, children: [text(item)] }],
      })),
    },
  ],
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <TextNode {...node} dispatch={() => {}} props={{ content: DOCUMENT }} model={{ document: DOCUMENT }} />
    </div>
  </FakeBlocks>
);
