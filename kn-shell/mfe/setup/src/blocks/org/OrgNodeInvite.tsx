// `core.org-node-invite` (kn-dev spec p9/07 R20–R23, R34): invites a person by email to a node in
// the caller's reach, with a profile, in one `POST /api/org-node-invitations`. The node is searched
// by name among the nodes the caller lists (07 R10: its binding node and below); the profile is one
// of `GET /api/assignable-profiles` (07 R8, the ceiling), as the assignment forms take it (p9/13
// R15). The block guesses nothing: the server judges the node (`ORG_NODE_NOT_BELOW` at the binding
// node), the profile (`PROFILE_NOT_ASSIGNABLE`), the caller's own email (`NODE_ADMIN_SELF`), an
// existing assignment (`UNIQUE_VIOLATION`) and the rate limit, and each refusal shows at its field.
// A `202` opens the person's page (`personRoute` with the user's id). A lost answer is never sent
// again here: the invitation may have been recorded, so the block says to look in the directory.
// Without MANAGE_USERS the block reads nothing.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import { Button, Combobox, type ComboboxOption, ErrorMessage, Field, Input, NativeSelect, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { ASSIGNABLE_PROFILES, ORG_NODE_INVITATIONS, ORG_NODES, PROFILES } from '../../api.ts';
import { text } from '../pages/props.ts';

/** The ceiling is a handful of profiles: one page holds them (the assignment forms read 200 too). */
const PROFILE_PAGE = { 'page[size]': '200' };
/** The node search's page: the first matches by name. */
const NODE_PAGE_SIZE = '20';

type Attributes = Readonly<Record<string, unknown>>;
interface ListDocument {
  readonly data?: readonly { readonly id?: unknown; readonly attributes?: Attributes }[];
}
interface InvitationDocument {
  readonly data?: {
    readonly id?: unknown;
    readonly relationships?: { readonly user?: { readonly data?: { readonly id?: unknown } | null } };
  };
}

const str = (value: unknown): string | null => (typeof value === 'string' && value !== '' ? value : null);

/** The fields a refusal can stand at, by its pointer. */
export type InviteField = 'email' | 'firstName' | 'lastName' | 'userType' | 'orgNode' | 'profile' | 'form';

const POINTERS: Readonly<Record<string, InviteField>> = {
  '/data/attributes/email': 'email',
  '/data/attributes/firstName': 'firstName',
  '/data/attributes/lastName': 'lastName',
  '/data/attributes/userType': 'userType',
  '/data/relationships/orgNode': 'orgNode',
  '/data/relationships/profile': 'profile',
};

/** A field's test id and control id: `org-node-invite-first-name`. */
const idOf = (field: InviteField): string => `org-node-invite-${field.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`;

/** Each refusal at its field; one without a known pointer (the rate limit, the caller's own email) is the form's. */
export function refusalsByField(
  errors: readonly {
    readonly detail?: string;
    readonly title?: string;
    readonly code?: string;
    readonly source?: { readonly pointer?: string };
  }[],
): Partial<Record<InviteField, string>> {
  const out: Partial<Record<InviteField, string>> = {};
  for (const error of errors) {
    const pointer = error.source?.pointer ?? '';
    const field = POINTERS[pointer] ?? (pointer.startsWith('/data/relationships/orgNode/') ? 'orgNode' : 'form');
    const message = error.detail ?? error.title ?? error.code ?? '';
    out[field] = out[field] === undefined ? message : `${out[field]} ${message}`;
  }
  return out;
}

