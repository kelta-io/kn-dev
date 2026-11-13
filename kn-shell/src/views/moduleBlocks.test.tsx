// Module keys in views (kn-dev spec p4/08 C10): resolution, lazy load, and a failure that stays
// in its node.
import { createHash } from 'node:crypto';
import { useBlocks } from '@kn/blocks';
import { type AdmittedView, createViewRegistry, ViewRuntime } from '@kn/blocks/view-runtime';
import { ViewBlocks } from '@kn/shell-api/setup';
import { act, screen, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { type BundleManifest, createModuleLoader, type ModuleSurface } from '../boot/bundles.ts';
import { createIsolatedRefs } from '../boot/isolated/refs.ts';
import { RecordDetailPage } from '../pages/blocks.tsx';
import { actionKeysIn, ModuleRecordActions } from '../router/recordActions.tsx';
import type { ModuleHost } from '../shell/context.tsx';
import { SlotItem } from '../slots/slots.tsx';
import { SLUG } from '../testing/fakes.ts';
import { renderWithShell } from '../testing/shell.tsx';
import { type ModuleComponentProps, ModuleViewBlocks, withModuleBlocks } from './moduleBlocks.tsx';

const ORIGIN = window.location.origin;
const FILE_HASH = `sha256-${'B'.repeat(43)}=`;
const SRI = (text: string) => `sha256-${createHash('sha256').update(text).digest('base64')}`;
const HEX = (text: string) => createHash('sha256').update(text).digest('hex');

const SURFACE: ModuleSurface = {
  formatVersion: 1,
  specifiers: { react: { version: '1.0.0', exports: ['useState'] } },
};

const MANIFEST: BundleManifest = {
  name: 'acc-example',
  version: '1.1.0',
  shared: { react: { range: '^1.0', imports: ['useState'] } },
  exposes: {
    'acc-example.plan-card': { kind: 'block', file: 'assets/plan-1.js', export: 'planCard', imports: [] },
    'acc-example.resend': { kind: 'action', file: 'assets/resend-2.js', export: 'resend', imports: [] },
  },
  files: { 'assets/plan-1.js': FILE_HASH, 'assets/resend-2.js': FILE_HASH },
};
const TEXT = JSON.stringify(MANIFEST);

const CONTRACT = {
  version: '1.0.0',
  props: { type: 'object', additionalProperties: false, properties: { plan: { type: 'string', maxLength: 80 } } },
  slots: [],
  events: [],
};

function resource(over: Record<string, unknown> = {}, text = TEXT) {
  return {
    type: 'ui-module-bundles',
    id: '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b',
    attributes: {
      moduleId: 'acc-example',
      version: '1.1.0',
      manifest: `/ui/modules/acc-example/${HEX(text)}/ui-manifest.json`,
      integrity: SRI(text),
      exposes: {
        'acc-example.plan-card': { kind: 'block', contract: CONTRACT },
        'acc-example.resend': { kind: 'action', contract: null },
      },
      ...over,
    },
  };
}

function PlanCard({ testId, props }: ModuleComponentProps): ReactNode {
  return <p data-testid={`${testId}-plan`}>{String(props.plan)}</p>;
}
const RESEND = { key: 'acc-example.resend', labelKey: 'module.acc-example.resend', Dialog: () => null };

/** Answers each new modulepreload link with `load`. */
function preloads(): MutationObserver {
  const observer = new MutationObserver((records) => {
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (node instanceof HTMLLinkElement && node.rel === 'modulepreload') {
          queueMicrotask(() => node.dispatchEvent(new Event('load')));
        }
      }
    }
  });
  observer.observe(document.head, { childList: true });
  return observer;
}

