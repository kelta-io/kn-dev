/**
 * Field rules the blocks share (spec p1/11 → Page components): which fields show, which are
 * editable, the display value of a record, and the conversion between a field's JSON value
 * and its control's value.
 */
import {
  type CollectionSchema,
  type CollectionSchemaField,
  fieldValue,
  type JsonApiResource,
  type PrincipalPermissions,
} from '@kn/sdk';
import type { FieldTypeEntry } from '@kn/sdk/react';
import type { Translate } from '@kn/ui';
import { decimalWireValue } from './decimal.ts';
import { documentOf, isEmptyDocument } from './richText.ts';

/** The four audit attributes every user collection serves (spec p1/08 R7). */
export const AUDIT_FIELDS: readonly string[] = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'];

export function isAuditField(field: CollectionSchemaField): boolean {
  return AUDIT_FIELDS.includes(field.name);
}

export function fieldLabel(field: CollectionSchemaField): string {
  return field.displayName ?? field.name;
}

export function collectionLabel(schema: CollectionSchema): string {
  return schema.displayName ?? schema.name;
}

export function isRecordId(value: unknown): boolean {
  return typeof value === 'string' && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(value);
}

/** Prefer the display field, then the collection label when no human-readable value exists. */
export function displayValue(record: JsonApiResource, schema: CollectionSchema | undefined): string {
  const field = schema?.displayField;
  const value = field == null ? undefined : fieldValue(record, field);
  if (value != null && value !== '' && !isRecordId(value)) {
    return String(value);
  }
  return schema === undefined ? 'Record' : collectionLabel(schema);
}

/**
 * The title of a list chip or card: a calendar item, a gallery card, a kanban card (spec p2/28
 * R21, Craig 2026-11-23). A collection with no display field names each record by its id, so
 * chips differ; otherwise it is `displayValue` (an empty value still falls back to the label).
 */
export function chipTitle(record: JsonApiResource, schema: CollectionSchema | undefined): string {
  return schema !== undefined && schema.displayField == null ? record.id : displayValue(record, schema);
}

export interface ObjectPermission {
  readonly canCreate: boolean;
  readonly canRead: boolean;
  readonly canEdit: boolean;
  readonly canDelete: boolean;
}

const ALL_ALLOWED: ObjectPermission = { canCreate: true, canRead: true, canEdit: true, canDelete: true };

/** A collection missing from `objectPermissions` is all-allowed (spec p1/06 R27). */
export function objectPermission(permissions: PrincipalPermissions, collection: string): ObjectPermission {
  return permissions.objectPermissions[collection] ?? ALL_ALLOWED;
}

/**
 * A field missing from `fieldPermissions` is `VISIBLE` (spec p1/06 R27). This and the helpers below
 * are hints for the form: kn-core enforces field security (spec p2/24), so a field shown as editable
 * can still answer `403`, and `READ_ONLY` includes restrictions derived from what a hook reads. A
 * write sends only the changed attributes: a supplied system-maintained value is `400`, an equal
 * one too.
 */
export function fieldVisibility(
  permissions: PrincipalPermissions,
  collection: string,
  field: string,
): 'VISIBLE' | 'READ_ONLY' | 'HIDDEN' {
  return permissions.fieldPermissions[collection]?.[field] ?? 'VISIBLE';
}

/** Every field the caller may see, in definition order, audit fields last. */
export function visibleFields(schema: CollectionSchema, permissions: PrincipalPermissions): CollectionSchemaField[] {
  const shown = schema.fields.filter((field) => fieldVisibility(permissions, schema.name, field.name) !== 'HIDDEN');
  return [...shown.filter((field) => !isAuditField(field)), ...shown.filter(isAuditField)];
}

/** The visible fields that have a value to show: a write-only field is never served (spec p2/21 R6). */
export function readableFields(schema: CollectionSchema, permissions: PrincipalPermissions): CollectionSchemaField[] {
  return visibleFields(schema, permissions).filter((field) => field.writeOnly !== true);
}

/**
 * A derived field the user cannot edit (kn-dev spec p8/16 R20): its served `derive` is an object
 * whose `editable` is not true (a caller who may not read a source is served `{editable}` alone,
 * R18). The server fills it, so no form sends it.
 */
export function isDerivedFixed(field: CollectionSchemaField): boolean {
  return typeof field.derive === 'object' && field.derive !== null && field.derive.editable !== true;
}

/**
 * Whether the caller may change the field: not system-maintained, not computed, not a derived
 * field the user cannot edit, not on a read-only collection, not `READ_ONLY` for the caller, and
 * on an existing record not immutable.
 */
