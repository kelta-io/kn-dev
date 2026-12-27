import type { MouseEvent } from 'react';

/** A click the core handles as `open`; any other is the browser's own (a new tab, a new window). */
export const plainClick = (event: MouseEvent): boolean =>
  event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey;
