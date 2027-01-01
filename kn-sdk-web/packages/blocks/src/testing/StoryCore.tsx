/**
 * The shared core for stories and tests that draw fixed models: only its pure functions, such as a
 * chart's geometry (kn-dev spec p11/04 R31). Nothing opens a session on it.
 */
import { CoreRuntime, type Host, loadUiCore } from '@kn/ui-core';
import { type ReactNode, useEffect, useState } from 'react';
import { CoreRuntimeContext } from '../view-runtime/runtime.ts';

let loading: Promise<CoreRuntime> | undefined;
let loaded: CoreRuntime | undefined;

/** `bytes` is the WASM itself, for a test; a story fetches the package's. */
export function loadStoryCore(bytes?: Uint8Array): Promise<CoreRuntime> {
  loading ??= loadUiCore([], {}, { now: '2026-03-31T12:00:00Z', renderer: 'web', slug: 'acme' }, bytes).then((core) => {
    loaded = new CoreRuntime({ core, host: {} as Host });
    return loaded;
  });
  return loading;
}

export function StoryCore({ children }: { readonly children: ReactNode }): ReactNode {
  const [core, setCore] = useState(loaded ?? null);
  useEffect(() => {
    if (core === null) void loadStoryCore().then(setCore);
  }, [core]);
  return <CoreRuntimeContext.Provider value={core}>{children}</CoreRuntimeContext.Provider>;
}
