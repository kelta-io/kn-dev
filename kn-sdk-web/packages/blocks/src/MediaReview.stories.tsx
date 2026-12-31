import type { Story, StoryDefault } from '@ladle/react';
import { MediaReview } from './MediaReview.tsx';
import { jsonResponse } from './testing/fakeServer.ts';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

export default {
  title: 'blocks/MediaReview',
  meta: { components: ['kn.media-review'] },
} satisfies StoryDefault;

export const NoConfiguredCollections: Story = () => (
  <FakeBlocks
    server={sampleServer({
      intercept: (request) => (request.path === '/api/admin/settings' ? jsonResponse(200, { data: [] }) : undefined),
    })}
  >
    <div className="p-4">
      <MediaReview />
    </div>
  </FakeBlocks>
);
