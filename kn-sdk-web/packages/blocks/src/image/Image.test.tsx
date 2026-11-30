/** `kn.image` in a view, through the shared core (kn-dev spec p2/45 R20–R22, p2/46 R25). */
import { fireEvent, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { moduleAnswer, moduleHttp } from '../module-route-button/coreModules.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import type { ModuleCall } from '../testing/moduleCalls.ts';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { ImageNode } from './Image.tsx';

const ATTACHMENT = '0190a0c0-0000-7000-8000-0000000000f1';
const LINK = 'https://store.example.test/bucket/photo.png?X-Amz-Signature=s';

const MANIFEST = {
  messages: { 'blocks.image.zoom': 'View {alt} full size' },
  moduleRoutes: [
    { module: 'kn-files', key: 'attachment', path: '/attachments/*', methods: ['GET'] },
    { module: 'kn-files', key: 'download-links', path: '/attachments/*/download-links', methods: ['POST'] },
  ],
};

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.image');
  if (entry === undefined) throw new Error('kn.image is not compiled');
  return new Map([...base, ['kn.image', { ...entry, Component: ImageNode as never }]]);
}

function files(contentType: string) {
  return (call: ModuleCall) =>
    call.path.endsWith('/download-links')
      ? moduleAnswer(201, {
          data: {
            type: 'download-links',
            id: 'l-1',
            attributes: { url: LINK, expiresAt: '2099-01-01T00:00:00Z' },
          },
        })
      : moduleAnswer(200, {
          data: { type: 'attachments', id: ATTACHMENT, attributes: { status: 'STORED', contentType } },
        });
}

async function mount(props: Record<string, unknown>, contentType = 'image/png') {
  const definition = { nodes: [component('photo', 'kn.image', props)] };
  const modules = moduleHttp(definition, files(contentType));
  const view = await renderCoreView({
    definition,
    manifest: MANIFEST,
    registry: registry(),
    host: { http: modules.http },
  });
  return { ...view, calls: modules.calls };
}

const root = () => screen.getByTestId('kn-image');

describe('kn.image (view)', () => {
  it('an https url loads with no referrer, lazily; its load shows it (R20, R21)', async () => {
    await mount({ url: 'https://images.example.test/a.png', alt: 'A site', aspect: '16:9' });
    const img = root().querySelector('img') as HTMLImageElement;
    expect(img.getAttribute('src')).toBe('https://images.example.test/a.png');
    expect(img.getAttribute('referrerpolicy')).toBe('no-referrer');
    expect(img.getAttribute('loading')).toBe('lazy');
    expect(img.getAttribute('decoding')).toBe('async');
    expect(img.alt).toBe('A site');
    expect(root().dataset.state).toBe('loading');
    fireEvent.load(img);
    expect(root().dataset.state).toBe('loaded');
  });

  it('an http url never reaches an img: the fallback shows the alt text (R21)', async () => {
    await mount({ url: 'http://insecure.example.test/a.png', alt: 'Plain picture' });
    expect(root().dataset.state).toBe('fallback');
    expect(root().querySelector('img')).toBeNull();
    expect(screen.getByTestId('kn-image-fallback').textContent).toContain('Plain picture');
  });

  it('a failed load falls back in the same box; a decorative image keeps alt="" (R22)', async () => {
    await mount({ url: 'https://images.example.test/missing.png', decorative: true, aspect: '16:9' });
    const img = root().querySelector('img') as HTMLImageElement;
    expect(img.getAttribute('alt')).toBe('');
    fireEvent.error(img);
    expect(root().dataset.state).toBe('fallback');
    expect(root().className).toContain('aspect-video');
    expect(root().querySelector('img')?.getAttribute('alt')).toBe('');
    expect(screen.getByTestId('kn-image-fallback').textContent).toBe('');
  });

  it('zoom is a named button that opens the full-size dialog (R22)', async () => {
    await mount({ url: 'https://images.example.test/a.png', alt: 'A site', zoom: true });
    fireEvent.load(root().querySelector('img') as HTMLImageElement);
    await userEvent.click(screen.getByRole('button', { name: 'View A site full size' }));
    expect(screen.getByTestId('kn-image-zoom').querySelector('img')?.getAttribute('src')).toBe(
      'https://images.example.test/a.png',
    );
  });

  it('an attachment is read through kn-files, then shown by its download link (R21)', async () => {
    const view = await mount({ attachment: ATTACHMENT, alt: 'Upload' });
    await view.settle();
    expect(view.calls.map((call) => `${call.method} ${call.path}`)).toEqual([
      `GET /example/modules/kn-files/attachments/${ATTACHMENT}`,
      `POST /example/modules/kn-files/attachments/${ATTACHMENT}/download-links`,
    ]);
    expect(root().querySelector('img')?.getAttribute('src')).toBe(LINK);
  });

  it('an attachment that is not an image falls back without asking for a link', async () => {
    const view = await mount({ attachment: ATTACHMENT, alt: 'A document' }, 'application/pdf');
    await view.settle();
    expect(view.calls).toHaveLength(1);
    expect(root().dataset.state).toBe('fallback');
  });
});
