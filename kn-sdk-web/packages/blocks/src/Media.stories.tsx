import type { RenderModelImage, RenderModelMap } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { ImageNode } from './image/Image.tsx';
import { MapNode } from './map/Map.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Media',
  meta: { components: ['kn.image', 'kn.map'] },
} satisfies StoryDefault;

// A plain grey PNG: the harness's CSP allows `data:` images, and a story loads nothing remote.
const GREY =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mN8/x8AAwMB/6X6nX0AAAAASUVORK5CYII=';

const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  slots: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const image = (status: RenderModelImage['status']): RenderModelImage => ({
  source: 'url',
  status,
  src: status === 'ready' ? GREY : null,
  expired: false,
  alt: 'A site photo',
});

const points: RenderModelMap['points'] = [
  {
    key: 'n',
    label: 'North site',
    latitude: 52.1,
    longitude: 5.1,
    coordinates: '52.1, 5.1',
    selected: false,
    mapsUrl: null,
  },
  {
    key: 's',
    label: 'South site',
    latitude: 48.8,
    longitude: 2.3,
    coordinates: '48.8, 2.3',
    selected: true,
    mapsUrl: null,
  },
];

const drawn: RenderModelMap = {
  data: 'ready',
  points,
  selected: 's',
  notes: ['1 row has no location'],
  map: {
    attribution: '© Example tiles',
    view: { latitude: 50.5, longitude: 3.7, zoom: 6, width: 640, height: 288 },
    canZoomIn: true,
    canZoomOut: true,
    tiles: [0, 1, 2].map((column) => ({ key: `6/${column}`, src: GREY, left: column * 256 - 64, top: -40 })),
    markers: [
      { key: 'n', label: 'North site', left: 380, top: 110, selected: false },
      { key: 's', label: 'South site', left: 270, top: 200, selected: true },
    ],
    clusters: [{ id: '6:1:1', count: 4, left: 120, top: 90 }],
    located: null,
  },
  locate: { status: 'idle', message: null },
};

const listOnly: RenderModelMap = {
  ...drawn,
  map: null,
  locate: null,
  points: points.map((point) => ({ ...point, mapsUrl: 'https://maps.example.test/' })),
};

export const Images: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-3xl flex-col gap-4 p-4">
      <ImageNode {...node('photo')} props={{ aspect: '16:9', size: 'md', zoom: true }} model={image('ready')} />
      <ImageNode {...node('unsafe')} props={{ aspect: '16:9', size: 'md' }} model={image('fallback')} />
      <ImageNode {...node('pending')} props={{ aspect: '1:1', size: 'sm' }} model={image('loading')} />
    </div>
  </FakeBlocks>
);

export const MapWithTiles: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="max-w-4xl p-4">
      <MapNode {...node('sites')} props={{ title: 'Sites', locate: true }} model={drawn} />
    </div>
  </FakeBlocks>
);

export const MapListOnly: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="max-w-3xl p-4">
      <MapNode {...node('sites')} props={{ title: 'Sites' }} model={listOnly} />
    </div>
  </FakeBlocks>
);
