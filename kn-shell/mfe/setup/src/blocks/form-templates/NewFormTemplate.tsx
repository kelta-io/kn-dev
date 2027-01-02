// The form half of the New page (kn-dev spec p6/17 R36): what a new form template needs besides
// the page's own name, collection and key. The page draws `NewFormFields` and calls
// `createFormTemplate` on Create; a refusal is thrown to the page, whose errors sit at `/source`,
// `/signer` and its own fields.
import type { ApiClient } from '@kn/sdk';
import { useT } from '@kn/ui';
import type { QueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect } from 'react';
import { FORM_TEMPLATES } from '../../api.ts';
import { base64Of } from '../documents/base64.ts';
import { useCollectionPaths } from '../documents/fields.tsx';
import type { JsonObject } from '../documents/model.ts';
import { inspect } from './inspection.ts';
import { newDesign } from './layout.ts';
import { newForm } from './model.ts';
import { PdfInput } from './PdfInput.tsx';
import { signerFields, signerPaths } from './paths.ts';
import { SignerSelect } from './Settings.tsx';

export interface NewFormValue {
  readonly file: File | null;
  readonly signer: string;
}

export const EMPTY_FORM: NewFormValue = { file: null, signer: '' };
export const isFormReady = (value: NewFormValue, pdf: boolean): boolean =>
  value.signer !== '' && (value.file !== null || !pdf);

/** The PDF, unless the form is designed here, and who signs; the only path to a user is chosen without asking. */
export function NewFormFields({
  pdf,
  collection,
  value,
  onChange,
  sourceError,
  signerError,
}: {
  readonly pdf: boolean;
  readonly collection: string;
  readonly value: NewFormValue;
  readonly onChange: (value: NewFormValue) => void;
  readonly sourceError?: string | undefined;
  readonly signerError?: string | undefined;
}): ReactNode {
  const t = useT();
  const { schema, targets, loading } = useCollectionPaths(collection);
  const signers = schema === undefined ? [] : signerPaths(schema, targets);
  const known = signers.some((option) => option.path === value.signer);
  const signer = loading || known ? value.signer : signers.length === 1 ? (signers[0]?.path ?? '') : '';
  // The signer belongs to the collection: another collection starts the choice again.
  useEffect(() => {
    if (signer !== value.signer) onChange({ ...value, signer });
  }, [signer, value, onChange]);
  return (
    <div className="grid gap-3" data-testid="form-new">
      {pdf ? (
        <PdfInput
          label={t('setup.forms.pdf')}
          error={sourceError}
          onFile={(file) => onChange({ ...value, file })}
          testId="form-new-pdf"
        />
      ) : null}
      {schema === undefined || loading ? null : signers.length === 0 ? (
        <p role="alert" className="text-danger text-sm">
          {t('setup.forms.noSigner')}
        </p>
      ) : (
        <SignerSelect
          value={value.signer}
          options={signers}
          fields={signerFields(value.signer, schema, targets)}
          onChange={(next) => onChange({ ...value, signer: next })}
        />
      )}
      {signerError === undefined ? null : (
        <p role="alert" className="text-danger text-xs">
          {signerError}
        </p>
      )}
    </div>
  );
}

/** Reads the PDF through core and creates the inactive template; answers its id. */
export async function createFormTemplate(
  api: ApiClient,
  client: QueryClient,
  t: ReturnType<typeof useT>,
  form: NewFormValue & { readonly label: string; readonly collection: string; readonly key: string },
): Promise<string> {
  if (form.file === null) throw new Error('no PDF');
  const { key, label, collection, signer } = form;
  const source = await base64Of(form.file);
  const inspection = await inspect(client, api, source);
  const statement = t('setup.forms.newStatement');
  return create(
    api,
    newForm({ key, label, collection, signer, source, statement, fieldLabel: t('setup.forms.newField') }, inspection),
  );
}

async function create(api: ApiClient, attributes: JsonObject): Promise<string> {
  const answer = await api.post<{ readonly data: { readonly id: string } }>(`/api/${FORM_TEMPLATES}`, {
    data: { type: FORM_TEMPLATES, attributes },
  });
  return answer.data.data.id;
}

/** Creates an inactive form designed as a layout (p6/18 R22); answers its id. */
export const createDesignedForm = (
  api: ApiClient,
  t: ReturnType<typeof useT>,
  form: { readonly label: string; readonly collection: string; readonly key: string; readonly signer: string },
): Promise<string> =>
  create(
    api,
    newDesign({
      ...form,
      statement: t('setup.forms.newDesignStatement'),
      fieldLabel: t('setup.forms.newField'),
      signatureLabel: t('setup.forms.signature'),
      dateLabel: t('setup.forms.date'),
    }),
  );
