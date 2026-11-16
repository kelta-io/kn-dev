// The vault's client model (kn-dev spec p3/05 C2–C4, C11, C15): a credential type's schemas as form
// fields, the write bodies, and the closed reading of a test result. The secret is input only: it
// lives in a form's draft until the write and is never read back, cached or logged.
import type { CollectionSchemaField } from '@kn/sdk';

/** The JSON Schema subset a credential type's `propertiesSchema` and `secretSchema` use. */
export interface MemberSchema {
  readonly type?: string;
  readonly title?: string;
  readonly description?: string;
  readonly format?: string;
  readonly default?: unknown;
  readonly minLength?: number;
  readonly maxLength?: number;
  readonly pattern?: string;
  readonly minimum?: number;
  readonly maximum?: number;
  readonly enum?: readonly unknown[];
}

export interface ObjectSchema {
  readonly properties: Readonly<Record<string, MemberSchema>>;
  readonly required: readonly string[];
}

/** One `credential-types` row as the vault's pages read it. */
export interface CredentialType {
  readonly key: string;
  readonly displayName: string;
  readonly scopes: readonly string[];
  readonly propertiesSchema: ObjectSchema;
  readonly secretSchema: ObjectSchema;
  readonly testable: boolean;
}

const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

function objectSchema(value: unknown): ObjectSchema {
  if (!object(value)) {
    return { properties: {}, required: [] };
  }
  const properties = object(value.properties)
    ? Object.fromEntries(
        Object.entries(value.properties).filter((entry): entry is [string, MemberSchema] => object(entry[1])),
      )
    : {};
  const required = Array.isArray(value.required)
    ? value.required.filter((name): name is string => typeof name === 'string')
    : [];
  return { properties, required };
}

/** A `credential-types` resource's attributes, or null when they are not a type. */
export function credentialType(attributes: Readonly<Record<string, unknown>>): CredentialType | null {
  if (typeof attributes.key !== 'string') {
    return null;
  }
  return {
    key: attributes.key,
    displayName: typeof attributes.displayName === 'string' ? attributes.displayName : attributes.key,
    scopes: Array.isArray(attributes.scopes)
      ? attributes.scopes.filter((scope): scope is string => typeof scope === 'string')
      : [],
    propertiesSchema: objectSchema(attributes.propertiesSchema),
    secretSchema: objectSchema(attributes.secretSchema),
    testable: attributes.testable === true,
  };
}

/** The field type whose control shows a schema member: the `field-types` key, by JSON type and format. */
function fieldTypeOf(member: MemberSchema): string {
  switch (member.type) {
    case 'boolean':
      return 'BOOLEAN';
    case 'integer':
      return 'INTEGER';
    case 'number':
      return 'DOUBLE';
    case 'string':
      return member.format === 'uri' ? 'URL' : member.format === 'email' ? 'EMAIL' : 'STRING';
    default:
      return 'JSON';
  }
}

/**
 * A schema member as the field `FieldControl` renders. A secret member is `writeOnly`, so it takes
 * the masked control of spec p2/21; `keepHint` (on an edit) replaces its description, since a blank
 * secret keeps the stored one.
 */
export function memberField(
  name: string,
  member: MemberSchema,
  options: { readonly required: boolean; readonly secret?: boolean; readonly keepHint?: string | null },
): CollectionSchemaField {
  const description = options.keepHint ?? member.description ?? null;
  return {
    name,
    displayName: member.title ?? name,
    type: options.secret === true ? 'STRING' : fieldTypeOf(member),
    required: options.required,
    unique: false,
    immutable: false,
    isRelationship: false,
    description,
    systemMaintained: false,
    ...(options.secret === true ? { writeOnly: true as const } : {}),
    ...(member.maxLength === undefined ? {} : { maxLength: member.maxLength }),
    ...(member.minLength === undefined ? {} : { minLength: member.minLength }),
  };
}

