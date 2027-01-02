#!/usr/bin/env node
// Generates packages/protocol/src/index.ts, the `@kn/protocol` TypeScript types, from the
// contracts (spec p1/11 §7; agent guide rule 9: TS types are generated from kn-protocol).
//
//   node scripts/generate-protocol-types.mjs           # writes the file
//   node scripts/generate-protocol-types.mjs --check   # fails when either file is stale
//
// It also writes generated/type-names.json: each listed schema file's `$id` → its exported type
// name (kn-dev spec p2/10 G3). `@kn/sdk`'s generator types a collection schema's `$ref` to one of
// these `$id`s by that name, and anything else as `JsonValue`.
//
// A small converter for the JSON Schema subset the contracts use: type (and type lists), const,
// enum, properties/required, additionalProperties, items, oneOf/anyOf (a union), allOf (an
// intersection) and $ref. Keywords that only constrain values (pattern, format, min*, max*, not,
// if/then) are left to the validators. Every root in TYPES below becomes an exported type, and so
// does every `$defs` entry of a root that is a schema file (`<Root><Def>`). A $ref to a named
// target uses its name; any other $ref inside the listed documents is inlined; a $ref to a file
// that is not listed (except generated record projections) is typed `unknown`.

import { readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import YAML from 'yaml'
import { recordAttributes } from './record-projections.mjs'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const OUT = join(root, 'packages/protocol/src/index.ts')
const NAMES_OUT = join(root, 'generated/type-names.json')

// Keep wire projections generated from the same config schemas the SDK consumes.
for (const name of ['list-views', 'ui-menus', 'ui-routes', 'ui-setup-categories', 'ui-slot-assignments', 'ui-views']) {
  const source = JSON.parse(readFileSync(join(root, `schemas/config/types/${name}.v1.schema.json`), 'utf8'))
  const file = `schemas/ui/generated/${name}-attributes.v1.schema.json`
  const text = JSON.stringify(recordAttributes(source, `https://schemas.kelta.io/kn-protocol/${file}`), null, 2) + '\n'
  if (process.argv.includes('--check')) {
    if (readFileSync(join(root, file), 'utf8') !== text) {
      throw new Error(`${file} is stale; run npm run generate`)
    }
  } else writeFileSync(join(root, file), text)
}

/** Exported types: name, source file, JSON pointer into it ('' = the whole file). */
const TYPES = [
  ['ConfigExport', 'schemas/config/config-export.v1.schema.json', ''],
  ['BundleManifest', 'schemas/config/bundle.v1.schema.json', '/$defs/Manifest'],
  ['BundleSeedFile', 'schemas/config/bundle.v1.schema.json', '/$defs/SeedFile'],
  ['BundleSeedRecord', 'schemas/config/bundle.v1.schema.json', '/$defs/SeedRecord'],
  ['BundleRequest', 'schemas/config/bundle.v1.schema.json', '/$defs/BundleRequest'],
  ['ConfigTypeName', 'schemas/config/config-graph.v1.schema.json', '/$defs/typeName'],
  ['ConfigNaturalKey', 'schemas/config/config-graph.v1.schema.json', '/$defs/key'],
  ['ConfigProvenance', 'schemas/config/config-graph.v1.schema.json', '/$defs/provenance'],
  ['ConfigFieldChange', 'schemas/config/config-field-change.v1.schema.json', ''],
  ['ConfigItemReset', 'schemas/config/config-item-reset.v1.schema.json', ''],
  ['PackagedConfigItem', 'schemas/config/packaged-config-item.v1.schema.json', ''],
  ['ConfigReload', 'schemas/events/config-reload.v1.schema.json', ''],
  ['IdentityWorkReference', 'schemas/identity/work-reference.v1.schema.json', ''],
  ['UserInvitation', 'schemas/identity/delivery-command.v1.schema.json', '/$defs/invitationRequest'],
  ['AdminPasswordReset', 'schemas/identity/delivery-command.v1.schema.json', '/$defs/resetRequest'],
  ['IdentityDeliveryCommand', 'schemas/identity/delivery-command.v1.schema.json', ''],
  ['UserDeliveryWork', 'schemas/identity/user-delivery-work.v1.schema.json', ''],
  ['IdentitySecurity', 'schemas/internal/identity-security.v1.schema.json', ''],
  ['IdentityInvitationRequested', 'schemas/events/identity-invitation-requested.v1.schema.json', ''],
  ['IdentityDeliveryRequested', 'schemas/events/identity-delivery-requested.v1.schema.json', ''],
  ['UiRouteTarget', 'schemas/ui/ui-route-target.v1.schema.json', ''],
  ['UiMenuItems', 'schemas/ui/ui-menu-items.v1.schema.json', ''],
  ['ListViewColumns', 'schemas/ui/list-view-columns.v1.schema.json', ''],
  ['ListViewFilters', 'schemas/ui/list-view-filters.v1.schema.json', ''],
  ['RelativeValue', 'schemas/ui/relative-value.v1.schema.json', ''],
  ['ListViewSort', 'schemas/ui/list-view-sort.v1.schema.json', ''],
  ['ListViewModes', 'schemas/ui/list-view-modes.v1.schema.json', ''],
  ['UiThemeTokens', 'schemas/ui/ui-theme-tokens.v1.schema.json', ''],
  ['UiThemeLogo', 'schemas/ui/ui-theme-logo.v1.schema.json', ''],
  ['RichTextDocument', 'schemas/ui/rich-text.v1.schema.json', ''],
  ['ShellConfig', 'schemas/ui/shell-config.v1.schema.json', ''],
  // The UI core's boundary (kn-dev spec p2/46 R20): what @kn/ui-core's driver and renderers read.
  ['RenderTree', 'schemas/ui/render-tree.v1.schema.json', ''],
  ['RenderPatch', 'schemas/ui/render-patch.v1.schema.json', ''],
  ['CoreInput', 'schemas/ui/core-input.v1.schema.json', ''],
  ['CoreEffect', 'schemas/ui/core-effect.v1.schema.json', ''],
  ['CliManifest', 'schemas/cli/manifest.v1.schema.json', ''],
  ['CliConfig', 'schemas/cli/config.v1.schema.json', ''],
  ['UiManifest', 'schemas/ui/ui-manifest.v1.schema.json', ''],
  ['UiMessageCatalog', 'schemas/ui/ui-message-catalog.v1.schema.json', ''],
  ['UiSafeEntry', 'schemas/ui/ui-safe-entry.v1.schema.json', ''],
  ['ViewDefinition', 'schemas/ui/view.v1.schema.json', ''],
  ['ViewModuleRouteSource', 'schemas/ui/view.v1.schema.json', '/$defs/moduleRouteSource'],
  ['PresignedUpload', 'schemas/ui/presigned-upload.v1.schema.json', ''],
  ['PresignedUploadLink', 'schemas/ui/presigned-upload.v1.schema.json', '/$defs/upload'],
  ['DocumentTemplate', 'schemas/documents/document-template.v1.schema.json', ''],
  ['FormTemplate', 'schemas/documents/form-template.v1.schema.json', ''],
  ['FormLayout', 'schemas/documents/form-template.v1.schema.json', '/$defs/layout'],
  ['MessageBody', 'schemas/notify/message-body.v1.schema.json', ''],
  ['MessageTemplate', 'schemas/notify/message-template.v1.schema.json', ''],
  ['ViewRenderDocument', 'schemas/ui/view-render.v1.schema.json', ''],
  ['ViewRenderMeta', 'schemas/ui/view-render.v1.schema.json', '/$defs/meta'],
  ['ViewEffectiveLimits', 'schemas/ui/view-render.v1.schema.json', '/$defs/effectiveLimits'],
  ['ViewDiagnostic', 'schemas/ui/view-validation.v1.schema.json', '/$defs/diagnostic'],
  ['UiBundleManifest', 'schemas/ui/ui-bundle-manifest.v1.schema.json', ''],
  ['ModuleManifest', 'schemas/module/manifest.v2.schema.json', ''],
  ['ModuleVersion', 'schemas/module/module-version.v1.schema.json', ''],
  ['ModuleRoutesFile', 'schemas/module/module-routes.v1.schema.json', ''],
  ['TenantModule', 'schemas/modules/tenant-module.v1.schema.json', ''],
  ['TenantModulePlan', 'schemas/modules/tenant-module-plan.v1.schema.json', ''],
  ['TenantModuleApply', 'schemas/modules/tenant-module-apply.v1.schema.json', ''],
  ['LifecycleNotice', 'schemas/modules/lifecycle-notice.v1.schema.json', ''],
  ['ComponentDescriptor', 'schemas/ui/component.v1.schema.json', ''],
  ['CollectionSchema', 'schemas/metadata/collection-schema.v1.schema.json', ''],
  ['PicklistOptions', 'schemas/metadata/picklist-options.v1.schema.json', ''],
  ['ValueFormat', 'schemas/ui/value-format.v1.schema.json', ''],
  ['FieldDisplay', 'schemas/metadata/field-display.v1.schema.json', ''],
  ['FormulaDefinition', 'schemas/metadata/formula.v1.schema.json', ''],
  ['RollupDefinition', 'schemas/metadata/rollup.v1.schema.json', ''],
  ['AutoNumberDefinition', 'schemas/metadata/auto-number.v1.schema.json', ''],
  ['FormulaDiagnostic', 'schemas/metadata/formula-diagnostic.v1.schema.json', ''],
  ['FormulaEnvironment', 'schemas/metadata/formula-environment.v1.schema.json', ''],
  ['FormulaCheckRequest', 'schemas/core/formula-check.v1.schema.json', ''],
  ['FormulaCheckResponse', 'schemas/core/formula-check.v1.schema.json', '/$defs/response'],
  ['ReportDefinition', 'schemas/reporting/report.v1.schema.json', ''],
  ['ReportCheckRequest', 'schemas/reporting/report-check.v1.schema.json', ''],
  ['ReportCheckResponse', 'schemas/reporting/report-check.v1.schema.json', '/$defs/response'],
  ['ReportPreviewRequest', 'schemas/reporting/report-preview.v1.schema.json', ''],
  ['ReportPreviewResponse', 'schemas/reporting/report-preview.v1.schema.json', '/$defs/response'],
  ['ReportResult', 'schemas/reporting/report-result.v1.schema.json', ''],
  ['ReportOptions', 'schemas/reporting/report-options.v1.schema.json', ''],
  ['ReportSource', 'schemas/reporting/report-source.v1.schema.json', ''],
  ['ReportSourceList', 'schemas/reporting/report-source-list.v1.schema.json', ''],
  ['ReportVersion', 'schemas/reporting/report-version.v1.schema.json', ''],
  ['ReportDraftRequest', 'schemas/reporting/report-draft.v1.schema.json', ''],
  ['ReportDraftResponse', 'schemas/reporting/report-draft.v1.schema.json', '/$defs/response'],
  ['ReportSummary', 'schemas/reporting/report-summary.v1.schema.json', ''],
  ['ReportFileRequest', 'schemas/reporting/report-file.v1.schema.json', ''],
  ['ReportFileResponse', 'schemas/reporting/report-file.v1.schema.json', '/$defs/response'],
  ['ReportPaperPreviewRequest', 'schemas/reporting/report-paper-preview.v1.schema.json', ''],
  ['ReportPaperPreviewResponse', 'schemas/reporting/report-paper-preview.v1.schema.json', '/$defs/response'],
  ['ReportScheduleRequest', 'schemas/reporting/report-schedule.v1.schema.json', ''],
  ['ReportSchedulePatch', 'schemas/reporting/report-schedule.v1.schema.json', '/$defs/patch'],
  ['ReportScheduleResponse', 'schemas/reporting/report-schedule.v1.schema.json', '/$defs/response'],
  ['ReportScheduleList', 'schemas/reporting/report-schedule.v1.schema.json', '/$defs/list'],
  ['ReportSchedulePreviewRequest', 'schemas/reporting/report-schedule-preview.v1.schema.json', ''],
  ['ReportSchedulePreviewResponse', 'schemas/reporting/report-schedule-preview.v1.schema.json', '/$defs/response'],
  ['ReportScheduleRunRequest', 'schemas/reporting/report-schedule-run.v1.schema.json', ''],
  ['ReportScheduleRunResponse', 'schemas/reporting/report-schedule-run.v1.schema.json', '/$defs/response'],
  ['ReportScheduleRunList', 'schemas/reporting/report-schedule-run.v1.schema.json', '/$defs/list'],
  ['ReportDeliveryList', 'schemas/reporting/report-delivery.v1.schema.json', ''],
  ['ReportSubscriptionList', 'schemas/reporting/report-subscription.v1.schema.json', '/$defs/list'],
  ['ReportScheduleRegistrationList', 'schemas/reporting/report-schedule-registration.v1.schema.json', ''],
  ['ReportDriversRequest', 'schemas/reporting/report-drivers.v1.schema.json', ''],
  ['ReportDriversResponse', 'schemas/reporting/report-drivers.v1.schema.json', '/$defs/response'],
  ['JsonApiDocument', 'schemas/jsonapi/document.schema.json', ''],
  ['ErrorDocument', 'schemas/jsonapi/error-document.schema.json', ''],
  ['Principal', 'schemas/core/principal.v1.schema.json', ''],
  ['PrincipalPermissions', 'schemas/core/principal-permissions.v1.schema.json', ''],
  ['Permission', 'schemas/authz/permission.v1.schema.json', ''],
  ['Profile', 'schemas/authz/profile.v1.schema.json', ''],
  ['ProfileSystemPermission', 'schemas/authz/profile-system-permission.v1.schema.json', ''],
  ['ProfileObjectPermission', 'schemas/authz/profile-object-permission.v1.schema.json', ''],
  ['ProfileFieldPermission', 'schemas/authz/profile-field-permission.v1.schema.json', ''],
  ['EffectiveSetting', 'schemas/settings/effective-setting.v1.schema.json', ''],
  ['QuotaUsage', 'schemas/settings/quota-usage.v1.schema.json', ''],
  ['Tier', 'schemas/settings/tier.v1.schema.json', ''],
  ['EffectiveSettingList', 'openapi/core/settings.yaml', '/components/schemas/EffectiveSettingList'],
  ['AdminSettingValue', 'schemas/settings/admin-setting-value.v1.schema.json', ''],
  ['OwnSettingValue', 'schemas/settings/own-setting-value.v1.schema.json', ''],
  ['RecordResource', 'openapi/core/records.yaml', '/components/schemas/resource'],
  ['RecordRelationship', 'openapi/core/records.yaml', '/components/schemas/relationship'],
  ['RecordIdentifier', 'openapi/core/records.yaml', '/components/schemas/resource-identifier'],
  ['RecordDocument', 'openapi/core/records.yaml', '/components/schemas/single-document'],
  ['RecordListDocument', 'openapi/core/records.yaml', '/components/schemas/list-document'],
  ['RecordListMeta', 'openapi/core/records.yaml', '/components/schemas/list-meta'],
  ['RecordListLinks', 'openapi/core/records.yaml', '/components/schemas/list-links'],
  ['FilterOperator', 'openapi/core/records.yaml', '/components/schemas/filter-operator'],
  ['RealtimeClientMessage', 'schemas/realtime/realtime-client-message.v1.schema.json', ''],
  ['RealtimeServerMessage', 'schemas/realtime/realtime-server-message.v1.schema.json', ''],
  ['PersonalAccessToken', 'schemas/core/personal-access-token.v1.schema.json', ''],
  ['SearchHit', 'schemas/core/search-hit.v1.schema.json', ''],
  ['SearchIndex', 'schemas/core/search-index.v1.schema.json', ''],
  ['SearchReindex', 'schemas/core/search-reindex.v1.schema.json', ''],
  [
    'ClaimLinkDocument',
    'openapi/identity/admin.yaml',
    '/paths/~1{slug}~1claim-links/post/responses/201/content/application~1vnd.api+json/schema',
  ],
]

// Each key's model (kn-dev spec p2/46 R25): `RenderModel<Key>` from `schemas/ui/render-models/`.
for (const name of readdirSync(join(root, 'schemas/ui/render-models')).sort()) {
  const key = name.replace(/\.v1\.schema\.json$/, '').replace(/^kn\./, '')
  const pascal = key.replace(/(^|[-.])([a-z])/g, (_, __, letter) => letter.toUpperCase())
  TYPES.push([`RenderModel${pascal}`, `schemas/ui/render-models/${name}`, ''])
}

const documents = new Map()
function load(file) {
  if (!documents.has(file)) {
    const text = readFileSync(join(root, file), 'utf8')
    documents.set(file, file.endsWith('.json') ? JSON.parse(text) : YAML.parse(text))
  }
  return documents.get(file)
}

function resolvePointer(doc, pointer) {
  let node = doc
  for (const raw of pointer.split('/').slice(1)) {
    const part = raw.replace(/~1/g, '/').replace(/~0/g, '~')
    if (node === null || typeof node !== 'object' || !(part in node)) {
      throw new Error(`pointer ${pointer} does not resolve`)
    }
    node = node[part]
  }
  return node
}

const pascal = (key) =>
  key
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join('')

// (file, pointer) → exported name: the listed roots, then each schema file's $defs.
const names = new Map()
const keyOf = (file, pointer) => `${file}#${pointer}`
for (const [name, file, pointer] of TYPES) {
  names.set(keyOf(file, pointer), name)
}
for (const [name, file, pointer] of TYPES) {
  if (pointer !== '') continue
  for (const def of Object.keys(load(file).$defs ?? {})) {
    names.set(keyOf(file, `/$defs/${def}`), `${name}${pascal(def)}`)
  }
}

const identifier = /^[A-Za-z_$][A-Za-z0-9_$]*$/
const propertyKey = (key) => (identifier.test(key) ? key : JSON.stringify(key))
const literal = (value) => JSON.stringify(value)

function comment(text, indent) {
  if (typeof text !== 'string' || text.trim() === '') return ''
  const lines = text.trim().replace(/\*\//g, '*\\/').split('\n')
  if (lines.length === 1) return `${indent}/** ${lines[0]} */\n`
  return `${indent}/**\n${lines.map((line) => `${indent} * ${line}`.trimEnd()).join('\n')}\n${indent} */\n`
}

/** The target of a $ref met in `file`: [file, pointer]. */
function target(file, ref) {
  const [path, fragment = ''] = ref.split('#')
  const prefix = 'https://schemas.kelta.io/kn-protocol/'
  const targetFile = path.startsWith(prefix) ? path.slice(prefix.length)
    : /^https?:/.test(path) ? path
    : path === '' ? file : relative(root, resolve(dirname(join(root, file)), path))
  return [targetFile, fragment]
}

function isListed(file) {
  return TYPES.some(([, listed]) => listed === file)
}

const wrap = (type) => (/[|&]/.test(type) ? `(${type})` : type)

function convert(schema, file, indent) {
  if (schema === true || schema === undefined) return 'unknown'
  if (schema === false) return 'never'
  if (schema.$ref !== undefined) {
    const [targetFile, pointer] = target(file, schema.$ref)
    const name = names.get(keyOf(targetFile, pointer))
    if (name !== undefined) return name
    if (!isListed(targetFile) && !targetFile.startsWith('schemas/config/types/') && !targetFile.startsWith('schemas/ui/generated/')) return 'unknown'
    return convert(resolvePointer(load(targetFile), pointer), targetFile, indent)
  }
  const parts = []
  if (schema.const !== undefined) parts.push(literal(schema.const))
  else if (Array.isArray(schema.enum)) parts.push(schema.enum.map(literal).join(' | '))
  else {
    const structural = structuralType(schema, file, indent)
    if (structural !== null) parts.push(structural)
  }
  for (const keyword of ['oneOf', 'anyOf']) {
    if (Array.isArray(schema[keyword])) {
      parts.push(wrap(schema[keyword].map((s) => convert(s, file, indent)).join(' | ')))
    }
  }
  if (Array.isArray(schema.allOf)) {
    // A member with no type of its own (an `if`/`then` condition) adds nothing to the intersection.
    parts.push(...schema.allOf.map((s) => convert(s, file, indent)).filter((t) => t !== 'unknown').map(wrap))
  }
  if (parts.length === 0) return 'unknown'
  return parts.join(' & ')
}

function structuralType(schema, file, indent) {
  const types = Array.isArray(schema.type) ? schema.type : schema.type === undefined ? [] : [schema.type]
  const hasObjectShape = schema.properties !== undefined || schema.additionalProperties !== undefined
  const hasItems = schema.items !== undefined
  if (types.length === 0) {
    if (hasObjectShape) return objectType(schema, file, indent)
    if (hasItems) return `${wrap(convert(schema.items, file, indent))}[]`
    return null
  }
  return types
    .map((type) => {
      switch (type) {
        case 'string':
          return 'string'
        case 'integer':
        case 'number':
          return 'number'
        case 'boolean':
          return 'boolean'
        case 'null':
          return 'null'
        case 'array':
          return `${wrap(convert(schema.items, file, indent))}[]`
        case 'object':
          return objectType(schema, file, indent)
        default:
          throw new Error(`unknown type ${type} in ${file}`)
      }
    })
    .join(' | ')
}

function objectType(schema, file, indent) {
  const properties = Object.entries(schema.properties ?? {})
  const additional = schema.additionalProperties
  if (properties.length === 0) {
    if (additional === false) return 'Record<string, never>'
    if (additional === undefined || additional === true) return 'Record<string, unknown>'
    return `{ [key: string]: ${convert(additional, file, indent)} }`
  }
  const required = new Set(schema.required ?? [])
  const inner = `${indent}  `
  let body = '{\n'
  for (const [key, property] of properties) {
    body += comment(property?.description, inner)
    body += `${inner}${propertyKey(key)}${required.has(key) ? '' : '?'}: ${convert(property, file, inner)};\n`
  }
  if (additional !== false) body += `${inner}[key: string]: unknown;\n`
  return `${body}${indent}}`
}

let output =
  '// Generated by kn-protocol scripts/generate-protocol-types.mjs from the contracts. Do not edit.\n' +
  '// Regenerate with `npm run generate`; `npm run check` fails when this file is stale.\n'
const emitted = [...names.entries()].map(([key, name]) => {
  const [file, pointer] = key.split('#')
  return { name, file, pointer }
})
for (const { name, file, pointer } of emitted) {
  const schema = pointer === '' ? load(file) : resolvePointer(load(file), pointer)
  const source = pointer === '' ? file : `${file}#${pointer}`
  const doc = [schema.title, schema.description].filter((part) => typeof part === 'string').join('\n\n')
  output += `\n${comment(`${doc}${doc === '' ? '' : '\n\n'}Source: \`${source}\`.`, '')}`
  // A definition that is only a $ref to another named type is an alias of it.
  const alias =
    typeof schema.$ref === 'string' && Object.keys(schema).every((key) => ['$ref', 'description', 'title'].includes(key))
      ? names.get(keyOf(...target(file, schema.$ref)))
      : undefined
  const body = alias !== undefined && alias !== name ? alias : convert({ ...schema, $ref: undefined }, file, '')
  output += `export type ${name} = ${body};\n`
}

// `$id` → type name, sorted by `$id` (code point), for @kn/sdk's generator (spec p2/10 G3).
const typeNames = {}
for (const [name, file, pointer] of [...TYPES].sort((a, b) => {
  const ia = load(a[1]).$id ?? ''
  const ib = load(b[1]).$id ?? ''
  return ia < ib ? -1 : ia > ib ? 1 : 0
})) {
  const id = pointer === '' ? load(file).$id : undefined
  if (typeof id === 'string') typeNames[id] = name
}
const namesOutput = `${JSON.stringify(typeNames, null, 2)}\n`

const outputs = [
  [OUT, output, `${emitted.length} types`],
  [NAMES_OUT, namesOutput, `${Object.keys(typeNames).length} names`],
]
if (process.argv.includes('--check')) {
  let stale = false
  for (const [file, text, count] of outputs) {
    let current = ''
    try {
      current = readFileSync(file, 'utf8')
    } catch {
      current = ''
    }
    if (current !== text) {
      console.error(`FAIL ${relative(root, file)} is stale: run npm run generate`)
      stale = true
    } else {
      console.log(`ok: ${relative(root, file)} is current (${count})`)
    }
  }
  if (stale) process.exit(1)
} else {
  for (const [file, text, count] of outputs) {
    writeFileSync(file, text)
    console.log(`wrote ${relative(root, file)} (${count})`)
  }
}
