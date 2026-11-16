// An ES module in place of `use-sync-external-store/shim/with-selector` in the setup bundle's build
// (kn-dev spec p3/13 D26). That package is CommonJS and `require`s React; React is a shared package
// the bundle imports from the shell, so the `require` would stay one and throw in the browser.
// zustand's `traditional` store, under `@xyflow/react`, reads it. React 18 and later have
// `useSyncExternalStore`; this adds the selector and its equality check over it. It reads React's
// default export, as zustand does, so the shell's shared React facade needs no new name (B3, B5).
import React from 'react';

interface Last<Selection> {
  hasValue: boolean;
  value: Selection | undefined;
}

export function useSyncExternalStoreWithSelector<Snapshot, Selection>(
  subscribe: (onStoreChange: () => void) => () => void,
  getSnapshot: () => Snapshot,
  getServerSnapshot: undefined | null | (() => Snapshot),
  selector: (snapshot: Snapshot) => Selection,
  isEqual?: (a: Selection, b: Selection) => boolean,
): Selection {
  const last = React.useRef<Last<Selection>>({ hasValue: false, value: undefined }).current;
  const [getSelection, getServerSelection] = React.useMemo(() => {
    let memo: { snapshot: Snapshot; selection: Selection } | null = null;
    const select = (snapshot: Snapshot): Selection => {
      if (memo !== null && Object.is(memo.snapshot, snapshot)) {
        return memo.selection;
      }
      const next = selector(snapshot);
      const previous =
        memo !== null ? { value: memo.selection } : last.hasValue ? { value: last.value as Selection } : null;
      const selection = previous !== null && isEqual?.(previous.value, next) === true ? previous.value : next;
      memo = { snapshot, selection };
      return selection;
    };
    return [
      () => select(getSnapshot()),
      getServerSnapshot === undefined || getServerSnapshot === null ? undefined : () => select(getServerSnapshot()),
    ] as const;
  }, [getSnapshot, getServerSnapshot, selector, isEqual, last]);
  const value = React.useSyncExternalStore(subscribe, getSelection, getServerSelection);
  React.useEffect(() => {
    last.hasValue = true;
    last.value = value;
  }, [last, value]);
  React.useDebugValue(value);
  return value;
}

// zustand reads the CommonJS module's exports object: `import exports from …`.
export default { useSyncExternalStoreWithSelector };