export function isEditable(
  field: CollectionSchemaField,
  schema: CollectionSchema,
  permissions: PrincipalPermissions,
  mode: 'create' | 'update',
): boolean {
  return (
    !field.systemMaintained &&
    !field.computed &&
    !isDerivedFixed(field) &&
    !field.readOnly &&
    !schema.readOnly &&
    !(mode === 'update' && field.immutable) &&
    fieldVisibility(permissions, schema.name, field.name) === 'VISIBLE'
  );
}

/** Query support comes from the current descriptor, never a field-type key. */
export function isQueryable(field: CollectionSchemaField | undefined, operator?: string): boolean {
  return (
    !field?.computed &&
    (field?.operators === undefined ||
      (operator === undefined ? field.operators.length > 0 : field.operators.some((value) => value.name === operator)))
  );
}
export function isSortable(field: CollectionSchemaField | undefined): boolean {
  return (
    field !== undefined &&
    isQueryable(field) &&
    !field?.operators?.some((operator) => operator.operand === 'string-array')
  );
}

/** Columns of a list: `params.columns`, else the display field and up to seven others, without audit fields. */
export function listColumns(
  schema: CollectionSchema,
  permissions: PrincipalPermissions,
  columns: readonly string[] | undefined,
): CollectionSchemaField[] {
  const visible = readableFields(schema, permissions);
  if (columns !== undefined) {
    return columns.flatMap((name) => visible.filter((field) => field.name === name));
  }
  const display = visible.find((field) => field.name === schema.displayField);
  const others = visible.filter((field) => field !== display && !isAuditField(field));
  return [...(display === undefined ? [] : [display]), ...others].slice(0, 8);
}

/** The renderer keys (spec p1/11 → Field controls and values; spec p2/05 → UI contract). */
export const RENDERERS = [
  'picklist',
  'multi_picklist',
  'text',
  'textarea',
  'integer',
  'number',
  'checkbox',
  'date',
  'datetime',
  'json',
  'reference',
  'money',
  'percent',
  'phone',
  'email',
  'url',
  'rich_text',
  'geolocation',
] as const;
export type Renderer = (typeof RENDERERS)[number];

export function isRenderer(value: string | null | undefined): value is Renderer {
  return (RENDERERS as readonly (string | null | undefined)[]).includes(value);
}

/**
 * The inputs of a control with several, each as text: `money` holds its `amount` and its
 * `currency` (the one wire object, spec p10/03 R33); `geolocation` holds `latitude` and `longitude`.
 */
export type ControlParts = Readonly<Record<string, string>>;

/**
 * What a control holds: text for most renderers, a boolean for `checkbox`, an id or null for
 * `reference`, parts for `money` and `geolocation`.
 */
export type ControlValue = string | boolean | null | readonly string[] | ControlParts;

/** The part of a `money` control holding the amount. */
export const AMOUNT = 'amount';
/** The part of a `money` control holding the currency's code. */
export const CURRENCY = 'currency';

/** One row of the served `currencies` collection (spec p10/03 R10): the exponent is the digits after the point. */
export interface CurrencyRow {
  readonly code: string;
  readonly exponent: number;
  readonly name?: string | undefined;
  readonly symbol?: string | undefined;
  readonly active?: boolean | undefined;
}

/** A `money` field's `money.currency` rule (spec p10/03 R2): fixed code, or variable with optional `allowed`. */
export interface MoneyRule {
  readonly fixed: string | null;
  readonly allowed: readonly string[];
}

export function moneyRule(field: CollectionSchemaField): MoneyRule {
  const money = (field as { readonly money?: { readonly currency?: Record<string, unknown> } }).money;
  const currency = money?.currency;
  const allowed = Array.isArray(currency?.allowed)
    ? currency.allowed.filter((code): code is string => typeof code === 'string')
    : [];
  return { fixed: currency?.mode === 'fixed' && typeof currency.code === 'string' ? currency.code : null, allowed };
}

/** The currencies a `money` control offers: the fixed code, else the active rows narrowed by `allowed`. */
export function moneyChoices(field: CollectionSchemaField, rows: readonly CurrencyRow[]): readonly CurrencyRow[] {
  const rule = moneyRule(field);
  if (rule.fixed !== null) {
    return rows.filter((row) => row.code === rule.fixed);
  }
  return rows.filter((row) => row.active !== false && (rule.allowed.length === 0 || rule.allowed.includes(row.code)));
}

/** The exponent of a currency code among the served rows. */
export function exponentOf(rows: readonly CurrencyRow[], code: string): number | undefined {
  return rows.find((row) => row.code === code)?.exponent;
}

/** The digits after the point of an amount's text (`"12.50"` is 2, `"1200"` is 0). */
export function fractionDigits(amount: string): number {
  const at = amount.indexOf('.');
  return at < 0 ? 0 : amount.length - at - 1;
}

const AMOUNT_TEXT = /^-?[0-9]+(\.[0-9]+)?$/;

