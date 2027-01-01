import { useEffect } from 'react';

/** Opens a part of a story as a person would, once it is drawn. */
export function useOpened(testId: string): void {
  useEffect(() => {
    const timer = setInterval(() => {
      const found = document.querySelector<HTMLElement>(`[data-testid="${testId}"]`);
      if (found === null) return;
      clearInterval(timer);
      found.focus();
      found.click();
    }, 20);
    return () => clearInterval(timer);
  }, [testId]);
}
