import type { FormulaEnvironmentFieldSchema, JsonValue } from '@kn/sdk';
import { useMessages } from '@kn/shell-api/setup';
import { Field, Textarea, useT } from '@kn/ui';
import { type ReactNode, useCallback, useEffect, useId, useRef, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';

/** Compare decimal wire values without passing their coefficient through Number. */
function decimalToken(text: string): string {
  const match = /^(-?)([0-9]+)(?:\.([0-9]+))?(?:[eE]([+-]?[0-9]+))?$/.exec(text);
  if (!match) throw new Error('invalid numeric token');
  const digits = `${match[2]}${match[3] ?? ''}`.replace(/^0+/, '');
  if (!digits) return '0';
  const coefficient = digits.replace(/0+$/, '');
  const exponent =
    BigInt(match[4] ?? '0') - BigInt((match[3] ?? '').length) + BigInt(digits.length - coefficient.length);
  return `${match[1]}${coefficient}e${exponent}`;
}

/** Reject precision loss anywhere, including opaque JSON/array samples. Older parsers
 * without source-token support fail closed for numeric tokens instead of rounding them. */
function parseSamples(text: string): unknown {
  return JSON.parse(text, (_key, value: unknown, context?: { source?: string }) => {
    if (
      typeof value === 'number' &&
      (!Number.isFinite(value) ||
        context?.source === undefined ||
        (value === 0 && /[1-9]/.test(context.source.split(/[eE]/, 1)[0] ?? '')) ||
        decimalToken(context.source) !== decimalToken(String(value)))
    )
      throw new Error('inexact numeric sample');
    return value;
  });
}

interface Props {
  readonly schema: FormulaEnvironmentFieldSchema;
  readonly computed: readonly string[];
  readonly onChange: (values: Readonly<Record<string, JsonValue>>, valid: boolean) => void;
  readonly disabled?: boolean;
}

/** Explicit editor samples only; this control never loads or saves business records. */
export function FormulaSamples({ schema, computed, onChange, disabled = false }: Props): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const id = useId();
  const [text, setText] = useState('{}');
  const [invalid, setInvalid] = useState(false);
  const current = useRef('{}');
  const publish = useCallback(
    (next: string) => {
      try {
        const values: unknown = parseSamples(next);
        if (values === null || typeof values !== 'object' || Array.isArray(values)) throw new Error('object required');
        for (const [name, value] of Object.entries(values)) {
          // A related field's sample is keyed by its path (kn-dev spec p8/40 R53).
          const related = name.includes('.');
          const own = related ? (name.split('.', 1)[0] ?? '') : name;
          if (!Object.hasOwn(schema, own) || (!related && computed.includes(name)))
            throw new Error('unknown or computed sample');
          // Never round an exact decimal via JavaScript's JSON number parser.
          if (schema[name]?.type === 'NUMBER' && value !== null && typeof value !== 'string')
            throw new Error('quoted decimal required');
        }
        setInvalid(false);
        onChange(values as Readonly<Record<string, JsonValue>>, true);
      } catch {
        setInvalid(true);
        onChange({}, false);
      }
    },
    [schema, computed, onChange],
  );
  // A refreshed metadata snapshot can invalidate samples without another keystroke.
  useEffect(() => {
    publish(current.current);
  }, [publish]);
  return (
    <Field
      id={`${id}-samples`}
      label={t('core.formula.samples')}
      description={t('core.formula.samplesHint')}
      error={invalid ? t('core.formula.samplesInvalid') : undefined}
    >
      {(aria) => (
        <Textarea
          {...aria}
          testId="formula-samples"
          className="min-h-20 font-mono"
          value={text}
          disabled={disabled}
          spellCheck={false}
          onChange={(event) => {
            const next = event.target.value;
            setText(next);
            current.current = next;
            publish(next);
          }}
        />
      )}
    </Field>
  );
}
