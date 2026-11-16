// A JSON value edited as text: a change that parses is written at once, one that does not shows
// its error in place and changes nothing (kn-dev spec p3/13 C13). Empty text removes the value.
import { Field, Textarea, useT } from '@kn/ui';
import { type ReactNode, useEffect, useState } from 'react';
import { canonical } from './draft.ts';

export interface JsonFieldProps {
  readonly id: string;
  readonly label: string;
  readonly value: unknown;
  readonly onChange: (value: unknown) => void;
  readonly description?: string | undefined;
  readonly error?: string | undefined;
  readonly rows?: number;
  readonly readOnly?: boolean;
  readonly testId?: string | undefined;
}

const text = (value: unknown): string => (value === undefined ? '' : (JSON.stringify(value, null, 2) ?? ''));

export function JsonField({
  id,
  label,
  value,
  onChange,
  description,
  error,
  rows = 4,
  readOnly = false,
  testId,
}: JsonFieldProps): ReactNode {
  const t = useT();
  const [draft, setDraft] = useState(() => text(value));
  const [bad, setBad] = useState(false);
  // A value changed elsewhere (undo, a load) replaces the text unless it is what the text says.
  useEffect(() => {
    setDraft((current) => {
      try {
        if (current.trim() !== '' && canonical(JSON.parse(current)) === canonical(value)) return current;
      } catch {
        // The text does not parse: the new value replaces it.
      }
      return text(value);
    });
    setBad(false);
  }, [value]);
  return (
    <Field id={id} label={label} description={description} error={bad ? t('core.flows.invalidJson') : error}>
      {(aria) => (
        <Textarea
          {...aria}
          testId={testId}
          rows={rows}
          readOnly={readOnly}
          spellCheck={false}
          className="font-mono text-xs"
          value={draft}
          onChange={(event) => {
            const next = event.target.value;
            setDraft(next);
            if (next.trim() === '') {
              setBad(false);
              onChange(undefined);
              return;
            }
            try {
              const parsed: unknown = JSON.parse(next);
              setBad(false);
              onChange(parsed);
            } catch {
              setBad(true);
            }
          }}
        />
      )}
    </Field>
  );
}
