// The setup host (kn-dev spec p2/41 → The setup chrome, Copy, An open shell, Recovery → Safe mode).
import { act, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, jsonApi, list, messageCatalog, viewRender } from '../../../../src/testing/shell.tsx';
import { renderScreen, SETUP_CHROME_DEFINITION } from '../testing.tsx';

const CHROME = 'GET /api/ui-views/core.chrome.setup/render';
const MESSAGES = 'GET /api/ui/messages';
const HUB = { 'GET /api/collections': () => list([], '/api/collections', 0) };
/** A short tick, so a test sees the host re-admit. */
const FAST = { 'ui.manifest.recheck-seconds': 0.02 };

type Json = Record<string, unknown>;

/** `/setup` with a stand-in page in the outlet: the host is under test, not the hub's view. */
function renderHome(options: Parameters<typeof renderScreen>[2] = {}) {
  return renderScreen('/setup', () => <p data-testid="setup-home-page">Setup home</p>, options);
}

/** The seeded chrome with `edit` applied to a copy of its frame node. */
function chromeWith(edit: (frame: Json) => void): unknown {
  const definition = structuredClone(SETUP_CHROME_DEFINITION) as { nodes: Json[] };
  const frame = definition.nodes[0];
  if (frame !== undefined) {
    edit(frame);
  }
  return definition;
}

function slotsOf(frame: Json): Record<string, Json[]> {
  return frame.slots as Record<string, Json[]>;
}

