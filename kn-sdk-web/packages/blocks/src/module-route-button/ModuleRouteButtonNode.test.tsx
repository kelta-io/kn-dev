/** `kn.module-route-button` in a view, through the shared core (kn-dev spec p4/12 C20, p2/46 R25, R44). */
import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { bodyOf, moduleAnswer, moduleHttp } from './coreModules.ts';
import { ModuleRouteButtonNode } from './ModuleRouteButton.tsx';

const MANIFEST = {
  messages: {
    'billing.portal.confirm': 'Open the billing portal?',
    'blocks.moduleRoute.failed': 'The action failed.',
    'module.billing.error.NO-CUSTOMER': 'No billing account yet.',
  },
  moduleRoutes: [
    {
      module: 'billing',
      key: 'portal',
      path: '/portal-sessions',
      methods: ['POST'],
      answer: { kind: 'redirect', hosts: ['billing.example.com'] },
    },
  ],
};

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.module-route-button');
  if (entry === undefined) throw new Error('kn.module-route-button is not compiled');
  return new Map([...base, ['kn.module-route-button', { ...entry, Component: ModuleRouteButtonNode as never }]]);
}

const PROPS = { module: 'billing', route: 'portal', label: 'Billing', type: 'portal-sessions', body: { plan: 'pro' } };

const redirect = (url: string) => moduleAnswer(200, { data: { type: 'redirects', id: 's1', attributes: { url } } });

async function mount(props: Record<string, unknown>, answer = redirect('https://billing.example.com/s/1')) {
  const definition = { nodes: [component('pay', 'kn.module-route-button', props)] };
  const modules = moduleHttp(definition, () => answer);
  const harness = await renderCoreView({
    definition,
    manifest: MANIFEST,
    registry: registry(),
    host: { http: modules.http },
  });
  return { ...harness, calls: modules.calls };
}

describe('kn.module-route-button (view)', () => {
  it('draws nothing for a route the manifest does not list', async () => {
    await mount({ ...PROPS, route: 'refund' });
    expect(screen.queryByTestId('module-route-button')).toBeNull();
  });

  it('posts the body and opens a declared host; the button stays busy', async () => {
    const harness = await mount(PROPS);
    await userEvent.click(await screen.findByTestId('module-route-button'));
    await harness.settle();
    const [post] = harness.calls;
    expect(post?.method).toBe('POST');
    expect(post?.path).toBe('/example/modules/billing/portal-sessions');
    expect(bodyOf(post)).toEqual({ data: { type: 'portal-sessions', attributes: { plan: 'pro' } } });
    expect(post?.headers?.['Idempotency-Key']).toBeTruthy();
    expect(harness.host.openExternal).toHaveBeenCalledWith('https://billing.example.com/s/1', false, true);
    expect(screen.getByTestId('module-route-button')).toBeDisabled();
  });

  it('never opens an undeclared host: the generic failure shows', async () => {
    const harness = await mount(PROPS, redirect('https://evil.example.net/s/1'));
    await userEvent.click(await screen.findByTestId('module-route-button'));
    await harness.settle();
    expect(harness.host.openExternal).not.toHaveBeenCalled();
    expect(screen.getByTestId('module-route-button-error').textContent).toBe('The action failed.');
    expect(screen.getByTestId('module-route-button')).toBeEnabled();
  });

  it("shows the module's message for its code", async () => {
    const harness = await mount(PROPS, moduleAnswer(409, { errors: [{ status: '409', code: 'NO_CUSTOMER' }] }));
    await userEvent.click(await screen.findByTestId('module-route-button'));
    await harness.settle();
    expect(screen.getByTestId('module-route-button-error').textContent).toBe('No billing account yet.');
  });

  it('asks first with confirm: cancel sends nothing, confirm calls', async () => {
    const harness = await mount({ ...PROPS, confirm: 'billing.portal.confirm' });
    await userEvent.click(await screen.findByTestId('module-route-button'));
    await harness.settle();
    expect(await screen.findByText('Open the billing portal?')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await harness.settle();
    await waitFor(() => expect(screen.queryByText('Open the billing portal?')).toBeNull());
    expect(harness.calls).toHaveLength(0);
    await userEvent.click(screen.getByTestId('module-route-button'));
    await harness.settle();
    await userEvent.click(await screen.findByTestId('confirm-dialog-confirm'));
    await harness.settle();
    expect(harness.calls).toHaveLength(1);
    expect(harness.host.openExternal).toHaveBeenCalledTimes(1);
  });
});
