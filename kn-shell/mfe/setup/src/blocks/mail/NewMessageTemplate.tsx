// `kn.message-template-new` (kn-dev spec p8/45 R39): a name, a key made from it and a language. It
// creates a template whose mail is one paragraph holding the name, so New starts with blocks, and
// opens its editor. The server is the only validator: a refusal shows at its field.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import type { JsonApiResource } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { Button, ErrorMessage, Field, Input, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { MESSAGE_TEMPLATES } from '../../api.ts';
import { deriveKey, type JsonObject } from '../documents/model.ts';
import { type Problem, problemsOfError } from '../documents/Preview.tsx';
import { detailOf } from '../flows/model.ts';
import { routeOf } from '../pages/props.ts';

const FIELDS = ['/name', '/key', '/locale'];
/** The language a send without one looks for first (kn-dev spec p2/07). */
const LOCALE = 'users.locale.default';

/** A new template's attributes: nothing to fill in, and one paragraph. */
export function newMail(name: string, key: string, locale: string): JsonObject {
  return {
    key,
    locale,
    name,
    subject: name,
    body: { blocks: [{ type: 'paragraph', content: [{ type: 'text', text: name }] }] },
    variables: { type: 'object', properties: {}, additionalProperties: false },
  };
}

export function NewMessageTemplate({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [typed, setTyped] = useState('');
  // null until the author types one: the key follows the name, the language the workspace.
  const [typedKey, setTypedKey] = useState<string | null>(null);
  const [typedLocale, setTypedLocale] = useState<string | null>(null);
  const [problems, setProblems] = useState<readonly Problem[]>([]);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const workspace = useQuery({
    queryKey: ['mail-new', 'locale'],
    queryFn: async ({ signal }) => {
      const answer = await api.get<{ readonly data: readonly JsonApiResource[] }>('/api/admin/settings', {
        query: { 'filter[key][in]': LOCALE },
        signal,
      });
      const value = answer.data.data.find((item) => item.attributes?.key === LOCALE)?.attributes?.value;
      return typeof value === 'string' ? value.replaceAll('_', '-') : '';
    },
  });
  const name = typed.trim();
  const key = typedKey ?? deriveKey(typed).slice(0, 100).replaceAll('-', '_');
  const locale = typedLocale ?? workspace.data ?? '';
  const editRoute = routeOf(props.editRoute);
  const listRoute = routeOf(props.listRoute);

  async function create(event: FormEvent): Promise<void> {
    event.preventDefault();
    if (editRoute === undefined) return;
    setBusy(true);
    setProblems([]);
    setRefusal(null);
    try {
      const answer = await api.post<{ readonly data: { readonly id: string } }>(`/api/${MESSAGE_TEMPLATES}`, {
        data: { type: MESSAGE_TEMPLATES, attributes: newMail(name, key, locale) },
      });
      navigation.navigate(editRoute, { id: answer.data.data.id });
    } catch (error) {
      const found = problemsOfError(error);
      const rest = found.filter((problem) => !FIELDS.includes(problem.pointer));
      setProblems(found);
      if (found.length === 0 || rest.length > 0) {
        setRefusal(rest.map((problem) => problem.message).join(' ') || detailOf(error));
      }
      setBusy(false);
    }
  }

  const field = (
    member: 'name' | 'key' | 'locale',
    label: string,
    value: string,
    onChange: (next: string) => void,
    maxLength: number,
    description?: string,
  ) => (
    <Field
      id={`mail-new-${member}`}
      label={label}
      description={description}
      required
      error={problems.find((problem) => problem.pointer === `/${member}`)?.message}
    >
      {(aria) => (
        <Input
          {...aria}
          testId={`mail-new-${member}`}
          autoComplete="off"
          maxLength={maxLength}
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
      )}
    </Field>
  );
  return (
    <form className="grid max-w-md gap-3" data-testid="mail-new" onSubmit={(event) => void create(event)}>
      {field('name', t('setup.documents.name'), typed, setTyped, 200)}
      {field('key', t('setup.documents.key'), key, setTypedKey, 100, t('setup.documents.keyHint'))}
      {field('locale', t('setup.mail.locale'), locale, setTypedLocale, 35, t('setup.mail.localeHint'))}
      {refusal === null ? null : <ErrorMessage title={t('setup.documents.createFailed')} detail={refusal} />}
      <div className="flex gap-2">
        <Button
          type="submit"
          disabled={busy || name === '' || key === '' || locale === '' || editRoute === undefined}
          testId="mail-new-create"
        >
          {t('setup.documents.create')}
        </Button>
        {listRoute === undefined ? null : (
          <Button variant="ghost" onClick={() => navigation.navigate(listRoute)}>
            {t('setup.documents.cancel')}
          </Button>
        )}
      </div>
    </form>
  );
}