function moduleHost(options: { status?: number; refs?: unknown[] } = {}) {
  const fetchImpl = vi.fn(async () => new Response(TEXT, { status: options.status ?? 200 }));
  const importModule = vi.fn(async (url: string) =>
    url.endsWith('plan-1.js')
      ? { planCard: Object.freeze({ key: 'acc-example.plan-card', kind: 'block', value: PlanCard }) }
      : { resend: Object.freeze({ key: 'acc-example.resend', kind: 'action', value: RESEND }) },
  );
  const loader = createModuleLoader(SURFACE, new Set(), {
    fetch: fetchImpl as unknown as typeof fetch,
    timeoutMs: () => 5_000,
    document,
    origin: ORIGIN,
    importModule: importModule as never,
    digest: async (bytes) => {
      const digest = createHash('sha256').update(new Uint8Array(bytes)).digest();
      return digest.buffer.slice(digest.byteOffset, digest.byteOffset + digest.byteLength);
    },
  });
  loader.setRefs(options.refs ?? [resource()]);
  // The manifest's next read, as the watcher applies it.
  let next: unknown[] | null = null;
  const recheck = vi.fn(async () => {
    if (next !== null) {
      loader.setRefs(next);
    }
  });
  const reload = vi.fn();
  const host: ModuleHost = { loader, recheck, reload };
  return { host, loader, fetchImpl, importModule, recheck, reload, nextRead: (refs: unknown[]) => (next = refs) };
}

const LIMITS = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

const node = (id: string, type: string, props: object = {}, slots: object = {}) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots,
  events: {},
});

function view(nodes: readonly unknown[], area: 'app' | 'setup' = 'app'): AdmittedView {
  return {
    name: 'tenant.sample',
    area,
    contentHash: 'a'.repeat(64),
    definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes } as never,
    limits: LIMITS as never,
    subjectId: 'subject',
    tenantId: 'tenant',
  };
}

function Page({ admitted }: { readonly admitted: AdmittedView }): ReactNode {
  return (
    <ModuleViewBlocks view={admitted}>
      {(registry) => (
        <ViewRuntime
          view={admitted}
          routeParams={{}}
          principalKey="tenant:user"
          setupRoute={admitted.area === 'setup'}
          registry={registry}
        />
      )}
    </ModuleViewBlocks>
  );
}

const HEADING = node('heading', 'kn.page-header', { title: 'Sample view' });
const CARD = node('card', 'acc-example.plan-card', { plan: 'Gold' });

let observer: MutationObserver;
beforeEach(() => {
  document.head.innerHTML = '';
  observer = preloads();
});
afterEach(() => observer.disconnect());

function Probe(): ReactNode {
  return <p data-testid="actions">{Object.keys(useBlocks().recordActions).sort().join(' ')}</p>;
}

function Nothing(): null {
  return null;
}