/** A draft member's text or flag. */
export type DraftValue = string | boolean;

/** The draft of the type's properties, from stored values or the schema's defaults. */
export function propertiesDraft(
  schema: ObjectSchema,
  stored: Readonly<Record<string, unknown>> | null,
): Record<string, DraftValue> {
  const draft: Record<string, DraftValue> = {};
  for (const [name, member] of Object.entries(schema.properties)) {
    const value = stored === null ? member.default : stored[name];
    if (member.type === 'boolean') {
      draft[name] = value === true;
    } else if (typeof value === 'string') {
      draft[name] = value;
    } else if (typeof value === 'number') {
      draft[name] = String(value);
    } else if (value === undefined || value === null) {
      draft[name] = '';
    } else {
      draft[name] = JSON.stringify(value);
    }
  }
  return draft;
}

/** Thrown when a draft member does not read as its schema's type; `name` is the member. */
export class DraftError extends Error {
  constructor(readonly member: string) {
    super(`property ${member} does not read as its type`);
  }
}

/**
 * The `properties` attribute from a draft: blank optional members are left out, numbers and JSON
 * are parsed. The server validates the result against the type's schema (C2).
 */
export function propertiesValue(
  schema: ObjectSchema,
  draft: Readonly<Record<string, DraftValue>>,
): Record<string, unknown> {
  const value: Record<string, unknown> = {};
  for (const [name, member] of Object.entries(schema.properties)) {
    const raw = draft[name];
    if (member.type === 'boolean') {
      value[name] = raw === true;
      continue;
    }
    const text = typeof raw === 'string' ? raw : '';
    if (text === '') {
      continue;
    }
    if (member.type === 'string') {
      value[name] = text;
    } else if (member.type === 'integer' || member.type === 'number') {
      const number = Number(text);
      if (!Number.isFinite(number) || (member.type === 'integer' && !Number.isInteger(number))) {
        throw new DraftError(name);
      }
      value[name] = number;
    } else {
      try {
        value[name] = JSON.parse(text);
      } catch {
        throw new DraftError(name);
      }
    }
  }
  return value;
}

/**
 * The input-only `secret` of a write (C3, C4): `null` clears the stored secret, an object replaces
 * it whole, `undefined` (omitted) keeps it. Only members the caller typed are sent.
 */
export function secretValue(
  draft: Readonly<Record<string, string>>,
  clear: boolean,
): Record<string, string> | null | undefined {
  if (clear) {
    return null;
  }
  const typed = Object.entries(draft).filter(([, value]) => value !== '');
  return typed.length === 0 ? undefined : Object.fromEntries(typed);
}

/** `PASSED` has `code: OK`; `FAILED` one of these (credential-test.v1 `$defs/code`). */
export const TEST_CODES = [
  'OK',
  'SECRET_MISSING',
  'SECRET_UNAVAILABLE',
  'TLS_REQUIRED',
  'DESTINATION_BLOCKED',
  'UNREACHABLE',
  'TIMEOUT',
  'TLS_FAILED',
  'REJECTED',
  'INSUFFICIENT_ACCESS',
  'UNEXPECTED_ANSWER',
] as const;
export type TestCode = (typeof TEST_CODES)[number];

export interface TestResult {
  readonly status: 'PASSED' | 'FAILED';
  readonly code: TestCode;
}

/** A test's status and code from its answer; anything outside the closed sets is no result. */
export function testResult(attributes: unknown): TestResult | null {
  if (!object(attributes)) {
    return null;
  }
  const { status, code } = attributes;
  if ((status !== 'PASSED' && status !== 'FAILED') || !(TEST_CODES as readonly unknown[]).includes(code)) {
    return null;
  }
  return { status, code: code as TestCode };
}

/** A code as a message key segment: `ui-messages` keys take no `_` (`SECRET_MISSING` → `secret-missing`). */
export const codeSegment = (code: TestCode): string => code.toLowerCase().replaceAll('_', '-');
