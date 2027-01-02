// `kn.document-template-new` (kn-dev spec p6/17 R36): asks what to make, a name, a collection and a
// key made from the name, creates an inactive template and opens its editor. A document starts with
// one paragraph holding its name; a form, designed here (p6/18 R22) or over a PDF, also takes its
// signer (`form-templates/NewFormTemplate.tsx`). The server is the only validator: a refusal shows at its
// field, else above the buttons.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useCollections, useNavigation } from '@kn/shell-api';
import { Button, ErrorMessage, Field, Input, NativeSelect, useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useId, useState } from 'react';
import { DOCUMENT_TEMPLATES } from '../../api.ts';
import { detailOf } from '../flows/model.ts';
import {
  createDesignedForm,
  createFormTemplate,
  EMPTY_FORM,
  isFormReady,
  NewFormFields,
} from '../form-templates/NewFormTemplate.tsx';
import { routeOf } from '../pages/props.ts';
import { deriveKey, newTemplate } from './model.ts';
import { type Problem, problemsOfError } from './Preview.tsx';

/** The form's inputs by the pointer a refusal names them with. */
const FIELDS = ['/label', '/collection', '/key', '/source', '/signer'];

export const NEW_KINDS = ['document', 'layout', 'form'] as const;

export function NewTemplate({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const queries = useQueryClient();
  const kindName = useId();
  // Active and not a system collection: the ones a template may name (spec p6/12 C3).
  const collections = useCollections('app');
  const [kind, setKind] = useState<(typeof NEW_KINDS)[number]>('document');
  const [form, setForm] = useState(EMPTY_FORM);
  const [name, setName] = useState('');
  const [collection, setCollection] = useState('');
  // null until the admin types a key: it then follows the name.
  const [typedKey, setTypedKey] = useState<string | null>(null);
  const [problems, setProblems] = useState<readonly Problem[]>([]);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const key = typedKey ?? deriveKey(name);
  const label = name.trim();
  const formEditRoute = routeOf(props.formEditRoute);
  const documentListRoute = routeOf(props.listRoute);
  const isForm = kind !== 'document';
  const pdf = kind === 'form';
  const editRoute = isForm ? formEditRoute : routeOf(props.editRoute);
  const listRoute = isForm ? (routeOf(props.formListRoute) ?? documentListRoute) : documentListRoute;
  const errorAt = (pointer: string) => problems.find((problem) => problem.pointer === pointer)?.message;
  const clear = (...pointers: string[]) =>
    setProblems((current) => current.filter((problem) => !pointers.includes(problem.pointer)));

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy || editRoute === undefined) return;
    setBusy(true);
    setProblems([]);
    setRefusal(null);
    try {
      if (isForm) {
        const id = pdf
          ? await createFormTemplate(api, queries, t, { ...form, label, collection, key })
          : await createDesignedForm(api, t, { signer: form.signer, label, collection, key });
        navigation.navigate(editRoute, { id });
        return;
      }
      const answer = await api.post<{ readonly data: { readonly id: string } }>(`/api/${DOCUMENT_TEMPLATES}`, {
        data: { type: DOCUMENT_TEMPLATES, attributes: newTemplate(label, collection, key) },
      });
      navigation.navigate(editRoute, { id: answer.data.data.id });
    } catch (error) {
      const found = problemsOfError(error);
      const shown = found.filter((problem) => FIELDS.includes(problem.pointer));
      setProblems(shown);
      // Anything the form has no input for is said above the buttons, never dropped.
      if (shown.length === 0 || shown.length < found.length) {
        const rest = found.filter((problem) => !FIELDS.includes(problem.pointer)).map((problem) => problem.message);
        setRefusal(rest.join(' ') || detailOf(error));
      }
      setBusy(false);
    }
  };

  if (collections.isError) {
    return <ErrorMessage title={t('setup.documents.collectionsError')} onRetry={() => void collections.refetch()} />;
  }
  return (
    <form className="grid max-w-md gap-3" data-testid="document-new" onSubmit={(event) => void submit(event)}>
      {formEditRoute === undefined ? null : (
        <fieldset className="grid gap-1">
          <legend className="mb-1 font-medium text-sm">{t('setup.documents.newKind')}</legend>
          {NEW_KINDS.map((option) => (
            <label key={option} className="flex items-center gap-2 text-sm">
              <input
                type="radio"
                name={kindName}
                value={option}
                checked={kind === option}
                disabled={busy}
                onChange={() => {
                  setKind(option);
                  setProblems([]);
                  setRefusal(null);
                }}
                data-testid={`document-new-kind-${option}`}
              />
              {t(`setup.documents.newKind.${option}`)}
            </label>
          ))}
        </fieldset>
      )}
      <Field id="document-new-name" label={t('setup.documents.name')} required error={errorAt('/label')}>
        {(aria) => (
          <Input
            {...aria}
            testId="document-new-name"
            autoComplete="off"
            maxLength={100}
            value={name}
            onChange={(event) => {
              setName(event.target.value);
              clear('/label', ...(typedKey === null ? ['/key'] : []));
            }}
          />
        )}
      </Field>
      <Field
        id="document-new-collection"
        label={t('setup.documents.collection')}
        description={t(
          collections.data?.length === 0
            ? 'setup.documents.noCollections'
            : isForm
              ? 'setup.forms.collectionHint'
              : 'setup.documents.collectionHint',
        )}
        required
        error={errorAt('/collection')}
      >
        {(aria) => (
          <NativeSelect
            {...aria}
            data-testid="document-new-collection"
            value={collection}
            onChange={(event) => {
              setCollection(event.target.value);
              clear('/collection');
            }}
          >
            <option value="">{t('setup.documents.choose')}</option>
            {(collections.data ?? []).map((item) => (
              <option key={item.name} value={item.name}>
                {item.displayName}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {isForm ? (
        <NewFormFields
          pdf={pdf}
          collection={collection}
          value={form}
          onChange={(next) => {
            setForm(next);
            clear(...(next.file === form.file ? [] : ['/source']), ...(next.signer === form.signer ? [] : ['/signer']));
          }}
          sourceError={errorAt('/source')}
          signerError={errorAt('/signer')}
        />
      ) : null}
      <Field
        id="document-new-key"
        label={t('setup.documents.key')}
        description={t('setup.documents.keyHint')}
        required
        error={errorAt('/key')}
      >
        {(aria) => (
          <Input
            {...aria}
            testId="document-new-key"
            autoComplete="off"
            maxLength={127}
            value={key}
            onChange={(event) => {
              setTypedKey(event.target.value);
              clear('/key');
            }}
          />
        )}
      </Field>
      {refusal === null ? null : <ErrorMessage title={t('setup.documents.createFailed')} detail={refusal} />}
      <div className="flex gap-2">
        <Button
          type="submit"
          disabled={busy || label === '' || collection === '' || key === '' || (isForm && !isFormReady(form, pdf))}
          testId="document-new-create"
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
