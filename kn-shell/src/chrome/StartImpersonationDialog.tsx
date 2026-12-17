// "Act as a user…" (kn-dev spec p10/14 R39, R50): the staff user names a user by email, states a
// reason (10 to 500 characters) and a mode, and the shell opens the impersonation with the person's
// own token. The token is held in this tab's memory and the shell boots again as the target
// (`ShellValue.startImpersonation`); a stale sign-in asks to sign in again (`REAUTHENTICATION_REQUIRED`).
// Every other refusal shows its server code's message and nothing is held. The lookup reads one
// user by exact email through the caller's own read access: a user outside the caller's reach is
// not found, and core decides everything else (R40).
import { useApi } from '@kn/sdk/react';
import { Button, Dialog, Field, Input, NativeSelect, Textarea, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { holds, useShell } from '../shell/context.tsx';

/** The permissions the entry needs (kn-dev spec p10/14 R38). */
export const IMPERSONATE_READ = 'IMPERSONATE_USERS';
export const IMPERSONATE_WRITE = 'IMPERSONATE_USERS_WRITE';

const MIN_REASON = 10;
const MAX_REASON = 500;

interface UserRow {
  readonly id: string;
  readonly attributes?: { readonly email?: unknown; readonly name?: unknown; readonly firstName?: unknown };
}

function nameOf(user: UserRow): string {
  const { name, firstName, email } = user.attributes ?? {};
  for (const value of [name, firstName, email]) {
    if (typeof value === 'string' && value !== '') {
      return value;
    }
  }
  return user.id;
}

export interface StartImpersonationDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

export function StartImpersonationDialog({ open, onOpenChange }: StartImpersonationDialogProps): ReactNode {
  const t = useT();
  const api = useApi();
  const shell = useShell();
  const [email, setEmail] = useState('');
  const [reason, setReason] = useState('');
  const [mode, setMode] = useState<'read-only' | 'read-write'>('read-only');
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const canWrite = holds(shell.permissions, IMPERSONATE_WRITE);
  const valid = email.trim() !== '' && reason.trim().length >= MIN_REASON && reason.trim().length <= MAX_REASON;

  const submit = async (): Promise<void> => {
    setBusy(true);
    setProblem(null);
    try {
      const found = await api.get<{ data?: UserRow[] }>('/api/users', {
        query: [
          ['filter[email][eq]', email.trim()],
          ['fields[users]', 'email,name,firstName'],
          ['page[size]', '2'],
        ],
      });
      const rows = found.data.data ?? [];
      const [target] = rows;
      if (rows.length !== 1 || target === undefined) {
        setProblem(t('shell.impersonation.userNotFound'));
        return;
      }
      const outcome = await shell.startImpersonation(
        { userId: target.id, reason: reason.trim(), mode },
        nameOf(target),
      );
      switch (outcome.kind) {
        case 'started':
          onOpenChange(false);
          break;
        case 'reauthenticate':
          shell.reauthenticate();
          break;
        case 'refused':
          setProblem(t(refusalKey(outcome.code)));
          break;
        case 'failed':
          setProblem(t('shell.impersonation.failed'));
          break;
      }
    } catch {
      setProblem(t('shell.impersonation.userNotFound'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={onOpenChange}
      title={t('shell.impersonation.startTitle')}
      testId="impersonation-start"
    >
      <form
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          if (valid && !busy) {
            void submit();
          }
        }}
      >
        <Field id="impersonation-email" label={t('shell.impersonation.userEmail')}>
          {(aria) => (
            <Input
              {...aria}
              type="email"
              autoComplete="off"
              value={email}
              testId="impersonation-email"
              onChange={(event) => setEmail(event.target.value)}
            />
          )}
        </Field>
        <Field
          id="impersonation-reason"
          label={t('shell.impersonation.reason')}
          description={t('shell.impersonation.reasonHint')}
        >
          {(aria) => (
            <Textarea
              {...aria}
              value={reason}
              maxLength={MAX_REASON}
              testId="impersonation-reason"
              onChange={(event) => setReason(event.target.value)}
            />
          )}
        </Field>
        {canWrite ? (
          <Field id="impersonation-mode" label={t('shell.impersonation.mode')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                value={mode}
                testId="impersonation-mode"
                onChange={(event) => setMode(event.target.value === 'read-write' ? 'read-write' : 'read-only')}
              >
                <option value="read-only">{t('shell.impersonation.modeReadOnly')}</option>
                <option value="read-write">{t('shell.impersonation.modeReadWrite')}</option>
              </NativeSelect>
            )}
          </Field>
        ) : null}
        {problem === null ? null : (
          <p role="alert" data-testid="impersonation-problem" className="text-danger text-sm">
            {problem}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="secondary" onClick={() => onOpenChange(false)}>
            {t('ui.dialog.cancel')}
          </Button>
          <Button type="submit" testId="impersonation-open" disabled={!valid || busy}>
            {t('shell.impersonation.start')}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/** The message key of a refusal's code; any code outside the list says only that it was refused. */
export function refusalKey(code: string | null): string {
  switch (code) {
    case 'IMPERSONATION_DISABLED':
      return 'shell.impersonation.disabled';
    case 'IMPERSONATION_NOT_PERMITTED':
    case 'FORBIDDEN':
      return 'shell.impersonation.notPermitted';
    case 'IMPERSONATION_MODE_NOT_ALLOWED':
      return 'shell.impersonation.modeNotAllowed';
    case 'IMPERSONATION_TARGET_INVALID':
    case 'PROFILE_NOT_ASSIGNABLE':
    case 'NOT_FOUND':
      return 'shell.impersonation.targetInvalid';
    default:
      return 'shell.impersonation.refused';
  }
}
