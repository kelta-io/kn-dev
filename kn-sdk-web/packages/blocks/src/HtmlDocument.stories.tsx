import type { Story, StoryDefault } from '@ladle/react';
import { frameDocument } from './html-document/frame.ts';
import { HtmlDocumentNode } from './html-document/HtmlDocument.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/HtmlDocument',
  meta: { components: ['kn.html-document'], nodes: ['kn.html-document'] },
} satisfies StoryDefault;

const HTML =
  '<p>Hello,</p><p>Your order <b>#1042</b> has shipped.</p><p><img alt="logo" data-kn-remote-src="https://images.example.com/logo.png"></p>';

const node = { testId: 'view-node-doc', nodeId: 'doc', slots: {}, slotIds: {}, on: {}, pending: false };
const props = { content: HTML, blockedImages: 1, height: 240, title: 'Message' };
const dispatch = () => {};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <HtmlDocumentNode
        {...node}
        dispatch={dispatch}
        props={props}
        model={{ document: frameDocument(HTML, false), height: 240, blockedImages: 1, imagesLoaded: false }}
      />
    </div>
  </FakeBlocks>
);