export function OrgNodeInvite({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const permissions = usePermissions();
  if (permissions.systemPermissions.MANAGE_USERS !== true) {
    return (
      <p data-testid="org-node-invite-not-allowed" className="text-muted-fg text-sm">
        {t('setup.orgNodeInvite.notAllowed')}
      </p>
    );
  }
  return <InviteForm personRoute={text(props.personRoute)} />;
}

interface Profile {
  readonly id: string;
  readonly label: string;
}

function useAssignableProfiles() {
  const api = useApi();
  return useQuery({
    queryKey: ['org-node-invite', api.slug, ASSIGNABLE_PROFILES],
    queryFn: async ({ signal }) => {
      const answer = await api.get<ListDocument>(`/api/${ASSIGNABLE_PROFILES}`, { signal, query: PROFILE_PAGE });
      return (answer.data.data ?? []).flatMap((row): Profile[] => {
        const id = str(row.id);
        return id === null ? [] : [{ id, label: str(row.attributes?.name) ?? id }];
      });
    },
  });
}

type Outcome =
  | { readonly kind: 'idle' }
  | { readonly kind: 'sending' }
  | { readonly kind: 'refused'; readonly fields: Partial<Record<InviteField, string>> }
  | { readonly kind: 'lost' }
  | { readonly kind: 'sent' };

function InviteForm({ personRoute }: { readonly personRoute: string | null }): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const profiles = useAssignableProfiles();
  const [email, setEmail] = useState('');
  const [firstName, setFirstName] = useState('');
  const [lastName, setLastName] = useState('');
  const [userType, setUserType] = useState<'INTERNAL' | 'PORTAL'>('INTERNAL');
  const [node, setNode] = useState<ComboboxOption | null>(null);
  const [profileId, setProfileId] = useState('');
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'idle' });

  if (profiles.isPending) {
    return (
      <p data-testid="org-node-invite-loading" className="text-muted-fg text-sm">
        {t('setup.orgNodeInvite.loading')}
      </p>
    );
  }
  if (profiles.isError) {
    return (
      <div data-testid="org-node-invite-error">
        <ErrorMessage
          title={t('setup.orgNodeInvite.readFailed')}
          onRetry={() => void profiles.refetch()}
          retryLabel={t('setup.orgNodeInvite.retry')}
        />
      </div>
    );
  }
  const fields = outcome.kind === 'refused' ? outcome.fields : {};
  const busy = outcome.kind === 'sending';
  const done = outcome.kind === 'sent' || outcome.kind === 'lost';

  async function searchNodes(query: string, signal: AbortSignal): Promise<readonly ComboboxOption[]> {
    const answer = await api.get<ListDocument>(`/api/${ORG_NODES}`, {
      signal,
      query: {
        ...(query.trim() === '' ? {} : { 'filter[name][icontains]': query.trim() }),
        sort: 'name',
        [`fields[${ORG_NODES}]`]: 'name',
        'page[size]': NODE_PAGE_SIZE,
      },
    });
    return (answer.data.data ?? []).flatMap((row): ComboboxOption[] => {
      const id = str(row.id);
      return id === null ? [] : [{ value: id, label: str(row.attributes?.name) ?? id }];
    });
  }

  async function submit(event: FormEvent): Promise<void> {
    event.preventDefault();
    if (busy || done || node === null || profileId === '' || email.trim() === '') return;
    setOutcome({ kind: 'sending' });
    try {
      const answer = await api.post<InvitationDocument>(`/api/${ORG_NODE_INVITATIONS}`, {
        data: {
          type: ORG_NODE_INVITATIONS,
          attributes: {
            email: email.trim(),
            ...(firstName.trim() === '' ? {} : { firstName: firstName.trim() }),
            ...(lastName.trim() === '' ? {} : { lastName: lastName.trim() }),
            userType,
          },
          relationships: {
            orgNode: { data: { type: ORG_NODES, id: node.value } },
            profile: { data: { type: PROFILES, id: profileId } },
          },
        },
      });
      setOutcome({ kind: 'sent' });
      const user = str(answer.data.data?.relationships?.user?.data?.id);
      if (user !== null && personRoute !== null && navigation.has(personRoute)) {
        navigation.navigate(personRoute, { id: user });
      }
    } catch (error) {
      // A timeout or a failed fetch may have recorded the invitation: never sent again here.
      if (!isApiError(error) || error.kind === 'timeout' || error.kind === 'network') {
        setOutcome({ kind: 'lost' });
        return;
      }
      const refusals = refusalsByField(error.errors);
      setOutcome({
        kind: 'refused',
        fields: Object.keys(refusals).length === 0 ? { form: t('setup.orgNodeInvite.failed') } : refusals,
      });
    }
  }

  const control = (
    id: InviteField,
    label: string,
    value: string,
    set: (value: string) => void,
    options: { readonly required?: boolean; readonly type?: string } = {},
  ): ReactNode => (
    <Field id={idOf(id)} label={label} error={fields[id] ?? null} required={options.required === true}>
      {(aria) => (
        <Input
          {...aria}
          type={options.type ?? 'text'}
          testId={idOf(id)}
          value={value}
          disabled={busy || done}
          onChange={(event) => set(event.target.value)}
        />
      )}
    </Field>
  );

  return (
    <form
      data-testid="org-node-invite"
      className="flex max-w-xl flex-col gap-3"
      noValidate
      onSubmit={(event) => void submit(event)}
    >
      {control('email', t('setup.orgNodeInvite.email'), email, setEmail, { required: true, type: 'email' })}
      {control('firstName', t('setup.orgNodeInvite.firstName'), firstName, setFirstName)}
      {control('lastName', t('setup.orgNodeInvite.lastName'), lastName, setLastName)}
      <Field id={idOf('userType')} label={t('setup.orgNodeInvite.userType')} error={fields.userType ?? null}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId={idOf('userType')}
            value={userType}
            disabled={busy || done}
            onChange={(event) => setUserType(event.target.value === 'PORTAL' ? 'PORTAL' : 'INTERNAL')}
          >
            <option value="INTERNAL">{t('setup.orgNodeInvite.internal')}</option>
            <option value="PORTAL">{t('setup.orgNodeInvite.portal')}</option>
          </NativeSelect>
        )}
      </Field>
      <Field
        id={idOf('orgNode')}
        label={t('setup.orgNodeInvite.orgNode')}
        description={t('setup.orgNodeInvite.orgNodeHint')}
        error={fields.orgNode ?? null}
        required
      >
        {(aria) => (
          <Combobox
            {...aria}
            testId={idOf('orgNode')}
            value={node?.value ?? null}
            selectedLabel={node?.label ?? null}
            disabled={busy || done}
            placeholder={t('setup.orgNodeInvite.searchNodes')}
            search={searchNodes}
            onChange={(value, option) => setNode(value === null ? null : (option ?? { value, label: value }))}
          />
        )}
      </Field>
      <Field id={idOf('profile')} label={t('setup.orgNodeInvite.profile')} error={fields.profile ?? null} required>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId={idOf('profile')}
            value={profileId}
            disabled={busy || done}
            onChange={(event) => setProfileId(event.target.value)}
          >
            <option value="">{t('setup.orgNodeInvite.chooseProfile')}</option>
            {profiles.data.map((profile) => (
              <option key={profile.id} value={profile.id}>
                {profile.label}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {fields.form === undefined ? null : (
        <p role="alert" data-testid="org-node-invite-form-error" className="text-danger text-sm">
          {fields.form}
        </p>
      )}
      <div role="status" aria-live="polite" data-testid="org-node-invite-status" className="text-sm">
        {outcome.kind === 'lost' ? t('setup.orgNodeInvite.lost') : null}
        {outcome.kind === 'sent' ? t('setup.orgNodeInvite.sent') : null}
      </div>
      <div>
        <Button
          type="submit"
          testId="org-node-invite-submit"
          disabled={busy || done || email.trim() === '' || node === null || profileId === ''}
        >
          {t('setup.orgNodeInvite.submit')}
        </Button>
      </div>
    </form>
  );
}
