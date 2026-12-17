import type { RenderModelRecordListDisplay } from '@kn/protocol';
import type { CollectionSchemaField, FormulaDiagnostic } from '@kn/sdk';
import { cn, Icon, Skeleton, useT } from '@kn/ui';
import { lazy, type ReactNode, Suspense, useState } from 'react';
import { RouteLink, useBlocks } from './context.tsx';
import { formatDecimal, numericValue } from './decimal.ts';
import { fractionDigits, geoPoint, isRecordId, type Renderer } from './fields.ts';
import { type ReferenceTarget, useRenderers } from './hooks.ts';
import { DisplayValue } from './list/DisplayValue.tsx';
import { MAP_SIZE, mapImageUrl } from './map.ts';
import { RichTextView } from './RichTextView.tsx';
import { documentOf, oneLine } from './richText.ts';
import { AgeText, CheckValue, CopyButton, JsonRows, ToneBadges, toneOf } from './ValueParts.tsx';

const PdfDocument = lazy(() => import('./PdfDocument.tsx').then((m) => ({ default: m.PdfDocument })));

export interface FieldValueProps {
  readonly field: CollectionSchemaField;
  /** The attribute as the record API serves it. */
  readonly value: unknown;
  /** Resource-level formulaErrors entry for this field; never inferred from the value. */
  readonly diagnostic?: FormulaDiagnostic | undefined;
  /** A reference's target, with its display value; without it a UUID reference shows an unavailable label. */
  readonly reference?: ReferenceTarget | undefined;
  /** False inside another control (a button): the reference is not a link. */
  readonly linkReference?: boolean;
  readonly testId?: string | undefined;
  readonly className?: string;
  /** The record's attributes: a value's companions (`<field>_<suffix>`) come from them. */
  readonly attributes?: Readonly<Record<string, unknown>> | undefined;
  /**
   * A record's detail: a geolocation shows the static map when the map settings allow (spec p2/05 D11),
   * and rich text its formatting (ops/ui-portability R32).
   */
  readonly map?: boolean;
  /**
   * The shared core's display object for this value (`kn.record-list.v1` `$defs/display`, kn-dev
   * spec p8/14 R23, R25): when given, it is drawn as the core decided it (text, icon, tone, badges,
   * link) and nothing here formats the value.
   */
  readonly display?: RenderModelRecordListDisplay | undefined;
}

function isEmpty(value: unknown): boolean {
  return value === null || value === undefined || value === '';
}

export function formatNumber(value: unknown): string {
  const number = numericValue(value);
  return typeof number === 'string' || Number.isFinite(number)
    ? formatDecimal(new Intl.NumberFormat(), number)
    : String(value);
}

const TWO_DECIMALS = { minimumFractionDigits: 2, maximumFractionDigits: 2 } as const;

/**
 * An amount with `digits` decimals (2 by default); with a code, the locale's currency format for it
 * (spec p2/05 C15). A money value passes the digits of its own amount (spec p10/03 R34).
 */
export function formatCurrency(value: unknown, code: unknown, locale?: string, digits = 2): string {
  const fixed = { minimumFractionDigits: digits, maximumFractionDigits: digits } as const;
  const number = numericValue(value);
  if (typeof number === 'number' && !Number.isFinite(number)) {
    return String(value);
  }
  if (typeof code === 'string' && code !== '') {
    try {
      return formatDecimal(new Intl.NumberFormat(locale, { style: 'currency', currency: code, ...fixed }), number);
    } catch {
      // An unknown code: the amount and the code as written.
      return `${formatDecimal(new Intl.NumberFormat(locale, fixed), number)} ${code}`;
    }
  }
  return formatDecimal(new Intl.NumberFormat(locale, fixed), number);
}

/** The value with 2 decimals and `%` (spec p2/05 R17). */
export function formatPercent(value: unknown, locale?: string): string {
  const number = numericValue(value);
  return typeof number === 'string' || Number.isFinite(number)
    ? `${formatDecimal(new Intl.NumberFormat(locale, TWO_DECIMALS), number)}%`
    : String(value);
}

