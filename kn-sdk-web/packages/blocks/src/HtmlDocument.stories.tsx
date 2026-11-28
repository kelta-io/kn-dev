import type { Story, StoryDefault } from '@ladle/react';
import { HtmlDocument } from './html-document/HtmlDocument.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/HtmlDocument',
  meta: { components: ['kn.html-document'] },
} satisfies StoryDefault;

const HTML =
  '<p>Hello,</p><p>Your order <b>#1042</b> has shipped.</p><p><img alt="logo" data-kn-remote-src="https://images.example.com/logo.png"></p>';

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <HtmlDocument content={HTML} blockedImages={1} height={240} title="Message" />
    </div>
  </FakeBlocks>
);
