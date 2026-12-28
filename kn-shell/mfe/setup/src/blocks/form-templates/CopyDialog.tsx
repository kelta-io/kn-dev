// A copy for the next edition (kn-dev spec p6/17 R39): the saved template under a new key with its
// own availability window, inactive, so both editions can be open at the turn of the year.
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, ErrorMessage, Field, Input, useT } from '@kn/ui';
import { type FormEvent, type ReactNode, useState } from 'react';
import { FORM_TEMPLATES } from '../../api.ts';
import type { JsonObject } from '../documents/model.ts';
import { problemsOfError } from '../documents/Preview.tsx';
import { detailOf } from '../flows/model.ts';
import { copyOf, deriveKey, textOf } from './model.ts';

export function CopyDialog({
  item,
  onClose,
  onCopied,
}: {
  readonly item: JsonObject;
  readonly onClose: () => void;
  readonly onCopied: (id: string) => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const [label, setLabel] = useState(textOf(item.label));
  // null until the admin types a key: it then follows the name.
  const [typedKey, setTypedKey] = useState<string | null>(null);
  const [from, setFrom] = useState('');
  const [until, setUntil] = useState('');
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const key = typedKey ?? deriveKey(label);
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setRefusal(null);
    try {
      const answer = await api.post<{ readonly data: { readonly id: string } }>(`/api/${FORM_TEMPLATES}`, {
        data: { type: FORM_TEMPLATES, attributes: copyOf(item, { key, label: label.trim(), from, until }) },
      });
      onCopied(answer.data.data.id);
    } catch (error) {
      const problems = problemsOfError(error).map((problem) => problem.message);
      setRefusal(problems.join(' ') || detailOf(error));
      setBusy(false);
    }
  };
  const input = (id: string, name: string, value: string, change: (value: string) => void, type = 'text') => (
    <Field id={`form-copy-${id}`} label={name}>
      {(aria) => (
        <Input
          {...aria}
          type={type}
          value={value}
          autoComplete="off"
          onChange={(event) => change(event.target.value)}
          testId={`form-copy-${id}`}
        />
      )}
    </Field>
  );
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={t('setup.forms.copyTitle')}
      description={t('setup.forms.copyHint')}
      testId="form-copy"
    >
      <form className="grid gap-3" onSubmit={(event) => void submit(event)}>
        {input('name', t('setup.documents.label'), label, setLabel)}
        {input('key', t('setup.forms.key'), key, setTypedKey)}
        {input('from', t('setup.forms.availableFrom'), from, setFrom, 'date')}
        {input('until', t('setup.forms.availableUntil'), until, setUntil, 'date')}
        {refusal === null ? null : <ErrorMessage detail={refusal} />}
        <div>
          <Button
            type="submit"
            disabled={busy || label.trim() === '' || key === '' || key === item.key}
            testId="form-copy-create"
          >
            {t('setup.forms.copy')}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
