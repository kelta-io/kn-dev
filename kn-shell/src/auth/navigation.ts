/** How the shell leaves or rewrites the current page; a port so tests see every move. */
export interface PageNavigation {
  /** A full page load (a new history entry). */
  assign(url: string): void;
  /** A full page load replacing the current entry. */
  replace(url: string): void;
  /** Rewrites the URL without a load (the callback drops `code` and `state`). */
  replaceUrl(url: string): void;
}

export const browserNavigation: PageNavigation = {
  assign: (url) => window.location.assign(url),
  replace: (url) => window.location.replace(url),
  replaceUrl: (url) => window.history.replaceState(null, '', url),
};
