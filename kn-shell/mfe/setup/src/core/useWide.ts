// Whether the window has room for two panes: the shell frame's own width for a sidebar (1024 px).
import { useSyncExternalStore } from 'react';

const NARROW = '(max-width: 1023.98px)';

function subscribe(notify: () => void): () => void {
  const query = window.matchMedia(NARROW);
  query.addEventListener('change', notify);
  return () => query.removeEventListener('change', notify);
}

export const useWide = (): boolean => useSyncExternalStore(subscribe, () => !window.matchMedia(NARROW).matches);
