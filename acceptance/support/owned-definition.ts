/** Positive setup only: never use this barrier for visibility or denial assertions. */
export interface DefinitionReply { readonly status: number; readonly body: Record<string, unknown> }
const object = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value);

/** An authenticated GET of the exact definition just created, bounded to five seconds total.
 * Only its transient unavailable/not-yet-published responses are retried, including fail-closed 403 during an authz rebuild.
 * The caller must have just received 201 for these owned metadata writes as this client.
 * Every expected UUID and name must match. No writes or record-route authorization are retried.
 */
export async function waitForOwnedDefinition(
  get: (path: string, timeout: number) => Promise<DefinitionReply>,
  collection: { readonly id: string; readonly name: string },
  fields: Readonly<Record<string, string>> = {},
): Promise<void> {
  const deadline = Date.now() + 5000;
  let streak = 0;
  while (Date.now() < deadline) {
    const reply = await get(`/api/collection-definitions/${encodeURIComponent(collection.name)}?include=collection,fieldRecords`, Math.max(1, deadline - Date.now()));
    if (![200, 403, 404, 503].includes(reply.status)) throw new Error(`owned definition ${collection.name}: unexpected HTTP ${reply.status}`);
    const data = reply.body.data;
    const relationships = object(data) && object(data.relationships) ? data.relationships : {};
    const link = object(relationships.collection) ? relationships.collection.data : undefined;
    const included = Array.isArray(reply.body.included) ? reply.body.included.filter(object) : [];
    const matches = reply.status === 200 && object(data) && data.type === 'collection-definitions' && data.id === collection.name
      && object(link) && link.type === 'collections' && link.id === collection.id
      && included.some(row => row.type === 'collections' && row.id === collection.id && object(row.attributes) && row.attributes.name === collection.name)
      && Object.entries(fields).every(([name, id]) => included.some(row => row.type === 'fields' && row.id === id && object(row.attributes) && row.attributes.name === name));
    streak = matches ? streak + 1 : 0;
    if (streak === 2 && Date.now() <= deadline) return;
    const remaining = deadline - Date.now();
    if (remaining > 0) await new Promise(resolve => setTimeout(resolve, Math.min(100, remaining)));
  }
  throw new Error(`owned definition ${collection.name}: not converged within 5000 ms`);
}