/**
 * `amount` with exactly `exponent` fraction digits, or null when a non-zero digit lies beyond
 * them (spec p10/03 R6: exact, never rounded); extra zero digits are the same value; `-0` is `0`.
 */
export function amountAt(amount: string, exponent: number): string | null {
  const [whole = '', fraction = ''] = amount.split('.');
  if (/[1-9]/.test(fraction.slice(exponent))) {
    return null;
  }
  const kept = fraction.slice(0, exponent).padEnd(exponent, '0');
  const text = exponent === 0 ? whole : `${whole}.${kept}`;
  return /^[-0.]*$/.test(text) ? text.replace(/^-/, '') : text;
}

/** The code a `money` control shows: the fixed one, else the typed one. */
export function moneyCode(field: CollectionSchemaField, parts: ControlParts): string {
  return moneyRule(field).fixed ?? (parts[CURRENCY] ?? '').trim();
}

export function isControlParts(value: ControlValue | undefined): value is ControlParts {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** The attribute a companion is served as (spec p2/05 → Companion contract). */
export function companionAttribute(field: CollectionSchemaField, suffix: string): string {
  return `${field.name}_${suffix}`;
}

/** A record's companion values for a field: suffix → the served attribute `<field>_<suffix>`. */
export function companionValues(
  field: CollectionSchemaField,
  suffixes: readonly string[],
  attributes: Readonly<Record<string, unknown>> | undefined,
): Record<string, unknown> {
  return Object.fromEntries(suffixes.map((suffix) => [suffix, attributes?.[companionAttribute(field, suffix)]]));
}

/** A geolocation value (spec p2/05 R8), or null. */
export function geoPoint(value: unknown): { readonly latitude: number; readonly longitude: number } | null {
  if (typeof value !== 'object' || value === null) {
    return null;
  }
  const { latitude, longitude } = value as Record<string, unknown>;
  return typeof latitude === 'number' && typeof longitude === 'number' ? { latitude, longitude } : null;
}

function asText(value: unknown): string {
  return value === null || value === undefined ? '' : String(value);
}

function pad(value: number): string {
  return String(value).padStart(2, '0');
}

/** An RFC 3339 instant as a `datetime-local` value in the browser's time zone. */
function toLocalDateTime(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) {
    return '';
  }
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/**
 * A field's JSON value as its control's value; `companions` (suffix → value, `companionValues`)
 * fill the companion parts some tenant types carry (a `money` value is one object, no companions).
 */
export function toControlValue(
  renderer: Renderer,
  value: unknown,
  _companions: Readonly<Record<string, unknown>> = {},
): ControlValue {
  switch (renderer) {
    case 'multi_picklist':
      return Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : [];
    case 'money': {
      const money = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {};
      return { [AMOUNT]: asText(money.amount), [CURRENCY]: asText(money.currency) };
    }
    case 'geolocation': {
      const point = geoPoint(value);
      return { latitude: asText(point?.latitude), longitude: asText(point?.longitude) };
    }
    case 'checkbox':
      return value === true;
    case 'reference':
      return typeof value === 'string' && value !== '' ? value : null;
    case 'datetime':
      return typeof value === 'string' ? toLocalDateTime(value) : '';
    case 'json':
      return value === null || value === undefined ? '' : JSON.stringify(value, null, 2);
    case 'rich_text': {
      // The control holds the document's JSON text (ops/ui-portability R32); empty is ''.
      const document = documentOf(value);
      return isEmptyDocument(document) ? '' : JSON.stringify(document);
    }
    default:
      return value === null || value === undefined ? '' : String(value);
  }
}

export type Converted =
  | {
      readonly ok: true;
      readonly value: unknown;
      /** Companion attributes to write with the field (`<field>_<suffix>` → value). */
      readonly companions?: Readonly<Record<string, unknown>>;
    }
  | { readonly ok: false; readonly error: string };

const CURRENCY_CODE = /^[A-Z]{3}$/;

/**
 * A control's value as the field's JSON value, with the client checks of the field definition
 * (required, length, pattern, range). The server stays the judge (spec p1/11 → Record form).
 */
export function fromControlValue(
  field: CollectionSchemaField,
  renderer: Renderer,
  control: ControlValue,
  t: Translate,
  storageType?: FieldTypeEntry['storageType'],
  currencies: readonly CurrencyRow[] = [],
): Converted {
  const label = fieldLabel(field);
  const fail = (key: string, vars: Readonly<Record<string, string | number>> = {}): Converted => ({
    ok: false,
    error: t(key, { field: label, ...vars }),
  });
  if (renderer === 'multi_picklist') {
    const values = Array.isArray(control) ? control : [];
    return field.required && values.length === 0 ? fail('blocks.check.required') : { ok: true, value: values };
  }
  if (renderer === 'checkbox') {
    return { ok: true, value: control === true };
  }
  const range = (number: number): Converted | null => {
    if (field.minimum !== undefined && number < field.minimum) {
      return fail('blocks.check.minimum', { value: field.minimum });
    }
    if (field.maximum !== undefined && number > field.maximum) {
      return fail('blocks.check.maximum', { value: field.maximum });
    }
    return null;
  };
  if (isControlParts(control)) {
    if (renderer === 'money') {
      // The wire object (spec p10/03 R4): the amount exact to the currency's exponent, a fixed
      // field's code taken. The server's checks (R6) stay authoritative.
      const amount = (control[AMOUNT] ?? '').trim();
      if (amount === '') {
        return field.required ? fail('blocks.check.required') : { ok: true, value: null };
      }
      if (!AMOUNT_TEXT.test(amount)) {
        return fail('blocks.check.number');
      }
      const code = moneyCode(field, control);
      const rule = moneyRule(field);
      if (
        !CURRENCY_CODE.test(code) ||
        (rule.fixed === null && rule.allowed.length > 0 && !rule.allowed.includes(code))
      ) {
        return fail('blocks.check.currencyCode');
      }
      const exponent = exponentOf(currencies, code);
      const exact = exponent === undefined ? amount : amountAt(amount, exponent);
      if (exact === null) {
        return fail('blocks.check.moneyScale', { digits: exponent ?? 0 });
      }
      return { ok: true, value: { amount: exact, currency: code } };
    }
    const latitude = (control.latitude ?? '').trim();
    const longitude = (control.longitude ?? '').trim();
    if (latitude === '' && longitude === '') {
      return field.required ? fail('blocks.check.required') : { ok: true, value: null };
    }
    const lat = Number(latitude);
    const lng = Number(longitude);
    if (latitude === '' || longitude === '' || !Number.isFinite(lat) || !Number.isFinite(lng)) {
      return fail('blocks.check.geolocation');
    }
    if (lat < -90 || lat > 90) {
      return fail('blocks.check.latitude');
    }
    if (lng < -180 || lng > 180) {
      return fail('blocks.check.longitude');
    }
    return { ok: true, value: { latitude: lat, longitude: lng } };
  }
  if (renderer === 'rich_text') {
    // A rich-text-v1 document, never HTML (ops/ui-portability R32); an empty one is no value.
    const document = documentOf(typeof control === 'string' ? control : null);
    if (isEmptyDocument(document)) {
      return field.required ? fail('blocks.check.required') : { ok: true, value: null };
    }
    return { ok: true, value: document };
  }
  if (control === null || control === false || (typeof control === 'string' && control.trim() === '')) {
    return field.required ? fail('blocks.check.required') : { ok: true, value: null };
  }
  const text = String(control);
  switch (renderer) {
    case 'integer':
    case 'number':
    case 'percent': {
      const number = Number(text.trim());
      if (!Number.isFinite(number)) {
        return fail('blocks.check.number');
      }
      if (renderer === 'integer' && !Number.isInteger(number)) {
        return fail('blocks.check.integer');
      }
      return (
        range(number) ?? { ok: true, value: storageType === 'decimal' ? decimalWireValue(text.trim(), number) : number }
      );
    }
    case 'datetime': {
      const date = new Date(text);
      return Number.isNaN(date.getTime()) ? fail('blocks.check.datetime') : { ok: true, value: date.toISOString() };
    }
    case 'json':
      try {
        return { ok: true, value: JSON.parse(text) as unknown };
      } catch {
        return fail('blocks.check.json');
      }
    case 'reference':
    case 'date':
      return { ok: true, value: text };
    default: {
      const length = [...text].length;
      if (field.minLength !== undefined && length < field.minLength) {
        return fail('blocks.check.minLength', { count: field.minLength });
      }
      if (field.maxLength !== undefined && length > field.maxLength) {
        return fail('blocks.check.maxLength', { count: field.maxLength });
      }
      if (field.pattern !== undefined && !matchesPattern(field.pattern, text)) {
        return fail('blocks.check.pattern');
      }
      return { ok: true, value: text };
    }
  }
}

/** The server's pattern syntax is fancy-regex; one JavaScript cannot compile is left to the server. */
function matchesPattern(pattern: string, text: string): boolean {
  try {
    return new RegExp(`^(?:${pattern})$`, 'u').test(text);
  } catch {
    return true;
  }
}

/**
 * The field to focus after a failed save (kn-dev spec ops/ui-portability R19): the first in form
 * order with an error, decided from the form's data; null when none has one.
 */
export function firstInvalidField(order: readonly string[], invalid: (name: string) => boolean): string | null {
  return order.find(invalid) ?? null;
}
