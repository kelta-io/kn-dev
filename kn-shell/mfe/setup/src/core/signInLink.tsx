// "Create sign-in link" (`core.users.sign-in-link`; spec p1/11 → Users, C19): a record action on
// a user. The dialog names the user as the server returned them (spec p2/41 R19); the user's click
// on Create link mints one claim link (`POST {issuer}/claim-links`, spec 09a), never the dialog's
// mount, and the dialog shows it with its expiry and Copy. The link lives only in this dialog's
// React state (R17): it is never stored, logged, bound or sent anywhere else, and closing the
// dialog discards it.
import type { RecordActionProps } from '@kn/shell-api';
import { type IssuerAnswer, useIssuer, useMessages } from '@kn/shell-api/setup';
import { Button, Dialog, ErrorMessage, Icon, Skeleton, toast, useT } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';

type Minted =
  | { readonly kind: 'idle' }
  | { readonly kind: 'minting' }
  | { readonly kind: 'link'; readonly url: string; readonly expiresAt: string | null }
  | { readonly kind: 'has-password' }
  | { readonly kind: 'failed'; readonly detail: string | null; readonly requestId: string | null };

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null;

/** The mint's answer: the link on `201`, `CREDENTIAL_EXISTS` on `409`, else the error's detail. */
export function readMint(answer: IssuerAnswer): Minted {
  const body = isObject(answer.body) ? answer.body : {};
  if (answer.status === 201) {
    const attributes = isObject(body.data) && isObject(body.data.attributes) ? body.data.attributes : {};
    if (typeof attributes.url === 'string' && attributes.url !== '') {
      return {
        kind: 'link',
        url: attributes.url,
        expiresAt: typeof attributes.expiresAt === 'string' ? attributes.expiresAt : null,
      };
    }
  }
  const first = Array.isArray(body.errors) && isObject(body.errors[0]) ? body.errors[0] : {};
  if (answer.status === 409 && first.code === 'CREDENTIAL_EXISTS') {
    return { kind: 'has-password' };
  }
  const detail = typeof first.detail === 'string' ? first.detail : typeof first.title === 'string' ? first.title : null;
  return { kind: 'failed', detail, requestId: answer.requestId };
}

function formatExpiry(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}

export function SignInLinkDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const [minted, setMinted] = useState<Minted>({ kind: 'idle' });
  // One mint per dialog: each mint makes a new link.
  const started = useRef(false);
  const mint = (): void => {
    if (started.current) {
      return;
    }
    started.current = true;
    setMinted({ kind: 'minting' });
    issuer.mintClaimLink(record.id).then(
      (answer) => setMinted(readMint(answer)),
      () => setMinted({ kind: 'failed', detail: t('core.signInLink.unavailable'), requestId: null }),
    );
  };
  const attributes = record.attributes ?? {};
  const target = [attributes.email, attributes.name, attributes.displayName].find(
    (value): value is string => typeof value === 'string' && value !== '',
  );

  const copy = (url: string): void => {
    void navigator.clipboard?.writeText(url).then(
      () => toast(t('core.signInLink.copied'), 'success'),
      () => toast(t('core.signInLink.copyFailed'), 'danger'),
    );
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      title={t('core.signInLink.title')}
      description={t('core.signInLink.description')}
      testId="sign-in-link-dialog"
      footer={
        <Button variant="secondary" onClick={close} testId="sign-in-link-close">
          {t('core.signInLink.done')}
        </Button>
      }
    >
      <p data-testid="confirm-dialog-target" className="break-words font-medium font-mono text-fg text-sm">
        {target ?? record.id}
      </p>
      {minted.kind === 'idle' ? (
        <div>
          <Button onClick={mint} testId="sign-in-link-create">
            {t('core.signInLink.create')}
          </Button>
        </div>
      ) : minted.kind === 'minting' ? (
        <div aria-busy="true">
          <Skeleton className="h-10 w-full" />
        </div>
      ) : minted.kind === 'has-password' ? (
        <p role="alert" data-testid="sign-in-link-has-password" className="text-sm">
          {t('core.signInLink.hasPassword')}
        </p>
      ) : minted.kind === 'failed' ? (
        <ErrorMessage title={t('core.signInLink.failed')} detail={minted.detail} requestId={minted.requestId} />
      ) : (
        <div className="flex flex-col gap-2">
          <p
            data-testid="sign-in-link-url"
            className="select-all break-all rounded-md border border-border bg-surface p-3 font-mono text-sm"
          >
            {minted.url}
          </p>
          {minted.expiresAt === null ? null : (
            <p className="text-muted-fg text-xs">
              {t('core.signInLink.expires', { when: formatExpiry(minted.expiresAt) })}
            </p>
          )}
          <div>
            <Button variant="secondary" size="sm" onClick={() => copy(minted.url)} testId="sign-in-link-copy">
              <Icon name="copy" />
              {t('core.signInLink.copy')}
            </Button>
          </div>
        </div>
      )}
    </Dialog>
  );
}
