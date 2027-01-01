/** What the builder's parts share: the store and its words (kn-dev spec p11/04). */
import { createTranslate, type Translate, useLocale, useMessages, useT } from '@kn/ui';
import { createContext, useContext, useMemo, useSyncExternalStore } from 'react';
import { reportBuilderMessages } from './ReportBuilder.messages.ts';
import type { BuilderStore } from './store.ts';

const StoreContext = createContext<BuilderStore | null>(null);
export const BuilderProvider = StoreContext.Provider;

export function useStore(): BuilderStore {
  const store = useContext(StoreContext);
  if (store === null) throw new Error('useStore: no report builder above this part');
  return store;
}

/** The store, read again after each change. */
export function useBuilder(): BuilderStore {
  const store = useStore();
  const read = (): unknown => store.state;
  useSyncExternalStore(store.subscribe, read, read);
  return store;
}

/** The builder's own words load with it; a workspace's wording of a key comes first. */
export function useBuilderT(): Translate {
  const translate = useT();
  const messages = useMessages();
  const locale = useLocale();
  return useMemo(() => {
    const own = createTranslate(reportBuilderMessages, locale);
    return (key, vars) => (Object.hasOwn(messages, key) ? translate(key, vars) : own(key, vars));
  }, [translate, messages, locale]);
}