describe('the setup host', () => {
  it('mounts the chrome view around the page, keeping the setup test ids', async () => {
    renderHome({ system: { VIEW_SETUP: true }, api: HUB });
    expect(await screen.findByTestId('setup-home-page')).toBeInTheDocument();
    expect(screen.getByTestId('setup-frame')).toBeInTheDocument();
    expect(screen.getByTestId('view-node-outlet')).toBeInTheDocument();
    expect(screen.getByRole('main')).toContainElement(screen.getByTestId('setup-home-page'));
    expect(screen.getByRole('navigation', { name: 'Setup' })).toBeInTheDocument();
    expect(screen.getByTestId('user-menu-button')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Skip to content' })).toHaveAttribute('href', '#main');
    expect(screen.queryByTestId('setup-fallback-frame')).not.toBeInTheDocument();
  });

  it('reads the catalog and the chrome before the first setup render', async () => {
    const { requests } = renderHome({ system: { VIEW_SETUP: true }, api: HUB });
    // The page mounts inside the chrome's outlet, so both reads went out before its first render.
    await screen.findByTestId('setup-home-page');
    const paths = requests.map((request) => request.path);
    expect(paths).toContain('/api/ui/messages');
    expect(paths).toContain('/api/ui-views/core.chrome.setup/render');
  });

  it('an edited chrome view with a header still renders', async () => {
    // A tenant's edit of the 1.0.0 seed: everything but the menu in the header (kn-dev spec p8/36 R11).
    const edited = chromeWith((frame) => {
      const slots = slotsOf(frame);
      const menu = (slots.sidebar ?? []).filter((node) => node.id === 'menu');
      slots.header = [...(slots.sidebar ?? []).filter((node) => node.id !== 'menu'), ...(slots.header ?? [])];
      slots.sidebar = menu;
      frame.componentVersion = '1.0.0';
    });
    renderHome({
      system: { VIEW_SETUP: true },
      api: { ...HUB, [CHROME]: () => viewRender('core.chrome.setup', 'setup', edited) },
    });
    expect(await screen.findByTestId('setup-home-page')).toBeInTheDocument();
    const frame = screen.getByTestId('setup-frame');
    expect(within(frame).getByTestId('user-menu-button')).toBeInTheDocument();
    expect(within(frame).getByRole('link', { name: 'Back to app' })).toBeInTheDocument();
    expect(within(frame).getByRole('navigation', { name: 'Setup' })).toBeInTheDocument();
    expect(screen.queryByTestId('setup-fallback-frame')).not.toBeInTheDocument();
  });

  describe('setup_host_falls_back', () => {
    const cases: Readonly<Record<string, () => Response>> = {
      missing: () => apiError(404, 'VIEW_NOT_FOUND'),
      unavailable: () => apiError(503, 'VIEW_UNAVAILABLE'),
      unparsable: () => jsonApi(200, { data: { type: 'view-renders', id: 'core.chrome.setup', attributes: {} } }),
      'without an outlet': () =>
        viewRender(
          'core.chrome.setup',
          'setup',
          chromeWith((frame) => {
            slotsOf(frame).main = [];
          }),
        ),
      'with a hidden outlet': () =>
        viewRender(
          'core.chrome.setup',
          'setup',
          chromeWith((frame) => {
            const outlet = slotsOf(frame).main?.[0];
            if (outlet !== undefined) {
              outlet.visible = false;
            }
          }),
        ),
      'with two outlets': () =>
        viewRender(
          'core.chrome.setup',
          'setup',
          chromeWith((frame) => {
            const outlet = slotsOf(frame).main?.[0];
            slotsOf(frame).main = [outlet ?? {}, { ...outlet, id: 'second' }];
          }),
        ),
    };
    for (const [name, answer] of Object.entries(cases)) {
      it(`a chrome view ${name} mounts the fallback frame, and the page still renders`, async () => {
        renderHome({
          system: { VIEW_SETUP: true },
          safeModeAvailable: true,
          api: { ...HUB, [CHROME]: answer },
        });
        const frame = await screen.findByTestId('setup-fallback-frame');
        expect(await within(frame).findByTestId('setup-home-page')).toBeInTheDocument();
        expect(screen.getAllByRole('main')).toHaveLength(1);
        expect(within(frame).getByTestId('open-safe-mode')).toBeInTheDocument();
        // p2/22's last resort: the setup home, whatever the tenant's menu row holds.
        expect(within(frame).getByRole('navigation', { name: 'Setup' })).toBeInTheDocument();
        expect(within(frame).getByTestId('nav-item-setup')).toBeInTheDocument();
      });
    }

    it('shows no safe-mode link to a caller the manifest does not call eligible', async () => {
      renderHome({
        system: { VIEW_SETUP: true },
        api: { ...HUB, [CHROME]: () => apiError(503, 'VIEW_UNAVAILABLE') },
      });
      await screen.findByTestId('setup-fallback-frame');
      expect(screen.queryByTestId('open-safe-mode')).not.toBeInTheDocument();
    });

    it('a fixed chrome view comes back at the next tick', async () => {
      let answer = (): Response => apiError(503, 'VIEW_UNAVAILABLE');
      renderHome({
        system: { VIEW_SETUP: true },
        settings: FAST,
        api: { ...HUB, [CHROME]: () => answer() },
      });
      await screen.findByTestId('setup-fallback-frame');
      answer = () => viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION);
      expect(await screen.findByTestId('setup-frame')).toBeInTheDocument();
      expect(screen.queryByTestId('setup-fallback-frame')).not.toBeInTheDocument();
    });
  });

  describe('liveness (R11)', () => {
    it('a moved contentHash swaps the chrome at the next tick', async () => {
      let answer = (): Response => viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION, 'a');
      renderHome({
        system: { VIEW_SETUP: true },
        settings: FAST,
        api: { ...HUB, [CHROME]: () => answer() },
      });
      await screen.findByTestId('setup-home-page');
      expect(screen.getByTestId('view-node-user-menu')).toBeInTheDocument();
      answer = () =>
        viewRender(
          'core.chrome.setup',
          'setup',
          chromeWith((frame) => {
            const slots = slotsOf(frame);
            slots.sidebar = (slots.sidebar ?? []).filter((node) => node.id !== 'user-menu');
          }),
          'b',
        );
      await waitFor(() => expect(screen.queryByTestId('view-node-user-menu')).not.toBeInTheDocument());
      expect(screen.getByTestId('setup-home-page')).toBeInTheDocument();
    });

    it('a 404 after the chrome was open closes the screen', async () => {
      let answer = (): Response => viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION);
      renderHome({
        system: { VIEW_SETUP: true },
        settings: FAST,
        api: { ...HUB, [CHROME]: () => answer() },
      });
      await screen.findByTestId('setup-home-page');
      answer = () => apiError(404, 'VIEW_NOT_FOUND');
      expect(await screen.findByTestId('not-found-page')).toBeInTheDocument();
      expect(screen.queryByTestId('setup-home-page')).not.toBeInTheDocument();
    });

    it('a failed tick mounts the fallback frame, with the page in it', async () => {
      let answer = (): Response => viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION);
      renderHome({
        system: { VIEW_SETUP: true },
        settings: FAST,
        api: { ...HUB, [CHROME]: () => answer() },
      });
      await screen.findByTestId('setup-frame');
      // A 500 closes at once; a 503 keeps the frame while it re-reads (kn-dev spec p2/41 D10).
      answer = () => apiError(500, 'INTERNAL_ERROR');
      // Rechecks can replace the fallback while its page loads. Query the mounted frame on each retry.
      await waitFor(
        () => {
          const frame = screen.getByTestId('setup-fallback-frame');
          expect(within(frame).getByTestId('setup-home-page')).toBeInTheDocument();
        },
        { timeout: 5000 },
      );
    });
  });

  describe('copy', () => {
    it('the data catalog wins over the bundle defaults, and a $message resolves from it', async () => {
      renderHome({
        system: { VIEW_SETUP: true },
        api: { ...HUB, [MESSAGES]: () => messageCatalog({ 'shell.setup.title': 'Administration' }) },
      });
      await screen.findByTestId('setup-home-page');
      // The frame's navigation label is `{"$message": "shell.setup.title"}` in the seed.
      expect(screen.getByRole('navigation', { name: 'Administration' })).toBeInTheDocument();
    });

    it('a missing key renders the key, visibly', async () => {
      renderHome({
        system: { VIEW_SETUP: true },
        api: {
          ...HUB,
          [CHROME]: () =>
            viewRender(
              'core.chrome.setup',
              'setup',
              chromeWith((frame) => {
                frame.props = { navigationLabel: { $message: 'tenant.missing.key' } };
              }),
            ),
        },
      });
      await screen.findByTestId('setup-home-page');
      expect(screen.getByRole('navigation', { name: 'tenant.missing.key' })).toBeInTheDocument();
    });

    it('a failed catalog read shows view-error with Retry, which reads it again', async () => {
      let fail = true;
      const { user } = renderHome({
        system: { VIEW_SETUP: true },
        api: { ...HUB, [MESSAGES]: () => (fail ? apiError(503, 'UNAVAILABLE') : messageCatalog()) },
      });
      expect(await screen.findByTestId('view-error')).toBeInTheDocument();
      expect(screen.queryByTestId('setup-home-page')).not.toBeInTheDocument();
      fail = false;
      await user.click(screen.getByRole('button', { name: 'Retry' }));
      expect(await screen.findByTestId('setup-home-page')).toBeInTheDocument();
    });

    it('a moved messagesVersion reads the catalog again', async () => {
      let text = 'First';
      const harness = renderHome({
        system: { VIEW_SETUP: true },
        messagesVersion: 'one',
        api: { ...HUB, [MESSAGES]: () => messageCatalog({ 'shell.setup.title': text }) },
      });
      const frame = await screen.findByRole('navigation', { name: 'First' });
      const page = await screen.findByTestId('setup-home-page');
      text = 'Second';
      Object.assign(harness.shell, { messagesVersion: 'two' });
      act(() => harness.rerender(harness.tree()));
      // The new copy is drawn on the mounted screen: a page in use keeps its state and typing.
      expect(await screen.findByRole('navigation', { name: 'Second' })).toBe(frame);
      expect(screen.getByTestId('setup-home-page')).toBe(page);
    });
  });

  it('in safe mode reads the package catalog and chrome, never the tenant rows', async () => {
    const { requests } = renderHome({
      system: { VIEW_SETUP: true },
      safeMode: true,
      api: {
        ...HUB,
        'GET /api/ui/safe/views/core.chrome.setup': () =>
          viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION),
        'GET /api/ui/safe/messages': () => messageCatalog(),
      },
    });
    expect(await screen.findByTestId('setup-frame')).toBeInTheDocument();
    const paths = requests.map((request) => request.path);
    expect(paths).toContain('/api/ui/safe/messages');
    expect(paths).toContain('/api/ui/safe/views/core.chrome.setup');
    expect(paths).not.toContain('/api/ui/messages');
    expect(paths.filter((path) => path.startsWith('/api/ui-views/'))).toEqual([]);
  });
});
