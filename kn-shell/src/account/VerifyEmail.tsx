// The account page's email row (kn-dev spec p5/03 → The account page): the caller's address and
// "Verified" or "Not verified" from `GET /api/me`'s `emailVerifiedAt`. While it is not verified,
// "Send verification email" posts `{issuer}/email-verifications` for the caller's own id through
// the issuer client, then shows "Check your inbox", or the refusal's `detail` (`429`, `409`).
import { useApi } from '@kn/sdk/react';
import { Badge, Button, useT } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import type { IssuerAnswer } from '../auth/issuerClient.ts';
import { useShell } from '../shell/context.tsx';

const OWN_EMAIL = ['shell', 'account', 'email'] as const;

interface OwnEmail {
  readonly email: string | null;
  readonly verified: boolean;
}

type Outcome = { readonly kind: 'sent' } | { readonly kind: 'refused'; readonly message: string } | null;

/** The first error's `detail` of a refused request, else `fallback`. */
function refusal(answer: IssuerAnswer, fallback: string): string {
  const errors = (answer.body as { errors?: unknown } | undefined)?.errors;
  const first: unknown = Array.isArray(errors) ? errors[0] : undefined;
  const detail = typeof first === 'object' && first !== null ? (first as { detail?: unknown }).detail : undefined;
  return typeof detail === 'string' && detail !== '' ? detail : fallback;
}

export function VerifyEmail(): ReactNode {
  const t = useT();
  const api = useApi();
  const queryClient = useQueryClient();
  const { issuer, principal, email: shellEmail } = useShell();
  const own = useQuery({
    queryKey: OWN_EMAIL,
    queryFn: async (): Promise<OwnEmail> => {
      const answer = await api.get<{ data?: { attributes?: Record<string, unknown> } }>('/api/me');
      const attributes = answer.data.data?.attributes ?? {};
      const email = typeof attributes.email === 'string' ? attributes.email : null;
      const verifiedAt = attributes.emailVerifiedAt;
      return { email, verified: typeof verifiedAt === 'string' && verifiedAt !== '' };
    },
  });
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<Outcome>(null);

  async function send(userId: string): Promise<void> {
    setBusy(true);
    setOutcome(null);
    try {
      const answer = await issuer.requestEmailVerification(userId);
      if (answer.status === 202) {
        setOutcome({ kind: 'sent' });
      } else {
        setOutcome({ kind: 'refused', message: refusal(answer, t('shell.account.email.failed')) });
        if (answer.status === 409) {
          await queryClient.invalidateQueries({ queryKey: OWN_EMAIL });
        }
      }
    } catch {
      setOutcome({ kind: 'refused', message: t('shell.account.email.unavailable') });
    } finally {
      setBusy(false);
    }
  }

  const email = own.data?.email ?? shellEmail;
  if (own.data === undefined || email === null) {
    return null;
  }
  const userId = principal.userId;
  return (
    <section data-testid="account-email" aria-labelledby="account-email-label" className="flex max-w-md flex-col gap-2">
      <h2 id="account-email-label" className="font-medium text-sm">
        {t('shell.account.email.label')}
      </h2>
      <div className="flex flex-wrap items-center gap-2">
        <span data-testid="account-email-address">{email}</span>
        <Badge tone={own.data.verified ? 'success' : 'warning'} testId="account-email-status">
          {own.data.verified ? t('shell.account.email.verified') : t('shell.account.email.notVerified')}
        </Badge>
      </div>
      {own.data.verified || userId === null || outcome?.kind === 'sent' ? null : (
        <div>
          <Button
            variant="secondary"
            size="sm"
            disabled={busy}
            aria-busy={busy || undefined}
            onClick={() => void send(userId)}
            testId="account-email-send-verification"
          >
            {t('shell.account.email.send')}
          </Button>
        </div>
      )}
      {outcome?.kind === 'sent' ? (
        <p role="status" data-testid="account-email-sent" className="text-success text-sm">
          {t('shell.account.email.sent')}
        </p>
      ) : null}
      {outcome?.kind === 'refused' ? (
        <p role="alert" data-testid="account-email-refused" className="text-danger text-sm">
          {outcome.message}
        </p>
      ) : null}
    </section>
  );
}
