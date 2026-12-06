/**
 * Roving focus in `kn.icon-picker`'s grid (WAI-ARIA grid pattern): the next cell for a key, or
 * null when the key is not one the grid uses. The arrows stop at the grid's edges; Home and End go
 * to the row's ends, and with Ctrl (or Cmd) to the grid's.
 */
export function gridIndex(key: string, index: number, count: number, columns: number, toGrid = false): number | null {
  if (count === 0) return null;
  const rowStart = index - (index % columns);
  switch (key) {
    case 'ArrowRight':
      return Math.min(index + 1, count - 1);
    case 'ArrowLeft':
      return Math.max(index - 1, 0);
    case 'ArrowDown':
      return index + columns < count ? index + columns : index;
    case 'ArrowUp':
      return index - columns >= 0 ? index - columns : index;
    case 'Home':
      return toGrid ? 0 : rowStart;
    case 'End':
      return toGrid ? count - 1 : Math.min(rowStart + columns - 1, count - 1);
    default:
      return null;
  }
}
