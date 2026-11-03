// A published type is a self-contained compound document. Register its declared embedded
// resources first: Ajv otherwise follows a recursive resource's root $ref back through the
// container's JSON pointer indefinitely. Only bytes inside this document participate.
export function compileStandalone(ajv, schema) {
  for (const resource of Object.values(schema.$defs ?? {})) {
    if (resource !== null && typeof resource === 'object' && typeof resource.$id === 'string') {
      ajv.addSchema(resource)
    }
  }
  return ajv.compile(schema)
}
