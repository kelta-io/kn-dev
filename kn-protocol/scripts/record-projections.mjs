// A collection schema describes configuration input. Record reads also include null for an
// unset optional attribute (SDK generator G4); the manifest uses this generated read projection.
export function recordAttributes(source, id) {
  const required = new Set(source.required ?? [])
  return {
    $schema: 'https://json-schema.org/draft/2020-12/schema',
    $id: id,
    title: `${source.title ?? source['x-kn-type']} record attributes`,
    description: `Generated from ${source.$id} by scripts/generate-protocol-types.mjs; do not edit.`,
    type: 'object',
    additionalProperties: false,
    required: [...required],
    properties: Object.fromEntries(Object.entries(source.properties ?? {}).map(([name, schema]) =>
      [name, required.has(name) ? schema : { anyOf: [schema, { type: 'null' }] }])),
  }
}
