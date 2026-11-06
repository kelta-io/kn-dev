/** Follow a real next link only within the immutable tenant audit query. No network or side effects. */
export function nextAuditPage(link: string, original: URL, current: URL, number: number): URL {
  const next = new URL(link, current);
  if (next.origin !== original.origin || next.pathname !== original.pathname || next.username || next.password || next.hash) {
    throw new Error('audit pagination escaped exact target resource');
  }
  const identity = (url: URL) => [...url.searchParams.entries()]
    .filter(([key]) => key !== 'page[number]')
    .sort((a, b) => JSON.stringify(a).localeCompare(JSON.stringify(b)));
  if (JSON.stringify(identity(next)) !== JSON.stringify(identity(original))) {
    throw new Error('audit next link changed immutable query');
  }
  const pages = next.searchParams.getAll('page[number]');
  if (pages.length !== 1 || !/^[1-9][0-9]*$/.test(pages[0]) || !Number.isSafeInteger(Number(pages[0])) || Number(pages[0]) !== number + 1) {
    throw new Error('audit next link skipped/repeated/rewrote its page number');
  }
  return next;
}
