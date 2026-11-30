// The setup bundle's test harness: the shell's harness (`src/testing/`, the one shell path a
// bundle's tests may import) with the bundle's keys loaded from source, as the loader would load
// them from the build. Never imported by bundle code.
import { memoryDrafts, type ViewComponentProps, ViewDraftContext } from '@kn/blocks/view-runtime';
import { useMessages } from '@kn/shell-api/setup';
import { configure } from '@testing-library/react';
import { type ComponentType, type ReactNode, useState } from 'react';
import { beforeAll } from 'vitest';
import {
  type BundleKeys,
  messageCatalog,
  renderShell,
  renderWithShell,
  SEED_ROUTES,
  viewRender,
} from '../../../src/testing/shell.tsx';
import chromeFixture from '../../../test/fixtures/ui-views-chrome.json';
import exposes from '../exposes.json';
import { SETUP_MESSAGES } from './i18n.ts';

const MODULES: Readonly<Record<string, () => Promise<Readonly<Record<string, unknown>>>>> = {
  'src/SetupChrome.tsx': () => import('./SetupChrome.tsx'),
  'src/core/actions.ts': () => import('./core/actions.ts'),
  'src/blocks/index.ts': () => import('./blocks/index.ts'),
  'src/chrome/index.ts': () => import('./chrome/index.ts'),
};

type Expose = {
  readonly kind: 'chrome' | 'action' | 'block';
  readonly entry: string;
  readonly export: string;
};
const EXPOSES: Readonly<Record<string, Expose>> = exposes as Record<string, Expose>;

/** The setup bundle's keys, loaded from source. */
export const SETUP_BUNDLE: BundleKeys = {
  kindOf: (key) => (Object.hasOwn(EXPOSES, key) ? EXPOSES[key]?.kind : undefined),
  load: async (key) => {
    const expose = EXPOSES[key];
    const load = expose === undefined ? undefined : MODULES[expose.entry];
    if (expose === undefined || load === undefined) {
      throw new Error(`the setup bundle does not expose ${key}`);
    }
    return (await load())[expose.export];
  },
};

// The host and the chrome's blocks are lazy chunks: load them once per file, so a test's waits
// measure the page, not the first import. A setup screen waits for the host's two reads and its
// blocks before the page: give the queries room on a loaded runner.
configure({ asyncUtilTimeout: 3_000 });
beforeAll(async () => {
  await Promise.all([import('../../../src/pages/SetupHost.tsx'), import('./chrome/index.ts')]);
});

/** kn-core's seeded setup chrome view (kn-dev spec p2/41), as the fixture copies it. */
export const SETUP_CHROME_DEFINITION: unknown = chromeFixture.records[0]?.definition;

/** The setup host's reads: the seeded chrome view and an empty data catalog. A test's own win. */
export const SETUP_HOST_API = {
  'GET /api/ui-views/core.chrome.setup/render': () => viewRender('core.chrome.setup', 'setup', SETUP_CHROME_DEFINITION),
  'GET /api/ui/messages': () => messageCatalog(),
};

/** Renders the signed-in shell at `path` with the setup bundle and its host's reads. */
export function renderSetup(path: string, options: Parameters<typeof renderShell>[1] = {}) {
  return renderShell(path, { bundles: SETUP_BUNDLE, ...options, api: { ...SETUP_HOST_API, ...options.api } });
}

/** What a test may set of a block's `ViewComponentProps`; the rest gets the runtime's defaults. */
export interface BlockOptions {
  readonly slots?: Readonly<Record<string, ReactNode>>;
  /** The draft the host keeps for the node (`kn.collection-wizard`). */
  readonly draft?: Readonly<Record<string, unknown>>;
  readonly on?: ViewComponentProps['on'];
}

function BlockHost({
  Component,
  props,
  options,
}: {
  readonly Component: ComponentType<ViewComponentProps>;
  readonly props: Readonly<Record<string, unknown>>;
  readonly options: BlockOptions;
}): ReactNode {
  // The loader adds a block's messages to the catalog when it loads the block.
  useMessages(SETUP_MESSAGES);
  const [drafts] = useState(() => {
    const port = memoryDrafts();
    if (options.draft !== undefined) port.write('n1', options.draft);
    return port;
  });
  return (
    <ViewDraftContext.Provider value={drafts}>
      <Component
        testId="view-node-n1"
        nodeId="n1"
        slotIds={{}}
        dispatch={() => undefined}
        props={props}
        slots={options.slots ?? {}}
        on={options.on ?? {}}
        pending={false}
      />
    </ViewDraftContext.Provider>
  );
}

/** Renders one setup block as a view node, with the shell's providers. */
export function renderBlock(
  Component: ComponentType<ViewComponentProps>,
  props: Readonly<Record<string, unknown>>,
  options: Parameters<typeof renderWithShell>[1] & BlockOptions = {},
) {
  return renderWithShell(<BlockHost Component={Component} props={props} options={options} />, options);
}

/** Renders any setup part with the shell's providers and the bundle's messages. */
export function renderPart(ui: ReactNode, options: Parameters<typeof renderWithShell>[1] = {}) {
  return renderWithShell(<WithMessages>{ui}</WithMessages>, options);
}

function WithMessages({ children }: { readonly children: ReactNode }): ReactNode {
  useMessages(SETUP_MESSAGES);
  return children;
}

const SCREEN = 'test.screen';

/** The seeded row whose path matches `path`, a static path before a parameterized one. */
function rowAt(rows: typeof SEED_ROUTES, path: string) {
  const matches = (pattern: string): boolean => new RegExp(`^${pattern.replace(/:[A-Za-z]+/g, '[^/]+')}$`).test(path);
  return rows.find((row) => row.path === path) ?? rows.find((row) => row.path.includes(':') && matches(row.path));
}

/**
 * Renders the signed-in shell at `path` with `screen` as that route's page, its path parameters
 * bound as props: the blocks of a seeded setup view, routed, so a test sees navigation.
 */
export function renderScreen(
  path: string,
  screen: (props: Readonly<Record<string, unknown>>) => ReactNode,
  options: Parameters<typeof renderShell>[1] = {},
) {
  const rows = options.rows ?? SEED_ROUTES;
  const at = rowAt(rows, path);
  if (at === undefined) {
    throw new Error(`no seeded route matches ${path}`);
  }
  const params = Object.fromEntries([...at.path.matchAll(/:([A-Za-z]+)/g)].map(([, name]) => [name, { $route: name }]));
  const Screen = (props: Readonly<Record<string, unknown>>): ReactNode => <WithMessages>{screen(props)}</WithMessages>;
  return renderSetup(path, {
    ...options,
    rows: rows.map((row) => (row === at ? { ...row, target: { kind: 'component', ref: SCREEN, params } } : row)),
    registry: { [SCREEN]: () => Promise.resolve(Screen) },
  });
}
