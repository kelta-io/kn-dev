// Change one's own password (`shell.change-password`; spec p1/11 → Page components, X14, C22):
// current, new and confirm; `POST {issuer}/auth/password/change` through the issuer client with
// the bearer token (spec p1/09b C15). `204` shows "Password changed" and keeps the session; the
// JSON:API errors go to their fields (`/data/attributes/currentPassword`, `…/newPassword`) and
// the rest to a summary. The passwords live only in this form's state. Above the form, the email
// row (`VerifyEmail`, kn-dev spec p5/03 → The account page).
import { Button, ErrorMessage, Field, Input, Page, PageHeader, useT } from '@kn/ui';
import { type FormEvent, type ReactNode, useState } from 'react';
import type { IssuerAnswer } from '../auth/issuerClient.ts';
import { useShell } from '../shell/context.tsx';
import { VerifyEmail } from './VerifyEmail.tsx';

type FieldName = 'currentPassword' | 'newPassword' | 'confirmPassword';

interface Problems {
  readonly fields: Partial<Record<FieldName, string>>;
  readonly summary: readonly string[];
  readonly requestId: string | null;
}

const NONE: Problems = { fields: {}, summary: [], requestId: null };
const POINTER = '/data/attributes/';

/** The JSON:API errors of a refused change, by field. */
export function passwordProblems(answer: IssuerAnswer, fallback: string): Problems {
  const errors = (answer.body as { errors?: unknown } | undefined)?.errors;
  const fields: Partial<Record<FieldName, string>> = {};
  const summary: string[] = [];
  for (const error of Array.isArray(errors) ? errors : []) {
    const { detail, title, source } = (typeof error === 'object' && error !== null ? error : {}) as {
      detail?: unknown;
      title?: unknown;
      source?: { pointer?: unknown };
    };
    const message = typeof detail === 'string' ? detail : typeof title === 'string' ? title : fallback;
    const pointer = typeof source?.pointer === 'string' ? source.pointer : '';
    const field = pointer.startsWith(POINTER) ? pointer.slice(POINTER.length) : '';
    if (field === 'currentPassword' || field === 'newPassword') {
      fields[field] = fields[field] === undefined ? message : `${fields[field]} ${message}`;
    } else {
      summary.push(message);
    }
  }
  return {
    fields,
    summary: summary.length === 0 && Object.keys(fields).length === 0 ? [fallback] : summary,
    requestId: answer.requestId,
  };
}

export function ChangePassword(): ReactNode {
  const t = useT();
  const { issuer } = useShell();
  const [values, setValues] = useState<Record<FieldName, string>>({
    currentPassword: '',
    newPassword: '',
    confirmPassword: '',
  });
  const [problems, setProblems] = useState<Problems>(NONE);
  const [busy, setBusy] = useState(false);
  const [changed, setChanged] = useState(false);

  async function submit(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setChanged(false);
    const fields: Partial<Record<FieldName, string>> = {};
    for (const name of ['currentPassword', 'newPassword', 'confirmPassword'] as const) {
      if (values[name] === '') {
        fields[name] = t('shell.password.required');
      }
    }
    if (fields.confirmPassword === undefined && values.newPassword !== values.confirmPassword) {
      fields.confirmPassword = t('shell.password.mismatch');
    }
    if (Object.keys(fields).length > 0) {
      setProblems({ fields, summary: [], requestId: null });
      return;
    }
    setBusy(true);
    try {
      const answer = await issuer.changePassword(values.currentPassword, values.newPassword);
      if (answer.status === 204) {
        setValues({ currentPassword: '', newPassword: '', confirmPassword: '' });
        setProblems(NONE);
        setChanged(true);
      } else {
        setProblems(passwordProblems(answer, t('shell.password.failed')));
      }
    } catch {
      setProblems({ fields: {}, summary: [t('shell.password.unavailable')], requestId: null });
    } finally {
      setBusy(false);
    }
  }

  const field = (name: FieldName, autoComplete: string) => (
    <Field id={`password-${name}`} label={t(`shell.password.${name}`)} error={problems.fields[name]} required>
      {(aria) => (
        <Input
          {...aria}
          type="password"
          name={name}
          autoComplete={autoComplete}
          testId={`password-${name}`}
          value={values[name]}
          onChange={(event) => setValues((current) => ({ ...current, [name]: event.target.value }))}
        />
      )}
    </Field>
  );

  return (
    <Page testId="change-password-page">
      <PageHeader title={t('shell.password.title')} description={t('shell.password.description')} />
      <VerifyEmail />
      {changed ? (
        <p role="status" data-testid="password-changed" className="text-success text-sm">
          {t('shell.password.changed')}
        </p>
      ) : null}
      {problems.summary.length === 0 ? null : (
        <ErrorMessage
          title={t('shell.password.failed')}
          detail={problems.summary.join(' ')}
          requestId={problems.requestId}
        />
      )}
      <form noValidate onSubmit={(event) => void submit(event)} className="flex max-w-md flex-col gap-4">
        {field('currentPassword', 'current-password')}
        {field('newPassword', 'new-password')}
        {field('confirmPassword', 'new-password')}
        <div>
          <Button type="submit" disabled={busy} aria-busy={busy || undefined} testId="password-save">
            {t('shell.password.save')}
          </Button>
        </div>
      </form>
    </Page>
  );
}