/** A link target for a `url` value: only `http(s)` and `ftp` (the `URL` type's schemes); else none. */
function linkTarget(value: string): string | null {
  try {
    const url = new URL(value);
    return ['http:', 'https:', 'ftp:'].includes(url.protocol) ? url.href : null;
  } catch {
    return null;
  }
}

/** At most this many top-level keys of a JSON object show as rows (kn-ui-core `JSON_ROWS`, R18). */
export const JSON_ROWS = 8;

/** A JSON object's top-level keys as rows, as kn-ui-core's `json_rows` (R18); null for anything else. */
export function jsonRows(value: unknown): { rows: { key: string; text: string }[]; more: number } | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    return null;
  }
  const entries = Object.entries(value);
  if (entries.length === 0) {
    return null;
  }
  const rows = entries.slice(0, JSON_ROWS).map(([key, member]) => ({
    key,
    text: typeof member === 'object' && member !== null ? JSON.stringify(member) : String(member),
  }));
  return { rows, more: Math.max(0, entries.length - JSON_ROWS) };
}

/** Whole days from `day` (a `YYYY-MM-DD`) to `today`; negative in the future. */
function daysBetween(day: string, today: string): number | null {
  const a = Date.parse(`${day}T00:00:00Z`);
  const b = Date.parse(`${today}T00:00:00Z`);
  return Number.isNaN(a) || Number.isNaN(b) ? null : Math.round((b - a) / 86_400_000);
}

/** A day's age as kn-ui-core's `age` (R18): today, days up to 44, months, then years. */
export function ageOf(t: ReturnType<typeof useT>, day: string, today: string): string | undefined {
  const days = daysBetween(day, today);
  if (days === null) {
    return undefined;
  }
  const count = Math.abs(days);
  if (count === 0) {
    return t('blocks.value.ageToday');
  }
  const [unit, n] =
    count < 45
      ? ['Days', count]
      : count < 365
        ? ['Months', Math.max(1, Math.floor(count / 30))]
        : ['Years', Math.floor(count / 365)];
  return t(`blocks.value.${days >= 0 ? 'age' : 'in'}${unit}`, { count: n });
}

/** Today's calendar day in the browser's zone, as `YYYY-MM-DD`. */
function today(): string {
  const now = new Date();
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
}

