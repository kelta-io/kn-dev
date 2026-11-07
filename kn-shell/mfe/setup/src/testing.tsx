// The setup bundle's test harness: the shell's harness (`src/testing/`, the one shell path a
// bundle's tests may import) with the bundle's keys loaded from source, as the loader would load
// them from the build. Never imported by bundle code.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useMessages } from '@kn/shell-api';
import type { ComponentType, ReactNode } from 'react';
import { type BundleKeys, renderShell, renderWithShell, SEED_ROUTES } from '../../../src/testing/shell.tsx';
import exposes from '../exposes.json';
import { SETUP_MESSAGES } from './i18n.ts';

const MODULES: Readonly<Record<string, () => Promise<Readonly<Record<string, unknown>>>>> = {
  'src/SetupChrome.tsx': () => import('./SetupChrome.tsx'),
  'src/core/actions.ts': () => import('./core/actions.ts'),
  'src/blocks/index.ts': () => import('./blocks/index.ts'),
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

/** Renders the signed-in shell at `path` with the setup bundle. */
export function renderSetup(path: string, options: Parameters<typeof renderShell>[1] = {}) {
  return renderShell(path, { bundles: SETUP_BUNDLE, ...options });
}

/** What a test may set of a block's `ViewComponentProps`; the rest gets the runtime's defaults. */
export interface BlockOptions {
  readonly slots?: Readonly<Record<string, ReactNode>>;
  readonly form?: ViewComponentProps['form'];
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
  return (
    <Component
      testId="view-node-n1"
      nodeId="n1"
      storageKey="test/n1"
      props={props}
      slots={options.slots ?? {}}
      on={options.on ?? {}}
      pending={false}
      form={options.form ?? {}}
    />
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
