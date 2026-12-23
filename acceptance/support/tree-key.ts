/** p2/20's key spelling, for the short ASCII keys the cases make (a path is `<type>/k~<encoded key>.json`). */
export function encodeKey(key: string): string {
  let caseMask = 0n;
  let letter = 0n;
  const name = Array.from(Buffer.from(key, 'utf8'))
    .map((byte) => {
      const c = String.fromCharCode(byte);
      if (/[A-Za-z]/.test(c)) {
        if (/[A-Z]/.test(c)) caseMask |= 1n << letter;
        letter += 1n;
      }
      return /[A-Za-z0-9_.-]/.test(c) ? c : `%${byte.toString(16).toUpperCase().padStart(2, '0')}`;
    })
    .join('');
  return caseMask === 0n ? name : `${name}~${caseMask.toString(16)}`;
}
