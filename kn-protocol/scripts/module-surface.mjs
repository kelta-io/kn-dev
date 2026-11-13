// The module surface's rules beyond its JSON Schema (kn-dev spec p4/08 C12, Annex A): keys and
// names are sorted by code point, and a change against `main` raises the specifier's contract
// version: an added name needs a higher minor (or major), a removed name a higher major, and a
// version never goes down. validate.mjs runs them on ui/module-surface.json against
// origin/main's copy; module-surface.test.mjs pins each rule.

/** The file, relative to the repo root. */
export const FILE = 'ui/module-surface.json'

function semver(version) {
  return version.split('.').map(Number)
}

function compare(a, b) {
  const [x, y] = [semver(a), semver(b)]
  for (let i = 0; i < 3; i += 1) {
    if (x[i] !== y[i]) return x[i] - y[i]
  }
  return 0
}

const byCodePoint = (a, b) => (a < b ? -1 : a > b ? 1 : 0)

function isSorted(list) {
  return list.every((item, i) => i === 0 || byCodePoint(list[i - 1], item) < 0)
}

/** Every problem of `doc` (already schema-valid), and of its change from `base` (main's copy, or null). */
export function surfaceProblems(doc, base = null) {
  const problems = []
  const specifiers = Object.keys(doc.specifiers)
  if (!isSorted(specifiers)) problems.push('specifiers are not sorted by code point')
  for (const [specifier, entry] of Object.entries(doc.specifiers)) {
    if (!isSorted(entry.exports)) problems.push(`${specifier}: exports are not sorted by code point`)
  }
  if (base === null) return problems
  for (const [specifier, before] of Object.entries(base.specifiers)) {
    const after = doc.specifiers[specifier]
    if (after === undefined) {
      problems.push(`${specifier}: removed from the surface; a specifier stays once a module may import it`)
      continue
    }
    const order = compare(after.version, before.version)
    if (order < 0) {
      problems.push(`${specifier}: version ${after.version} is lower than main's ${before.version}`)
      continue
    }
    const now = new Set(after.exports)
    const was = new Set(before.exports)
    const removed = before.exports.filter((name) => !now.has(name))
    const added = after.exports.filter((name) => !was.has(name))
    const [major, minor] = semver(after.version)
    const [baseMajor, baseMinor] = semver(before.version)
    if (removed.length > 0 && major <= baseMajor) {
      problems.push(`${specifier}: ${removed.join(', ')} removed; a removed name needs a higher major than ${before.version}`)
    } else if (added.length > 0 && major === baseMajor && minor <= baseMinor) {
      problems.push(`${specifier}: ${added.join(', ')} added; an added name needs a higher minor than ${before.version}`)
    }
  }
  for (const [specifier, entry] of Object.entries(doc.specifiers)) {
    if (base.specifiers[specifier] === undefined && entry.version !== '1.0.0') {
      problems.push(`${specifier}: a new specifier starts at 1.0.0, not ${entry.version}`)
    }
  }
  return problems
}
