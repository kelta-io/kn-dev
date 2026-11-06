/** Register only resources embedded by the authoritative compound document. No network
 * resolution or substitute schema: recursive embedded $id resources must be registered before
 * Ajv compiles a reference back to their own root. Mirrors Protocol's standalone compiler. */
export function registerEmbeddedResources(
  ajv: { addSchema(schema: object): unknown },
  schema: Record<string, unknown>,
): void {
  const defs = schema.$defs;
  if (defs === null || typeof defs !== 'object' || Array.isArray(defs)) return;
  for (const resource of Object.values(defs)) {
    if (resource !== null && typeof resource === 'object' && !Array.isArray(resource) &&
        typeof resource.$id === 'string') ajv.addSchema(resource);
  }
}
