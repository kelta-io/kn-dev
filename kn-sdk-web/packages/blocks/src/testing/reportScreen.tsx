/** One part of the report builder over a store whose clock the test moves. */
import { act } from '@testing-library/react';
import type { ReactNode } from 'react';
import { BuilderProvider } from '../report-builder/context.tsx';
import type { BuilderPort } from '../report-builder/port.ts';
import { BuilderStore } from '../report-builder/store.ts';
import type { Report } from '../report-builder/types.ts';
import { renderBlock } from './render.tsx';
import { FakeTimers, fakePort, fakeStorage, loadedOf, START, settle } from './reportBuilder.ts';

export async function renderPart(
  ui: ReactNode,
  report: Report = START,
  change: Partial<BuilderPort> = {},
  around: Parameters<typeof renderBlock>[1] = {},
) {
  const timers = new FakeTimers();
  const store = new BuilderStore({
    port: fakePort({ load: async () => loadedOf(report), ...change }),
    timers,
    storage: fakeStorage(),
    user: 'u1',
    text: (key, params) => (params === undefined ? key : `${key} ${JSON.stringify(params)}`),
  });
  await store.open('rpt_1');
  await settle();
  const view = renderBlock(<BuilderProvider value={store}>{ui}</BuilderProvider>, around);
  const pass = (ms: number): Promise<void> => act(() => timers.pass(ms));
  return { ...view, store, pass };
}