describe('views/moduleBlocks', () => {
  it("a module block renders from its ref, checked against the ref's contract", async () => {
    const t = moduleHost();
    renderWithShell(<Page admitted={view([HEADING, CARD, node('bad', 'acc-example.plan-card', { size: 'l' })])} />, {
      modules: t.host,
    });
    expect(await screen.findByTestId('view-node-card-plan')).toHaveTextContent('Gold');
    // A prop off the contract is the runtime's invalid placeholder, before any code loads for it.
    expect(screen.getByTestId('view-node-bad-error')).toBeInTheDocument();
    expect(screen.getByText('Sample view')).toBeInTheDocument();
  });

  it('a module key resolves in a setup view and inside a slot', async () => {
    const t = moduleHost();
    renderWithShell(<Page admitted={view([node('page', 'kn.page', {}, { children: [CARD] })], 'setup')} />, {
      modules: t.host,
    });
    expect(await screen.findByTestId('view-node-card-plan')).toHaveTextContent('Gold');
  });

  it("a record detail's module actions join the blocks provider's record actions", async () => {
    const t = moduleHost();
    const detail = node('detail', 'kn.record-detail', {
      collection: 'accounts',
      id: '1',
      actions: ['acc-example.resend', 'core.users.invite'],
    });
    renderWithShell(<ModuleViewBlocks view={view([detail])}>{() => <Probe />}</ModuleViewBlocks>, {
      modules: t.host,
      recordActions: { 'core.users.invite': RESEND },
    });
    await waitFor(() =>
      expect(screen.getByTestId('actions')).toHaveTextContent('acc-example.resend core.users.invite'),
    );
    expect(t.importModule).toHaveBeenCalledTimes(1);
  });

  it('no request before a node needs a module key', async () => {
    const t = moduleHost();
    renderWithShell(<Page admitted={view([HEADING])} />, { modules: t.host });
    expect(await screen.findByText('Sample view')).toBeInTheDocument();
    expect(t.fetchImpl).not.toHaveBeenCalled();
    expect(t.importModule).not.toHaveBeenCalled();
  });

  it('a module key never shadows the compiled table or a first-party bundle key', () => {
    const t = moduleHost();
    const base = createViewRegistry([
      {
        ...CONTRACT,
        key: 'acc-example.plan-card',
        props: CONTRACT.props as never,
        bundle: 'setup',
        Component: Nothing,
      },
    ]);
    const nodes = [HEADING, CARD, node('x', 'kn.unknown'), node('y', 'shell.unknown')];
    const registry = withModuleBlocks(base, nodes, t.host);
    expect(registry.get('acc-example.plan-card')).toBe(base.get('acc-example.plan-card'));
    expect(registry.get('kn.page-header')).toBe(base.get('kn.page-header'));
    // A first-party key the base lacks stays out: the runtime's unsupported placeholder.
    expect(registry.has('kn.unknown')).toBe(false);
    expect(registry.has('shell.unknown')).toBe(false);
  });

  it('a failed module is its node alone: unavailable with Retry, siblings rendered, no reload', async () => {
    const t = moduleHost({ status: 503 });
    renderWithShell(<Page admitted={view([HEADING, CARD])} />, { modules: t.host });
    const status = await screen.findByTestId('view-node-card-module-unavailable');
    expect(status).toHaveAttribute('role', 'status');
    expect(screen.getByTestId('view-node-card-module-retry')).toBeInTheDocument();
    expect(screen.getByText('Sample view')).toBeInTheDocument();
    expect(t.importModule).not.toHaveBeenCalled();
    expect(t.reload).not.toHaveBeenCalled();
  });

  it('Retry re-reads the manifest and, with the same ref, reloads the page once', async () => {
    const t = moduleHost({ status: 503 });
    const { user } = renderWithShell(<Page admitted={view([CARD])} />, { modules: t.host });
    await user.click(await screen.findByTestId('view-node-card-module-retry'));
    await waitFor(() => expect(t.reload).toHaveBeenCalledTimes(1));
    expect(t.recheck).toHaveBeenCalledTimes(1);
  });

  it("Retry's reload goes through the page's unload, so the builder's beforeunload guard asks first", async () => {
    const t = moduleHost({ status: 503 });
    // The browser fires `beforeunload` for a location.reload(); the host's reload is that call.
    const guard = vi.fn((event: Event) => event.preventDefault());
    window.addEventListener('beforeunload', guard);
    t.reload.mockImplementation(() => {
      const event = new Event('beforeunload', { cancelable: true });
      window.dispatchEvent(event);
    });
    const { user } = renderWithShell(<Page admitted={view([CARD])} />, { modules: t.host });
    await user.click(await screen.findByTestId('view-node-card-module-retry'));
    await waitFor(() => expect(guard).toHaveBeenCalledTimes(1));
    window.removeEventListener('beforeunload', guard);
  });

  it('a ref that changed remounts the node with the new ref; a ref that left shows no Retry', async () => {
    const t = moduleHost({ status: 503 });
    const { user } = renderWithShell(<Page admitted={view([CARD])} />, { modules: t.host });
    await screen.findByTestId('view-node-card-module-retry');
    // The next read moves the version: a new ref, a new component, a new load.
    const upgraded = JSON.stringify({ ...MANIFEST, version: '1.2.0' });
    t.fetchImpl.mockImplementation(async () => new Response(upgraded));
    t.nextRead([resource({ version: '1.2.0' }, upgraded)]);
    await user.click(screen.getByTestId('view-node-card-module-retry'));
    expect(await screen.findByTestId('view-node-card-plan')).toHaveTextContent('Gold');
    expect(t.fetchImpl).toHaveBeenCalledTimes(2);
    expect(t.reload).not.toHaveBeenCalled();
    // The ref leaves: the node shows the status, without Retry.
    act(() => t.loader.setRefs([]));
    expect(await screen.findByTestId('view-node-card-module-unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('view-node-card-module-retry')).not.toBeInTheDocument();
  });

  it('a key no ref exposes, of an owner that is not first-party, is unavailable without Retry', async () => {
    const t = moduleHost({ refs: [] });
    renderWithShell(<Page admitted={view([HEADING, node('gone', 'other-module.card', { plan: 'x' })])} />, {
      modules: t.host,
    });
    expect(await screen.findByTestId('view-node-gone-module-unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('view-node-gone-module-retry')).not.toBeInTheDocument();
    expect(screen.getByText('Sample view')).toBeInTheDocument();
    expect(t.fetchImpl).not.toHaveBeenCalled();
  });
});

describe('the module loader reaches every runtime and record page (kn-dev spec p4/08 C10)', () => {
  it("a first-party bundle's view (the builder's preview) resolves module keys through @kn/shell-api/setup", async () => {
    const t = moduleHost();
    const admitted = view([HEADING, CARD], 'setup');
    renderWithShell(
      <ViewBlocks view={admitted}>
        {(registry) => (
          <ViewRuntime view={admitted} routeParams={{}} principalKey="preview:acme" setupRoute registry={registry} />
        )}
      </ViewBlocks>,
      { modules: t.host },
    );
    expect(await screen.findByTestId('view-node-card-plan')).toHaveTextContent('Gold');
  });

  it("the preview's draft names a module action: it joins the provider there too", async () => {
    const t = moduleHost();
    const detail = node('detail', 'kn.record-detail', {
      collection: 'accounts',
      id: '1',
      actions: ['acc-example.resend'],
    });
    renderWithShell(<ViewBlocks view={view([detail], 'setup')}>{() => <Probe />}</ViewBlocks>, { modules: t.host });
    await waitFor(() => expect(screen.getByTestId('actions')).toHaveTextContent('acc-example.resend'));
  });

  it('a record detail route page loads the module actions its actions name', async () => {
    const t = moduleHost();
    renderWithShell(
      <RecordDetailPage
        collection="accounts"
        id="1"
        routes={{ list: 'core.app.records', detail: 'core.app.record' }}
        actions={['acc-example.resend', 'core.users.invite']}
      />,
      { modules: t.host },
    );
    await waitFor(() => expect(t.importModule).toHaveBeenCalledTimes(1));
    expect(t.importModule.mock.calls[0]?.[0]).toMatch(/resend-2\.js$/);
  });

  it("a slot component's params name module actions: they join the provider", async () => {
    const t = moduleHost();
    const row = {
      name: 'tenant.slot.probe',
      area: 'app',
      target: { kind: 'component', ref: 'kn.probe', params: { action: 'acc-example.resend' } },
    };
    renderWithShell(<SlotItem row={row as never} components={{ 'kn.probe': Probe }} />, { modules: t.host });
    await waitFor(() => expect(screen.getByTestId('actions')).toHaveTextContent('acc-example.resend'));
  });

  it('a bundled row or route names its module actions anywhere in its params', async () => {
    expect(actionKeysIn({ actions: ['b.x', 'a.y'], nested: { more: ['b.x', { key: 'c.z' }] }, size: 3 })).toEqual([
      'a.y',
      'b.x',
      'c.z',
    ]);
    const t = moduleHost();
    renderWithShell(
      <ModuleRecordActions source={{ actions: ['acc-example.resend'] }}>
        <Probe />
      </ModuleRecordActions>,
      { modules: t.host },
    );
    await waitFor(() => expect(screen.getByTestId('actions')).toHaveTextContent('acc-example.resend'));
  });
});

describe('isolated keys (kn-dev spec p4/14 C10, C11)', () => {
  const ISOLATED_ORIGIN = 'https://kelta-modules.example';
  const isolatedResource = {
    type: 'ui-isolated-modules',
    id: '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0d',
    attributes: {
      moduleId: 'acc-frame',
      version: '1.0.0',
      name: 'Frame module',
      frames: `${ISOLATED_ORIGIN}/${SLUG}/module-ui/acc-frame/${'c'.repeat(64)}/frames/`,
      exposes: {
        'acc-frame.chart': {
          kind: 'block',
          contract: {
            version: '1.0.0',
            props: { type: 'object', additionalProperties: false, properties: { label: { type: 'string' } } },
            slots: [],
            events: [],
          },
        },
      },
    },
  };

  function isolatedHost() {
    const t = moduleHost();
    const isolated = createIsolatedRefs({
      origin: ORIGIN,
      issuerOrigin: 'https://auth.example',
      slug: SLUG,
      firstParty: new Set(),
    });
    isolated.setRefs([isolatedResource], [resource()]);
    return { ...t, isolated, host: { ...t.host, isolated } as ModuleHost };
  }

  it('an isolated key resolves to the frame element and is checked against its contract', async () => {
    const t = isolatedHost();
    renderWithShell(
      <Page
        admitted={view([
          HEADING,
          node('chart', 'acc-frame.chart', { label: 'Revenue' }),
          node('bad', 'acc-frame.chart', { size: 'l' }),
        ])}
      />,
      { modules: t.host },
    );
    const frame = await screen.findByTestId('view-node-chart-module-frame');
    expect(frame.tagName).toBe('IFRAME');
    expect(frame.getAttribute('sandbox')).toBe('allow-scripts');
    expect(screen.getByTestId('view-node-chart-module-source')).toHaveTextContent(
      'Third-party module · Frame module (acc-frame)',
    );
    expect(screen.getByTestId('view-node-bad-error')).toBeInTheDocument();
  });

  it('no request to the isolated origin from the shell: no fetch, preload or import()', async () => {
    const t = isolatedHost();
    const fetchSpy = vi.spyOn(globalThis, 'fetch');
    renderWithShell(<Page admitted={view([node('chart', 'acc-frame.chart', { label: 'x' })])} />, {
      modules: t.host,
    });
    await screen.findByTestId('view-node-chart-module-frame');
    expect(t.fetchImpl).not.toHaveBeenCalled();
    expect(t.importModule).not.toHaveBeenCalled();
    expect(fetchSpy.mock.calls.some(([input]) => String(input).startsWith(ISOLATED_ORIGIN))).toBe(false);
    expect(document.head.querySelector(`link[href^="${ISOLATED_ORIGIN}"]`)).toBeNull();
  });

  it('a record action key of an isolated module is no record action, and a key it does not expose is unavailable without Retry', async () => {
    const t = isolatedHost();
    const detail = node('detail', 'kn.record-detail', {
      collection: 'accounts',
      id: '1',
      actions: ['acc-frame.chart'],
    });
    renderWithShell(<ModuleViewBlocks view={view([detail])}>{() => <Probe />}</ModuleViewBlocks>, {
      modules: t.host,
    });
    await waitFor(() => expect(screen.getByTestId('actions')).toHaveTextContent(''));
    expect(screen.getByTestId('actions').textContent).not.toContain('acc-frame');
    renderWithShell(<Page admitted={view([node('act', 'acc-frame.resend', {})])} />, { modules: t.host });
    expect(await screen.findByTestId('view-node-act-module-unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('view-node-act-module-retry')).not.toBeInTheDocument();
  });

  it('a module ref and an isolated ref never share a key: the isolated store keeps its own', () => {
    const t = isolatedHost();
    const registry = withModuleBlocks(createViewRegistry(), [CARD, node('chart', 'acc-frame.chart')], t.host);
    expect(registry.get('acc-example.plan-card')?.Component).not.toBe(registry.get('acc-frame.chart')?.Component);
    expect(registry.get('acc-frame.chart')?.slots).toEqual([]);
  });
});
