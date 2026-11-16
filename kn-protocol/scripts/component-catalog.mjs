// The generated shell catalog is a core record file (spec p2/09).
export function catalogProblems(doc, validate) {
  const problems = []
  if (doc?.collection !== 'components' || !Array.isArray(doc.records) || Object.keys(doc).some((key) => !['collection', 'records'].includes(key))) {
    return ['expected a components record file with only collection and records']
  }
  const keys = new Set()
  let previous
  for (const [index, record] of doc.records.entries()) {
    if (!validate(record)) problems.push(`records[${index}]: ${JSON.stringify(validate.errors)}`)
    const key = record?.key
    if (keys.has(key)) problems.push(`duplicate component key ${key}`)
    if (previous !== undefined && previous > key) problems.push(`component keys are not sorted: ${previous}, ${key}`)
    keys.add(key)
    previous = key
  }
  return problems
}
