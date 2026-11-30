/**
 * Roving focus over a row or column of buttons (kn-dev spec p2/44 R12, R17, R29): the next
 * index for a key, or null when the key is not one the pattern uses. Left and Right mirror in
 * right-to-left text.
 */
export function rovingIndex(
  key: string,
  index: number,
  count: number,
  axis: 'horizontal' | 'vertical',
  rtl = false,
): number | null {
  if (count === 0) return null;
  const forward = axis === 'horizontal' ? (rtl ? 'ArrowLeft' : 'ArrowRight') : 'ArrowDown';
  const back = axis === 'horizontal' ? (rtl ? 'ArrowRight' : 'ArrowLeft') : 'ArrowUp';
  switch (key) {
    case forward:
      return (index + 1) % count;
    case back:
      return (index - 1 + count) % count;
    case 'Home':
      return 0;
    case 'End':
      return count - 1;
    default:
      return null;
  }
}
