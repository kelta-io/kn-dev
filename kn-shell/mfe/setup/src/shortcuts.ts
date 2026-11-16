// The setup hub's browser-local shortcuts (spec p1/11 → Setup hub; R26, C7): pinned and recently
// visited entries, by route name, at most 8 each, in `localStorage` `kelta:setup:pinned` and
// `kelta:setup:recent`. The setup chrome records a visit (spec p2/09a → The split).

/** Reads a storage key; a storage that throws (disabled, quota) reads as empty. */
function readKey(storage: Storage, key: string): string | null {
  try {
    return storage.getItem(key);
  } catch {
    return null;
  }
}

function writeKey(storage: Storage, key: string, value: string): void {
  try {
    storage.setItem(key, value);
  } catch {
    // A storage that refuses writes keeps no shortcut; nothing else to do.
  }
}

export const SETUP_PINNED_KEY = 'kelta:setup:pinned';
export const SETUP_RECENT_KEY = 'kelta:setup:recent';
export const MAX_SHORTCUTS = 8;

export function readShortcuts(storage: Storage, key: string): string[] {
  const raw = readKey(storage, key);
  if (raw === null) {
    return [];
  }
  try {
    const value: unknown = JSON.parse(raw);
    return Array.isArray(value)
      ? [...new Set(value.filter((name): name is string => typeof name === 'string'))].slice(0, MAX_SHORTCUTS)
      : [];
  } catch {
    return [];
  }
}

function write(storage: Storage, key: string, names: readonly string[]): string[] {
  const kept = names.slice(0, MAX_SHORTCUTS);
  writeKey(storage, key, JSON.stringify(kept));
  return kept;
}

/** Pins or unpins `name`; a new pin goes first. Returns the pinned names. */
export function togglePinned(storage: Storage, name: string): string[] {
  const pinned = readShortcuts(storage, SETUP_PINNED_KEY);
  return write(
    storage,
    SETUP_PINNED_KEY,
    pinned.includes(name) ? pinned.filter((other) => other !== name) : [name, ...pinned],
  );
}

/** Moves `name` to the front of the recently visited entries. */
export function recordSetupVisit(storage: Storage, name: string): string[] {
  return write(storage, SETUP_RECENT_KEY, [
    name,
    ...readShortcuts(storage, SETUP_RECENT_KEY).filter((n) => n !== name),
  ]);
}
