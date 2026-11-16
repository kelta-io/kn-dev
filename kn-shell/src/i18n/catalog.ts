// The data catalog's document (kn-dev spec p2/41 → Copy → Delivery): `GET /api/ui/messages`, a
// `ui-message-catalogs` singleton of the caller's locale. Boot reads it with the other signed-in
// loads, so the app's copy is there at the first render; the setup host reads it again with its
// chrome (`pages/SetupHost.tsx`).
import type { Messages } from '@kn/ui';

const isRecord = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** A message's text: a string, or a plural map with `other`, every form a string. */
function isMessage(value: unknown): value is Messages[string] {
  return (
    typeof value === 'string' ||
    (isRecord(value) &&
      typeof value.other === 'string' &&
      Object.values(value).every((form) => typeof form === 'string'))
  );
}

/**
 * The `ui-message-catalogs` document's messages; null when the document is not one. A malformed
 * entry is dropped alone, so one bad row never stops the catalog.
 */
export function readMessageCatalog(document: unknown): Messages | null {
  const data = isRecord(document) ? document.data : undefined;
  if (!isRecord(data) || data.type !== 'ui-message-catalogs' || !isRecord(data.attributes)) {
    return null;
  }
  const { messages } = data.attributes;
  if (!isRecord(messages)) {
    return null;
  }
  return Object.fromEntries(
    Object.entries(messages).filter((entry): entry is [string, Messages[string]] => isMessage(entry[1])),
  );
}
