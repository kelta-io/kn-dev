import { useT } from '@kn/ui';
import { useId } from 'react';
import { PRESETS } from './state.ts';

export interface RangeControlProps {
  readonly range: string;
  readonly from: string;
  readonly to: string;
  readonly onChange: (changes: { range?: string; from?: string; to?: string }) => void;
}

/** The range presets 1 h, 6 h, 24 h, 7 d and a custom range (kn-dev spec p5/17 C26). */
export function RangeControl({ range, from, to, onChange }: RangeControlProps) {
  const t = useT();
  const id = useId();
  const value = range === '' ? '1h' : range;
  return (
    <fieldset data-testid="kn-observability-range">
      <label htmlFor={`${id}-range`}>{t('module.kn-observability.range.label')}</label>
      <select id={`${id}-range`} value={value} onChange={(event) => onChange({ range: event.target.value })}>
        {PRESETS.map((preset) => (
          <option key={preset} value={preset}>
            {t(`module.kn-observability.range.${preset}`)}
          </option>
        ))}
        <option value="custom">{t('module.kn-observability.range.custom')}</option>
      </select>
      {value === 'custom' && (
        <>
          <label htmlFor={`${id}-from`}>{t('module.kn-observability.range.from')}</label>
          <input
            id={`${id}-from`}
            type="datetime-local"
            value={from}
            onChange={(event) => onChange({ from: event.target.value })}
          />
          <label htmlFor={`${id}-to`}>{t('module.kn-observability.range.to')}</label>
          <input
            id={`${id}-to`}
            type="datetime-local"
            value={to}
            onChange={(event) => onChange({ to: event.target.value })}
          />
        </>
      )}
    </fieldset>
  );
}

/** The two answers a list shows instead of rows (C26): unavailable is not empty. */
export function Problem({ kind }: { readonly kind: 'unavailable' | 'failed' | 'not-found' }) {
  const t = useT();
  if (kind === 'unavailable') {
    return <p data-testid="kn-observability-unavailable">{t('module.kn-observability.unavailable')}</p>;
  }
  if (kind === 'not-found') {
    return <p data-testid="kn-observability-not-found">{t('module.kn-observability.not-found')}</p>;
  }
  return <p data-testid="kn-observability-error">{t('module.kn-observability.error')}</p>;
}

/** An object's members as text, one per line: the expanded attributes of a row. */
export function Attributes({ values }: { readonly values: Readonly<Record<string, unknown>> }) {
  const t = useT();
  const entries = Object.entries(values);
  return (
    <dl aria-label={t('module.kn-observability.attributes')}>
      {entries.map(([key, value]) => (
        <div key={key}>
          <dt>{key}</dt>
          <dd>{typeof value === 'string' ? value : JSON.stringify(value)}</dd>
        </div>
      ))}
    </dl>
  );
}