/** A date-time's calendar day in the browser's zone. */
function localDay(value: unknown): string | null {
  const date = new Date(String(value));
  return Number.isNaN(date.getTime())
    ? null
    : `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
}

export function formatDate(value: unknown): string {
  // A DATE is a calendar day: format it in UTC so no time zone moves it.
  const date = new Date(`${String(value)}T00:00:00Z`);
  return Number.isNaN(date.getTime())
    ? String(value)
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeZone: 'UTC' }).format(date);
}

export function formatDateTime(value: unknown): string {
  const date = new Date(String(value));
  return Number.isNaN(date.getTime())
    ? String(value)
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}

/**
 * A field's value, by its type's `formatter ?? renderer` key (spec p1/11 → Field controls and
 * values; spec p2/05 D12): an em dash when empty, Yes/No, numbers and dates in the browser's
 * locale, JSON formatted, a reference as its target's display value (linked when the shell gives
 * record routes), currency and percent with 2 decimals, phone, email and URL as links, rich text
 * (a `rich-text.v1` document, never HTML) formatted on a record's detail and as one line of text
 * elsewhere, a geolocation as `lat, lng` with a pin, and on a record's detail a
 * static map. ARIA: plain text and links; the map is decorative (the coordinates are its text).
 * Given the core's `display` object (kn-dev spec p8/14 R25), it draws that instead and formats
 * nothing: the core's icon before the text and its tone as a tone badge.
 */
export function FieldValue({
  field,
  value,
  diagnostic,
  reference,
  linkReference = true,
  testId,
  className,
  map = false,
  display,
}: FieldValueProps): ReactNode {
  const t = useT();
  const { ready, formatterOf } = useRenderers();
  const { navigation } = useBlocks();
  if (display !== undefined) {
    // R25: the core's display object, drawn as it is; no formatting of its own.
    return <DisplayValue value={display} interactive={linkReference} testId={testId} className={className} />;
  }
  if (field.type === 'CUSTOM_PDF_DOCUMENT' && value && linkReference)
    return (
      <Suspense fallback={null}>
        <PdfDocument value={value} />
      </Suspense>
    );
  const renderer: Renderer = formatterOf(field);
  if (field.computed) {
    // Sparse/denied-source suppression removes the attribute AND its diagnostic. Never show
    // an orphan diagnostic supplied separately from an absent attribute.
    if (value === null && diagnostic) {
      return (
        <span data-testid={testId} className={cn('inline-flex flex-col', className)}>
          <span>{t('blocks.formula.null')}</span>
          <span role="status" className="block whitespace-normal text-danger">
            {t('blocks.value.computedError', {
              field: field.displayName ?? field.name,
              code: diagnostic.code,
              message: diagnostic.message,
            })}
          </span>
        </span>
      );
    }
    return (
      <span data-testid={testId} className={cn(field.returnType === 'NUMBER' && 'tabular-nums', className)}>
        {value === null || value === undefined
          ? t('blocks.value.empty')
          : field.returnType === 'BOOLEAN'
            ? value === true
              ? t('blocks.value.yes')
              : t('blocks.value.no')
            : String(value)}
      </span>
    );
  }
  if (!ready) {
    return <Skeleton className="inline-block h-4 w-24 align-middle" />;
  }
  if (isEmpty(value)) {
    return (
      <span data-testid={testId} className={cn('text-muted-fg', className)}>
        {t('blocks.value.empty')}
      </span>
    );
  }
  switch (renderer) {
    case 'picklist':
    case 'multi_picklist': {
      // Kn-dev spec ops/ui-ledger R18, C5: each value a tone badge; a free color is the dot only.
      const values = Array.isArray(value) ? value : [value];
      const badges = values.map((each) => {
        const option = field.picklist?.values?.find((candidate) => candidate.value === each);
        return { text: option?.label ?? String(each), tone: toneOf(option?.tone), color: option?.color };
      });
      return <ToneBadges badges={badges} testId={testId} className={className} />;
    }
    case 'checkbox':
      return (
        <CheckValue
          checked={value === true}
          text={value === true ? t('blocks.value.yes') : t('blocks.value.no')}
          testId={testId}
          className={className}
        />
      );
    case 'integer':
    case 'number':
      return (
        <span data-testid={testId} className={cn('tabular-nums', className)}>
          {formatNumber(value)}
        </span>
      );
    case 'date':
      return (
        <span data-testid={testId} className={className}>
          {formatDate(value)}
          <AgeText age={ageOf(t, String(value), today())} />
        </span>
      );
    case 'datetime': {
      const day = localDay(value);
      return (
        <span data-testid={testId} className={className}>
          {formatDateTime(value)}
          <AgeText age={day === null ? undefined : ageOf(t, day, today())} />
        </span>
      );
    }
    case 'json': {
      // R18: an object's top-level keys as rows, with a "View raw" toggle; anything else raw.
      const raw = JSON.stringify(value, null, 2);
      const shown = jsonRows(value);
      return shown === null ? (
        <pre data-testid={testId} className={cn('m-0 whitespace-pre-wrap font-mono text-xs', className)}>
          {raw}
        </pre>
      ) : (
        <JsonRows
          rows={shown.rows}
          more={shown.more}
          raw={raw}
          toggle={linkReference}
          testId={testId}
          className={className}
        />
      );
    }
    case 'money': {
      // Spec p10/03 R34: the amount in the value's own currency, the digits of its own fraction.
      const money = typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : null;
      const amount = money?.amount;
      return (
        <span data-testid={testId} className={cn('tabular-nums', className)}>
          {typeof amount === 'string'
            ? formatCurrency(amount, money?.currency, undefined, fractionDigits(amount))
            : String(value)}
        </span>
      );
    }
    case 'percent':
      return (
        <span data-testid={testId} className={cn('tabular-nums', className)}>
          {formatPercent(value)}
        </span>
      );
    case 'phone':
    case 'email':
    case 'url': {
      const text = String(value);
      const href = renderer === 'phone' ? `tel:${text}` : renderer === 'email' ? `mailto:${text}` : linkTarget(text);
      if (href === null || !linkReference) {
        return (
          <span data-testid={testId} className={cn('break-all', className)}>
            {text}
          </span>
        );
      }
      const link = (
        <a
          data-testid={testId}
          href={href}
          {...(renderer === 'url' ? { target: '_blank', rel: 'noopener noreferrer' } : {})}
          className={cn('break-all text-primary underline-offset-4 hover:underline', className)}
        >
          {text}
        </a>
      );
      // R18: an email or URL link has a copy button beside it.
      return renderer === 'phone' ? (
        link
      ) : (
        <span className="inline-flex items-center">
          {link}
          <CopyButton value={text} testId={testId} />
        </span>
      );
    }
    case 'rich_text': {
      // A rich-text-v1 document (ops/ui-portability R32): formatted on a record's detail, one line elsewhere.
      const document = documentOf(value);
      return map ? (
        <RichTextView document={document} links={linkReference} testId={testId} className={className} />
      ) : (
        <span data-testid={testId} className={cn('truncate', className)}>
          {oneLine(document)}
        </span>
      );
    }
    case 'geolocation': {
      const point = geoPoint(value);
      if (point === null) {
        return (
          <span data-testid={testId} className={className}>
            {JSON.stringify(value)}
          </span>
        );
      }
      return <GeoValue point={point} map={map} testId={testId} className={className} />;
    }
    case 'textarea':
      return (
        <span data-testid={testId} className={cn('whitespace-pre-line', className)}>
          {String(value)}
        </span>
      );
    case 'reference': {
      if (reference === undefined && isRecordId(value)) {
        return (
          <span
            data-testid={testId}
            title={t('blocks.reference.unavailable')}
            className={cn('text-muted-fg', className)}
          >
            <span aria-hidden="true">{t('blocks.value.empty')}</span>
            <span className="sr-only">{t('blocks.reference.unavailable')}</span>
          </span>
        );
      }
      const label =
        reference === undefined
          ? String(value)
          : isRecordId(reference.label)
            ? t('blocks.reference.open')
            : reference.label;
      const route =
        linkReference && reference !== undefined && !reference.labelOnly
          ? navigation.recordRoute?.(reference.collection, reference.id)
          : null;
      if (route === null || route === undefined) {
        return (
          <span data-testid={testId} className={className}>
            {label}
          </span>
        );
      }
      return (
        <RouteLink
          route={route.route}
          params={route.params}
          testId={testId}
          className={cn('text-primary underline-offset-4 hover:underline', className)}
        >
          {label}
        </RouteLink>
      );
    }
    default:
      return (
        <span data-testid={testId} className={className}>
          {typeof value === 'object' ? JSON.stringify(value) : String(value)}
        </span>
      );
  }
}

interface GeoValueProps {
  readonly point: { readonly latitude: number; readonly longitude: number };
  readonly map: boolean;
  readonly testId: string | undefined;
  readonly className: string | undefined;
}

/** `lat, lng` with a pin; on a record's detail, the static map until it fails to load. */
function GeoValue({ point, map, testId, className }: GeoValueProps): ReactNode {
  const t = useT();
  const { settings } = useBlocks();
  const [failed, setFailed] = useState<string | null>(null);
  const source = map ? mapImageUrl(settings, point) : null;
  const coordinates = (
    <span className="inline-flex items-center gap-1 tabular-nums">
      <Icon name="map-pin" className="size-4 shrink-0 text-muted-fg" />
      {t('blocks.value.geolocation', { lat: String(point.latitude), lng: String(point.longitude) })}
    </span>
  );
  if (source === null || failed === source) {
    return (
      <span data-testid={testId} className={className}>
        {coordinates}
      </span>
    );
  }
  return (
    <span data-testid={testId} className={cn('inline-flex flex-col gap-2', className)}>
      {coordinates}
      <img
        data-testid={testId === undefined ? undefined : `${testId}-map`}
        src={source}
        alt=""
        width={MAP_SIZE.width}
        height={MAP_SIZE.height}
        loading="lazy"
        referrerPolicy="no-referrer"
        onError={() => setFailed(source)}
        className="h-auto max-w-full rounded-md border border-border"
      />
    </span>
  );
}
