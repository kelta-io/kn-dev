import type { ComponentDescriptorProp } from '@kn/sdk';

/**
 * The `format` object of kn-dev spec p2/43 R33 and p8/14 R14, shared by `kn.chart`, `kn.stat`,
 * `kn.progress`, `kn.slider-input`, `kn.data-table`'s columns and `kn.record-field`'s `display`.
 * It equals kn-protocol `schemas/ui/value-format.v1`, annotations aside (kn-protocol
 * `scripts/metric-contract.test.mjs`); `x-kn-value-format` has the view checks refuse a member
 * that does not fit its kind (`view-runtime/values.ts`).
 */
export const VALUE_FORMAT: ComponentDescriptorProp = {
  type: 'object',
  title: 'Format',
  required: ['kind'],
  additionalProperties: false,
  'x-kn-value-format': true,
  properties: {
    kind: {
      type: 'string',
      enum: ['number', 'integer', 'percent', 'duration', 'bytes', 'currency', 'unit', 'datetime', 'date', 'text'],
      description:
        'percent reads a fraction; duration reads the unit; bytes shows decimal units; unit reads `unit`, a simple unit; date is a calendar date.',
    },
    unit: {
      type: 'string',
      pattern: '^[a-z]+(?:-[a-z]+)*$',
      maxLength: 40,
      description: "duration: the value's unit, ms, s, min or h. unit: an ECMA-402 simple unit (kilogram, liter, …).",
    },
    currency: {
      type: 'string',
      pattern: '^[A-Z]{3}$',
      description: 'currency only: an ISO 4217 code.',
      'x-kn-bindable': true,
    },
    digits: {
      type: 'integer',
      minimum: 0,
      maximum: 10,
      description: 'At most this many fractional digits (number, percent, currency, unit, bytes).',
    },
    minDigits: {
      type: 'integer',
      minimum: 0,
      maximum: 10,
      description: 'At least this many fractional digits, at most digits (number, currency, percent, unit).',
    },
    notation: {
      type: 'string',
      enum: ['standard', 'compact'],
      description: 'number, integer, currency: compact shows 1.2M.',
    },
    grouping: {
      type: 'boolean',
      default: true,
      description: 'number, integer, currency, percent, unit: group the thousands.',
    },
    signDisplay: {
      type: 'string',
      enum: ['auto', 'always', 'exceptZero', 'negative'],
      description: 'number, integer, currency, percent, unit: when the sign shows.',
    },
    currencyDisplay: {
      type: 'string',
      enum: ['symbol', 'narrowSymbol', 'code', 'name'],
      description: 'currency only: the symbol (default), a narrow symbol, the code or the name.',
    },
    accounting: {
      type: 'boolean',
      default: false,
      description: 'currency only: a negative amount in parentheses.',
    },
    scale: {
      type: 'string',
      enum: ['fraction', 'points'],
      default: 'fraction',
      description: 'percent only: the value is a fraction (0.125 is 12.5%) or points (12.5 is 12.5%).',
    },
    unitDisplay: {
      type: 'string',
      enum: ['short', 'narrow', 'long'],
      description: 'unit only: 5 kg, 5kg or 5 kilograms.',
    },
    dateForm: {
      type: 'string',
      enum: ['short', 'medium', 'long', 'full', 'time', 'monthDay', 'monthYear', 'year', 'weekday'],
      description: "datetime, date: the date's form (medium by default; time is a datetime's hour and minute).",
    },
    time: {
      type: 'boolean',
      default: false,
      description:
        'datetime only, with a short, medium, long, full or monthDay dateForm: the date in that form with hours and minutes.',
    },
    age: {
      type: 'boolean',
      default: true,
      description: 'datetime, date: show the relative age beside the value.',
    },
  },
};

/** The five tones of a display rule (ops/ui-ledger R5). */
const TONES = ['success', 'info', 'warning', 'danger', 'neutral'];

/**
 * A field display (kn-protocol `schemas/metadata/field-display.v1`, kn-dev spec p8/14 R17, R24):
 * `kn.record-field`'s `display` prop, which overrides the field's member by member.
 */
export const FIELD_DISPLAY: ComponentDescriptorProp = {
  type: 'object',
  title: 'Display',
  additionalProperties: false,
  properties: {
    format: { ...VALUE_FORMAT, description: "The value format; its kind must fit the field's type." },
    icon: {
      type: 'string',
      minLength: 1,
      maxLength: 50,
      'x-kn-icon': true,
      description: 'A fixed icon drawn before the value (decorative).',
    },
    valueIcon: {
      type: 'string',
      enum: ['flag'],
      description: "STRING and picklist fields: draw the value's country flag (an ISO 3166-1 alpha-2 code).",
    },
    rules: {
      type: 'array',
      maxItems: 10,
      description: "Ordered: the first rule whose when is true sets the value's icon and tone; replaced whole.",
      items: {
        type: 'object',
        additionalProperties: false,
        required: ['when'],
        anyOf: [{ required: ['icon'] }, { required: ['tone'] }],
        properties: {
          when: {
            type: 'string',
            minLength: 1,
            maxLength: 4096,
            description: 'A BOOLEAN formula over the record.',
          },
          icon: { type: 'string', minLength: 1, maxLength: 50, 'x-kn-icon': true },
          tone: { type: 'string', enum: TONES, description: 'Drawn as a tone badge with its text.' },
        },
      },
    },
    align: {
      type: 'string',
      enum: ['start', 'end'],
      description: 'end aligns the value as a number (tabular figures).',
    },
  },
};

/** A path into a source's result or a row, as a source binding's. */
export const RESULT_PATH: ComponentDescriptorProp = {
  type: 'array',
  minItems: 1,
  maxItems: 16,
  items: { type: ['string', 'integer'] },
};

export const STATE_NAME = '^[a-z][A-Za-z0-9]*$';
